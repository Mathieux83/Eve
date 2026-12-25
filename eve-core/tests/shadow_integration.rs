//! Intégration étape 1 : health/snapshot/WS push, refus auth, resync, lecture seule.
use eve_core::auth::{hash_token, AuthStore, ClientRecord};
use eve_core::config::Config;
use eve_core::hub::Hub;
use eve_core::protocol::{Envelope, Kind};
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
    state: Arc<AppState>,
    dir: std::path::PathBuf,
}

async fn fixture() -> Fixture {
    let dir = std::env::temp_dir().join(format!(
        "eve-core-it-{}-{}",
        std::process::id(),
        rand_suffix()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("status.json"),
        r#"{"generated_at":"2026-12-24T22:00:00+01:00","agents":[
        {"name":"Bob","task":"Supervision","status":"running","progress":"40 %","kind":"agent"},
        {"name":"Session SSH","task":"","status":"done","kind":"ssh","ssh_id":"ssh-1"}]}"#,
    )
    .unwrap();
    std::fs::write(dir.join("chat.jsonl"), "{}\n{}\n{}\n").unwrap();
    std::fs::write(dir.join("commands.jsonl"), "{}\n").unwrap();
    let mut cfg = Config {
        port: 0,
        binds: vec!["127.0.0.1".parse().unwrap()],
        data_dir: dir.clone(),
        clients_file: dir.join("clients.json"),
        allow: vec![],
        origins: vec!["tauri://localhost".into()],
        tls_cert: None,
        tls_key: None,
        heartbeat_ms: 5_000, // client de test muet : deadline serveur 11 s, pas de course
        v5_status: None,
        v5_chat: None,
        v5_commands: None,
        poll_ms: 100,
        registry_seed: None,
        v5_export_shadow: dir.join("status-source.core-shadow.json"),
        plans_snapshot: None,
        plans_files: vec![],
    };
    cfg.data_dir = dir.clone();
    cfg.v5_status = Some(dir.join("status.json"));
    cfg.v5_chat = Some(dir.join("chat.jsonl"));
    cfg.v5_commands = Some(dir.join("commands.jsonl"));
    let auth = AuthStore::from_records(vec![
        ClientRecord {
            client_id: "dashboard-pc".into(),
            kind: "dashboard-pc".into(),
            token_sha256: hash_token("tok-dash"),
            scopes: vec!["agents:read".into()],
            revoked: false,
        },
        ClientRecord {
            client_id: "sans-scope".into(),
            kind: "iphone".into(),
            token_sha256: hash_token("tok-vide"),
            scopes: vec![],
            revoked: false,
        },
    ]);
    let hub = Hub::new(Arc::new(MemoryStore::default()));
    let state = AppState::new(cfg, auth, hub);
    state.refresh_shadow(false).unwrap();
    let addrs = start(state.clone()).await.unwrap();
    Fixture {
        addr: addrs[0],
        state,
        dir,
    }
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

async fn http(
    addr: std::net::SocketAddr,
    path: &str,
    token: Option<&str>,
    origin: Option<&str>,
) -> (u16, Value) {
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let mut req = format!("GET {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n");
    if let Some(t) = token {
        req += &format!("authorization: Bearer {t}\r\n");
    }
    if let Some(o) = origin {
        req += &format!("origin: {o}\r\n");
    }
    req += "\r\n";
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut resp = String::new();
    stream.read_to_string(&mut resp).await.unwrap();
    let status: u16 = resp.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = resp.split("\r\n\r\n").nth(1).unwrap_or("{}");
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

#[tokio::test]
async fn health_snapshot_et_refus_auth() {
    let f = fixture().await;
    // Sans token / mauvais token : 401 typé.
    let (s, b) = http(f.addr, "/api/v1/health", None, None).await;
    assert_eq!(s, 401);
    assert_eq!(b["code"], "unauthorized");
    let (s, _) = http(f.addr, "/api/v1/health", Some("mauvais"), None).await;
    assert_eq!(s, 401);
    // Health authentifié : tls pending explicite, shadow.
    let (s, b) = http(f.addr, "/api/v1/health", Some("tok-dash"), None).await;
    assert_eq!(s, 200);
    assert_eq!(b["tls"], "pending_tailscale_dashboard");
    assert_eq!(b["shadow"], true);
    assert_eq!(b["protocol"], 1);
    // Mauvais scope : 403. Mauvaise origine : 403.
    let (s, b) = http(f.addr, "/api/v1/shadow/overview", Some("tok-vide"), None).await;
    assert_eq!(s, 403);
    assert_eq!(b["code"], "forbidden_scope");
    let (s, _) = http(
        f.addr,
        "/api/v1/health",
        Some("tok-dash"),
        Some("https://evil.example"),
    )
    .await;
    assert_eq!(s, 403);
    // Overview compteurs v5-shadow.
    let (s, b) = http(f.addr, "/api/v1/shadow/overview", Some("tok-dash"), None).await;
    assert_eq!(s, 200);
    assert_eq!(b["source"], "v5-shadow");
    assert_eq!(b["counters"]["agents_total"], 2);
    assert_eq!(b["counters"]["running"], 1);
    assert_eq!(b["counters"]["chat_messages"], 3);
    assert_eq!(b["counters"]["commands_total"], 1);
    let (s, b) = http(f.addr, "/api/v1/shadow/agents", Some("tok-dash"), None).await;
    assert_eq!(s, 200);
    assert_eq!(b["agents"][0]["name"], "Bob");
    let _ = std::fs::remove_dir_all(&f.dir);
}

async fn ws_hello(
    addr: std::net::SocketAddr,
    token: &str,
    last_seq: u64,
) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
        .await
        .unwrap();
    let hello = Envelope::new(
        Kind::Control,
        "sys.hello",
        "sys",
        "dashboard-pc",
        json!({
            "protocol_versions": [1], "client_id": "dashboard-pc", "client_kind": "dashboard-pc",
            "last_seq": last_seq, "token": token, "channels": ["sys"],
        }),
    );
    ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
        .await
        .unwrap();
    ws
}

