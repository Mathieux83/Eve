//! Intégration point 3.1 : monitoring PC réel (canal monitor, GET /api/monitor/pc,
//! scope monitor:read, iPhone lecture seule, push périodique coalescé).
use eve_core::auth::{hash_token, AuthStore, ClientRecord};
use eve_core::config::Config;
use eve_core::hub::Hub;
use eve_core::protocol::{reserved_stage, Envelope, Kind};
use eve_core::store::MemoryStore;
use eve_core::transport::{start, AppState};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::Message;

struct Fixture {
    addr: std::net::SocketAddr,
    dir: std::path::PathBuf,
}

fn rand_suffix() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;
    nanos ^ (n << 32)
}

async fn fixture() -> Fixture {
    let dir = std::env::temp_dir().join(format!(
        "eve-core-mon31-{}-{}",
        std::process::id(),
        rand_suffix()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = Config {
        port: 0,
        binds: vec!["127.0.0.1".parse().unwrap()],
        data_dir: dir.clone(),
        clients_file: dir.join("clients.json"),
        allow: vec![],
        origins: vec!["tauri://localhost".into()],
        tls_cert: None,
        tls_key: None,
        heartbeat_ms: 1_000,
        v5_status: None,
        v5_chat: None,
        v5_commands: None,
        poll_ms: 60_000,
        registry_seed: None,
        v5_export_shadow: dir.join("status-source.core-shadow.json"),
        plans_snapshot: None,
        plans_files: vec![],
    };
    let auth = AuthStore::from_records(vec![
        ClientRecord {
            client_id: "dashboard-pc".into(),
            kind: "dashboard-pc".into(),
            token_sha256: hash_token("tok-dash"),
            scopes: vec!["agents:read".into(), "monitor:read".into()],
            revoked: false,
        },
        ClientRecord {
            client_id: "iphone".into(),
            kind: "iphone".into(),
            token_sha256: hash_token("tok-iphone"),
            // agents:write volontaire : prouve que le kind iphone reste
            // lecture seule même si un scope d'écriture fuit dans sa config.
            scopes: vec![
                "agents:read".into(),
                "agents:write".into(),
                "monitor:read".into(),
            ],
            revoked: false,
        },
        ClientRecord {
            client_id: "sans-monitor".into(),
            kind: "dashboard-pc".into(),
            token_sha256: hash_token("tok-sans"),
            scopes: vec!["agents:read".into()],
            revoked: false,
        },
    ]);
    let hub = Hub::new(Arc::new(MemoryStore::default()));
    let state = AppState::new(cfg, auth, hub);
    let addrs = start(state).await.unwrap();
    Fixture {
        addr: addrs[0],
        dir,
    }
}

async fn http(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&Value>,
) -> (u16, Value) {
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let payload = body.map(|b| b.to_string()).unwrap_or_default();
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\ncontent-length: {}\r\n",
        payload.len()
    );
    if let Some(t) = token {
        req += &format!("authorization: Bearer {t}\r\n");
    }
    req += "\r\n";
    req += &payload;
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut resp = String::new();
    stream.read_to_string(&mut resp).await.unwrap();
    let status: u16 = resp.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = resp.split("\r\n\r\n").nth(1).unwrap_or("{}");
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

fn assert_snapshot_shape(s: &Value) {
    assert_eq!(s["source"], "pc", "snapshot: {s}");
    assert!(
        s["collected_at"].as_str().unwrap_or("").contains('T'),
        "collected_at ISO: {s}"
    );
    assert_eq!(s["stale"], false, "snapshot frais attendu: {s}");
    assert_eq!(s["online"], true);
    let age = s["age_s"].as_f64().expect("age_s numérique");
    assert!((0.0..5.0).contains(&age), "age_s={age}");
    assert!(s["cpu"]["logical_cores"].as_u64().unwrap_or(0) >= 1);
    if let Some(p) = s["cpu"]["percent"].as_f64() {
        assert!((0.0..=100.0).contains(&p), "cpu percent={p}");
    }
    let total = s["memory"]["total_bytes"]
        .as_u64()
        .expect("RAM totale réelle");
    let used = s["memory"]["used_bytes"].as_u64().unwrap();
    let avail = s["memory"]["available_bytes"].as_u64().unwrap();
    assert!(total > 0 && used > 0 && used <= total && avail > 0 && avail <= total);
    let pct = s["memory"]["used_pct"].as_f64().unwrap();
    assert!((0.0..=100.0).contains(&pct));
    let disks = s["disks"].as_array().expect("disks tableau");
    assert!(!disks.is_empty(), "au moins un disque fixe Windows");
    for d in disks {
        assert!(d["mount"].as_str().unwrap_or("").contains(':'));
        assert!(d["total_bytes"].as_u64().unwrap_or(0) > 0);
        assert!(d["used_bytes"].as_u64().unwrap() <= d["total_bytes"].as_u64().unwrap());
    }
    assert!(s["uptime_s"].as_u64().unwrap_or(0) > 0);
    for p in s["processes"].as_array().expect("processes tableau") {
        assert!(!p["name"].as_str().unwrap_or("").is_empty());
        assert!(p["pid"].as_u64().unwrap_or(0) > 0);
        assert!(p["ports"].is_array());
        assert!(!p["status"].as_str().unwrap_or("").is_empty());
    }
    for svc in s["services"].as_array().expect("services tableau") {
        assert!(
            ["EveChatServer", "EveConsoleWeb", "Tailscale", "sshd"]
                .contains(&svc["name"].as_str().unwrap_or("")),
            "service inattendu: {svc}"
        );
        assert!(!svc["status"].as_str().unwrap_or("").is_empty());
    }
    assert!(s["warnings"].is_array());
    assert_eq!(s["thresholds"]["cpu_pct"], 85.0);
}

#[tokio::test]
async fn http_monitor_pc_auth_scope_forme_et_iphone_lecture_seule() {
    let f = fixture().await;
    let (s, b) = http(f.addr, "GET", "/api/monitor/pc", None, None).await;
    assert_eq!(s, 401);
    assert_eq!(b["code"], "unauthorized");
    let (s, b) = http(f.addr, "GET", "/api/monitor/pc", Some("tok-sans"), None).await;
    assert_eq!(s, 403);
    assert_eq!(b["code"], "forbidden_scope");
    assert_eq!(b["details"]["required_scope"], "monitor:read");
    for tok in ["tok-dash", "tok-iphone"] {
        let (s, b) = http(f.addr, "GET", "/api/monitor/pc", Some(tok), None).await;
        assert_eq!(s, 200, "GET monitor pc ({tok}): {b}");
        assert_snapshot_shape(&b);
    }
    let (s, b) = http(f.addr, "GET", "/api/v1/monitor/pc", Some("tok-dash"), None).await;
    assert_eq!(s, 200);
    assert_snapshot_shape(&b);
    // Écriture iPhone : toujours 403, même via un type monitor branché.
    let (s, b) = http(
        f.addr,
        "POST",
        "/api/v1/agents/commands",
        Some("tok-iphone"),
        Some(&json!({"type": "monitor.pc_snapshot", "id": "x1", "payload": {}})),
    )
    .await;
    assert_eq!(s, 403, "écriture iPhone monitor: {b}");
    assert_eq!(b["code"], "forbidden_scope");
    let _ = std::fs::remove_dir_all(&f.dir);
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn ws_hello(addr: std::net::SocketAddr, client: &str, token: &str, channels: Value) -> Ws {
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
        .await
        .unwrap();
    let hello = Envelope::new(
        Kind::Control,
        "sys.hello",
        "sys",
        client,
        json!({
            "protocol_versions": [1], "client_id": client,
            "last_seq": 0, "token": token, "channels": channels,
        }),
    );
    ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
        .await
        .unwrap();
    ws
}

async fn recv_until(ws: &mut Ws, typ: &str, secs: u64) -> Envelope {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "timeout en attendant {typ}");
        let msg = tokio::time::timeout(left, ws.next())
            .await
            .unwrap_or_else(|_| panic!("timeout en attendant {typ}"))
            .expect("flux fermé")
            .expect("erreur WS");
        if let Message::Text(text) = msg {
            let env: Envelope = serde_json::from_str(&text).unwrap();
            if env.typ == typ {
                return env;
            }
        }
    }
}

#[tokio::test]
async fn ws_canal_monitor_scope_push_periodique_et_commande() {
    // Intégration étape 3 : pc (3.1) + vm (3.2) branchés,
    // overview dérivé côté dashboard (3.3), aucun réservé étape 3.
    assert_eq!(reserved_stage("monitor.pc_snapshot"), None);
    assert_eq!(reserved_stage("overview.summary_changed"), None);
    assert_eq!(reserved_stage("monitor.vm_snapshot"), None);
    assert_eq!(reserved_stage("monitor.vm_publish"), None);

    let f = fixture().await;
    // Sans monitor:read : canal refusé, erreur typée, pas d'abonnement.
    let mut ws_sans = ws_hello(
        f.addr,
        "sans-monitor",
        "tok-sans",
        json!(["sys", "monitor"]),
    )
    .await;
    let welcome = recv_until(&mut ws_sans, "sys.welcome", 5).await;
    let chans = welcome.payload["channels"].as_array().unwrap();
    assert!(
        !chans.iter().any(|c| c == "monitor"),
        "canal monitor accordé sans scope: {chans:?}"
    );
    let err = recv_until(&mut ws_sans, "sys.error", 5).await;
    assert_eq!(err.payload["code"], "forbidden_scope");
    drop(ws_sans);

    // Avec scope : snapshot initial puis push périodique serveur
    // (zéro polling client), cadence bornée ~2 s.
    let mut ws = ws_hello(
        f.addr,
        "dashboard-pc",
        "tok-dash",
        json!(["sys", "monitor"]),
    )
    .await;
    let welcome = recv_until(&mut ws, "sys.welcome", 5).await;
    assert!(welcome.payload["channels"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c == "monitor"));
    let first = recv_until(&mut ws, "monitor.pc_snapshot", 5).await;
    assert_eq!(first.channel, "monitor");
    assert_snapshot_shape(&first.payload);
    let t0 = Instant::now();
    let second = recv_until(&mut ws, "monitor.pc_snapshot", 6).await;
    assert_snapshot_shape(&second.payload);
    assert_ne!(
        first.payload["collected_at"], second.payload["collected_at"],
        "push périodique = nouvelle collecte, pas un renvoi"
    );
    assert!(
        t0.elapsed() >= Duration::from_millis(1_200),
        "cadence trop rapide (max 1 snapshot/2 s): {:?}",
        t0.elapsed()
    );
    // Commande monitor.pc_snapshot branchée : réponse, pas not_implemented.
    let cmd = Envelope::new(
        Kind::Command,
        "monitor.pc_snapshot",
        "monitor",
        "dashboard-pc",
        json!({}),
    );
    ws.send(Message::Text(serde_json::to_string(&cmd).unwrap().into()))
        .await
        .unwrap();
    let resp = recv_until(&mut ws, "monitor.pc_snapshot", 5).await;
    assert_eq!(resp.kind, Kind::Response);
    assert_snapshot_shape(&resp.payload);
    drop(ws);

    // iPhone abonné en lecture, mais toute commande monitor = 403.
    let mut ws_ip = ws_hello(f.addr, "iphone", "tok-iphone", json!(["sys", "monitor"])).await;
    let _ = recv_until(&mut ws_ip, "sys.welcome", 5).await;
    let _ = recv_until(&mut ws_ip, "monitor.pc_snapshot", 5).await;
    let cmd = Envelope::new(
        Kind::Command,
        "monitor.pc_snapshot",
        "monitor",
        "iphone",
        json!({}),
    );
    ws_ip
        .send(Message::Text(serde_json::to_string(&cmd).unwrap().into()))
        .await
        .unwrap();
    let err = recv_until(&mut ws_ip, "sys.error", 5).await;
    assert_eq!(err.payload["code"], "forbidden_scope");
    assert_eq!(err.payload["details"]["reason"], "iphone_read_only");
    let _ = std::fs::remove_dir_all(&f.dir);
}
