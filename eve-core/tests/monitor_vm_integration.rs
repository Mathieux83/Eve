//! Intégration point 3.2 : agent VM publie monitor.vm_publish (monitor:write,
//! kind agent-vm uniquement), Core stocke le dernier snapshot, pousse
//! monitor.vm_snapshot aux abonnés monitor:read, GET /api/monitor/vm.
//! iPhone monitor:read seulement : écriture 403.
use eve_core::auth::{hash_token, AuthStore, ClientRecord};
use eve_core::config::Config;
use eve_core::hub::Hub;
use eve_core::protocol::{Envelope, Kind};
use eve_core::store::MemoryStore;
use eve_core::transport::{start, AppState};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::Message;

fn snapshot_payload() -> Value {
    json!({
        "collected_at": "2026-12-24T23:20:00.000+01:00",
        "source": "vm",
        "cpu": {"percent": 12.5, "logical_cores": 4, "load1": 0.42, "load5": 0.35, "load15": 0.28},
        "memory": {
            "physical_total_bytes": 8386322432u64,
            "mem_total_bytes": 8386322432u64,
            "working_bytes": 1689776128u64,
            "available_bytes": 240275456u64,
            "balloon_host_bytes": 6456262656u64,
            "balloon_source": "/proc/meminfo Balloon",
            "segments_pct": {"working": 20.15, "available": 2.87, "balloon": 76.98},
            "envelope": {"label": "enveloppe_effective_secondaire", "total_bytes": 1930059776u64,
                         "mem_total_bytes": 8386322432u64, "used_bytes": 1689776128u64,
                         "available_bytes": 240275456u64, "used_pct": 87.55}
        },
        "psi": {"memory_some_avg10": 1.25, "cpu_some_avg10": 2.5, "io_some_avg10": 4.44},
        "swap": {"total_bytes": 1073737728u64, "used_bytes": 506511360u64, "used_pct": 47.17},
        "disks": [{"mount": "/", "total_bytes": 8053063680u64, "used_bytes": 658309120u64,
                   "free_bytes": 7133626368u64, "used_pct": 8.17}],
        "uptime_s": 4636,
        "gpu": {"present": false, "label": "GPU absent"}
    })
}

async fn fixture() -> (std::net::SocketAddr, std::path::PathBuf) {
    static FIXTURE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "eve-core-monitor-vm-{}-{}-{}",
        std::process::id(),
        FIXTURE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("status.json"),
        r#"{"generated_at":"2026-12-24T23:00:00+01:00","agents":[]}"#,
    )
    .unwrap();
    let cfg = Config {
        port: 0,
        binds: vec!["127.0.0.1".parse().unwrap()],
        data_dir: dir.clone(),
        clients_file: dir.join("clients.json"),
        allow: vec![],
        origins: vec!["tauri://localhost".into()],
        tls_cert: None,
        tls_key: None,
        heartbeat_ms: 5_000,
        v5_status: Some(dir.join("status.json")),
        v5_chat: None,
        v5_commands: None,
        poll_ms: 1_000,
        registry_seed: None,
        v5_export_shadow: dir.join("status-source.core-shadow.json"),
        plans_snapshot: None,
        plans_files: vec![],
    };
    let rec = |id: &str, kind: &str, tok: &str, scopes: &[&str]| ClientRecord {
        client_id: id.into(),
        kind: kind.into(),
        token_sha256: hash_token(tok),
        scopes: scopes.iter().map(|s| s.to_string()).collect(),
        revoked: false,
    };
    let auth = AuthStore::from_records(vec![
        rec("agent-vm", "agent-vm", "tok-vm", &["monitor:write"]),
        rec(
            "dashboard-pc",
            "dashboard-pc",
            "tok-dash",
            &["monitor:read"],
        ),
        rec("iphone", "iphone", "tok-iphone", &["monitor:read"]),
        // Scope write mais mauvais kind : doit être refusé aussi.
        rec(
            "dashboard-write",
            "dashboard-pc",
            "tok-dashw",
            &["monitor:write", "monitor:read"],
        ),
    ]);
    let hub = Hub::new(Arc::new(MemoryStore::default()));
    let state = AppState::new(cfg, auth, hub);
    let addrs = start(state).await.unwrap();
    (addrs[0], dir)
}

async fn http(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    token: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let payload = body.map(|b| b.to_string()).unwrap_or_default();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\nauthorization: Bearer {token}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{payload}",
        payload.len()
    );
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut resp = String::new();
    stream.read_to_string(&mut resp).await.unwrap();
    let status: u16 = resp.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = resp.split("\r\n\r\n").nth(1).unwrap_or("{}");
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn ws_hello(addr: std::net::SocketAddr, client: &str, token: &str, channels: &[&str]) -> Ws {
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
        .await
        .unwrap();
    let hello = Envelope::new(
        Kind::Control,
        "sys.hello",
        "sys",
        client,
        json!({"client_id": client, "token": token, "protocol_versions": [1], "channels": channels}),
    );
    ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
        .await
        .unwrap();
    let mut seen_welcome = false;
    for _ in 0..10 {
        if seen_welcome {
            break;
        }
        let msg = tokio::time::timeout(Duration::from_secs(30), ws.next())
            .await
            .expect("timeout welcome")
            .unwrap()
            .unwrap();
        if let Message::Text(t) = msg {
            let env: Envelope = serde_json::from_str(&t).unwrap();
            if env.typ == "sys.welcome" {
                seen_welcome = true;
                assert!(
                    env.payload["channels"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|c| c == "monitor")
                        || !channels.contains(&"monitor"),
                    "canal monitor absent du welcome: {}",
                    env.payload
                );
            }
        }
    }
    assert!(seen_welcome);
    ws
}