async fn next_env(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> Envelope {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(30), ws.next())
            .await
            .expect("timeout WS")
            .expect("flux fermé")
            .expect("erreur WS");
        if let Message::Text(text) = msg {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

#[tokio::test]
async fn ws_welcome_snapshot_delta_push_et_refus_commande() {
    let f = fixture().await;
    let mut ws = ws_hello(f.addr, "tok-dash", 0).await;
    let welcome = next_env(&mut ws).await;
    assert_eq!(welcome.typ, "sys.welcome");
    assert_eq!(welcome.payload["protocol"], 1);
    // Snapshot push (peut être précédé d'une présence).
    let mut snapshot = None;
    for _ in 0..5 {
        let env = next_env(&mut ws).await;
        if env.typ == "sys.snapshot" {
            snapshot = Some(env);
            break;
        }
    }
    let snapshot = snapshot.expect("snapshot push reçu");
    assert_eq!(snapshot.payload["counters"]["agents_total"], 2);
    // Delta push : changement fixture -> poller -> coalescing -> push. Latence mesurée.
    let t0 = Instant::now();
    std::fs::write(
        f.dir.join("status.json"),
        r#"{"generated_at":"2026-12-24T22:01:00+01:00","agents":[
        {"name":"Bob","task":"Supervision","status":"done","progress":"100 %","kind":"agent"},
        {"name":"Session SSH","task":"","status":"done","kind":"ssh","ssh_id":"ssh-1"},
        {"name":"Kevin","task":"X","status":"running","kind":"agent"}]}"#,
    )
    .unwrap();
    let mut delta = None;
    for _ in 0..200 {
        let env = next_env(&mut ws).await;
        if env.typ == "sys.shadow_delta" {
            delta = Some(env);
            break;
        }
    }
    let delta = delta.expect("delta push reçu");
    assert_eq!(delta.payload["counters"]["agents_total"], 3);
    assert!(delta.seq.unwrap() > 0);
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "push trop lent: {:?}",
        t0.elapsed()
    );
    // Plans branchés étape 4 : dashboard sans plans:write = refus scope
    // (agents.* branché étape 2, plans.* testé dans plans_integration).
    let cmd = Envelope::new(
        Kind::Command,
        "plans.upsert_node",
        "plans",
        "dashboard-pc",
        json!({"node_id": "x"}),
    );
    ws.send(Message::Text(serde_json::to_string(&cmd).unwrap().into()))
        .await
        .unwrap();
    let mut refusal = None;
    for _ in 0..200 {
        let env = next_env(&mut ws).await;
        if env.kind == Kind::Error {
            refusal = Some(env);
            break;
        }
    }
    let refusal = refusal.expect("refus typé reçu");
    assert_eq!(refusal.payload["code"], "forbidden_scope");
    assert_eq!(refusal.payload["details"]["required_scope"], "plans:write");
    let _ = std::fs::remove_dir_all(&f.dir);
}

#[tokio::test]
async fn ws_mauvais_token_refuse_et_resync_replay() {
    let f = fixture().await;
    let mut ws = ws_hello(f.addr, "mauvais", 0).await;
    let env = next_env(&mut ws).await;
    assert_eq!(env.kind, Kind::Error);
    assert_eq!(env.payload["code"], "unauthorized");
    // Replay : publier 2 événements, reconnecter avec last_seq=1.
    f.state
        .hub
        .publish(
            f.state
                .hub
                .event("sys.shadow_delta", "sys", json!({"n": 1})),
        )
        .unwrap();
    let head = f
        .state
        .hub
        .publish(
            f.state
                .hub
                .event("sys.shadow_delta", "sys", json!({"n": 2})),
        )
        .unwrap();
    let mut ws2 = ws_hello(f.addr, "tok-dash", head - 1).await;
    let welcome = next_env(&mut ws2).await;
    assert_eq!(welcome.typ, "sys.welcome");
    let mut replayed = None;
    for _ in 0..10 {
        let env = next_env(&mut ws2).await;
        if env.typ == "sys.shadow_delta" && env.seq == Some(head) {
            replayed = Some(env);
            break;
        }
    }
    assert!(replayed.is_some(), "replay du delta manquant");
    let _ = std::fs::remove_dir_all(&f.dir);
}