async fn next_env(ws: &mut Ws, want: &str) -> Envelope {
    for _ in 0..30 {
        let msg = tokio::time::timeout(Duration::from_secs(30), ws.next())
            .await
            .unwrap_or_else(|_| panic!("timeout en attendant {want}"))
            .unwrap()
            .unwrap();
        if let Message::Text(t) = msg {
            let env: Envelope = serde_json::from_str(&t).unwrap();
            if env.typ == want {
                return env;
            }
        }
    }
    panic!("{want} jamais reçu");
}

#[tokio::test]
async fn publish_push_http_et_refus_iphone() {
    let (addr, _dir) = fixture().await;

    // Avant tout publish : offline honnête, pas de valeurs inventées.
    let (s, b) = http(addr, "GET", "/api/monitor/vm", "tok-dash", None).await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["source"], "vm");
    assert_eq!(b["offline"], true);
    assert_eq!(b["stale"], true);
    assert!(
        b["snapshot"].is_null() || b["collected_at"].is_null(),
        "{b}"
    );

    // Sans monitor:read (agent write-only) : GET refusé 403.
    let (s, b) = http(addr, "GET", "/api/monitor/vm", "tok-vm", None).await;
    assert_eq!(s, 403, "{b}");
    assert_eq!(b["code"], "forbidden_scope");

    // Abonné dashboard monitor:read.
    let mut dash = ws_hello(addr, "dashboard-pc", "tok-dash", &["sys", "monitor"]).await;

    // iPhone : lecture OK, écriture WS 403, écriture HTTP 403.
    let (s, _) = http(addr, "GET", "/api/monitor/vm", "tok-iphone", None).await;
    assert_eq!(s, 200);
    let mut iphone = ws_hello(addr, "iphone", "tok-iphone", &["sys", "monitor"]).await;
    let cmd = Envelope::new(
        Kind::Command,
        "monitor.vm_publish",
        "monitor",
        "iphone",
        snapshot_payload(),
    );
    iphone
        .send(Message::Text(serde_json::to_string(&cmd).unwrap().into()))
        .await
        .unwrap();
    let err = next_env(&mut iphone, "sys.error").await;
    assert_eq!(err.payload["code"], "forbidden_scope", "{}", err.payload);
    let (s, b) = http(
        addr,
        "POST",
        "/api/monitor/vm",
        "tok-iphone",
        Some(&snapshot_payload()),
    )
    .await;
    assert_eq!(s, 403, "{b}");

    // Mauvais kind malgré monitor:write : 403.
    let mut dashw = ws_hello(addr, "dashboard-write", "tok-dashw", &["sys", "monitor"]).await;
    let cmd = Envelope::new(
        Kind::Command,
        "monitor.vm_publish",
        "monitor",
        "dashboard-write",
        snapshot_payload(),
    );
    dashw
        .send(Message::Text(serde_json::to_string(&cmd).unwrap().into()))
        .await
        .unwrap();
    let err = next_env(&mut dashw, "sys.error").await;
    assert_eq!(err.payload["code"], "forbidden_scope", "{}", err.payload);

    // Agent VM publie : réponse OK + event poussé à l'abonné + GET frais.
    let mut agent = ws_hello(addr, "agent-vm", "tok-vm", &["sys"]).await;
    let cmd = Envelope::new(
        Kind::Command,
        "monitor.vm_publish",
        "monitor",
        "agent-vm",
        snapshot_payload(),
    );
    agent
        .send(Message::Text(serde_json::to_string(&cmd).unwrap().into()))
        .await
        .unwrap();
    let resp = next_env(&mut agent, "monitor.command_result").await;
    assert_eq!(resp.payload["ok"], true, "{}", resp.payload);

    // Snapshot initial offline possible à l'abonnement : attendre le frais.
    let ev = loop {
        let ev = next_env(&mut dash, "monitor.vm_snapshot").await;
        if ev.payload["stale"] == false {
            break ev;
        }
    };
    assert_eq!(ev.channel, "monitor");
    assert_eq!(
        ev.seq, None,
        "vm_snapshot éphémère : jamais journalisé, aucun seq"
    );
    assert_eq!(ev.payload["source"], "vm");
    assert_eq!(ev.payload["stale"], false);
    assert_eq!(ev.payload["offline"], false);
    assert_eq!(ev.payload["memory"]["segments_pct"]["balloon"], 76.98);
    assert_eq!(ev.payload["gpu"]["present"], false);
    assert_eq!(ev.payload["gpu"]["label"], "GPU absent");

    let (s, b) = http(addr, "GET", "/api/monitor/vm", "tok-iphone", None).await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["stale"], false);
    assert_eq!(b["offline"], false);
    assert!(b["age_s"].as_f64().unwrap() < 10.0);
    assert_eq!(b["cpu"]["logical_cores"], 4);
    // Alias versionné cohérent avec le reste de l'API.
    let (s, b2) = http(addr, "GET", "/api/v1/monitor/vm", "tok-dash", None).await;
    assert_eq!(s, 200, "{b2}");
    assert_eq!(b2["source"], "vm");
}
