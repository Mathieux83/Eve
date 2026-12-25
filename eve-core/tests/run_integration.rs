//! Intégration étape 7 : Eve Run executor unique backend shadow.
//! Core planifie (voies, mutex repo, timeout, rédaction, idempotence),
//! pont session utilisateur séparé exécute en PowerShell sur file
//! shadow temporaire (aucune file prod v5 touchée), scopes dashboard
//! run:read/write, agent-vm soumission, iPhone aucun accès même scopes
//! fuités, événements WSS run.* et API détail/sortie.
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

struct Fixture {
    addr: std::net::SocketAddr,
    dir: std::path::PathBuf,
}

fn sleep_cmd(seconds: u32) -> String {
    if cfg!(windows) {
        format!("Start-Sleep -Seconds {seconds}; Write-Output 'dormi'")
    } else {
        format!("sleep {seconds}; echo dormi")
    }
}
fn echo_cmd(text: &str) -> String {
    if cfg!(windows) {
        format!("Write-Output '{text}'")
    } else {
        format!("echo '{text}'")
    }
}

async fn fixture() -> Fixture {
    static FIXTURE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "eve-core-run-it-{}-{}-{}",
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
        r#"{"generated_at":"x","agents":[]}"#,
    )
    .unwrap();
    std::fs::write(dir.join("chat.jsonl"), "").unwrap();
    std::fs::write(dir.join("commands.jsonl"), "").unwrap();
    let cfg = Config {
        port: 0,
        binds: vec!["127.0.0.1".parse().unwrap()],
        data_dir: dir.clone(),
        clients_file: dir.join("clients.json"),
        allow: vec![],
        origins: vec!["tauri://localhost".into()],
        tls_cert: None,
        tls_key: None,
        heartbeat_ms: 30_000,
        v5_status: Some(dir.join("status.json")),
        v5_chat: Some(dir.join("chat.jsonl")),
        v5_commands: Some(dir.join("commands.jsonl")),
        poll_ms: 100,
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
        rec(
            "dashboard-pc",
            "dashboard-pc",
            "tok-dash",
            &["run:read", "run:write", "agents:read"],
        ),
        rec("agent-vm", "agent-vm", "tok-vm", &["run:read", "run:write"]),
        // Scopes run volontaires sur iPhone : aucun accès quand même.
        rec("iphone", "iphone", "tok-iphone", &["run:read", "run:write"]),
        rec("sans-scope", "dashboard-pc", "tok-none", &[]),
    ]);
    let state = AppState::new(cfg, auth, Hub::new(Arc::new(MemoryStore::default())));
    state.refresh_shadow(false).unwrap();
    let addrs = start(state).await.unwrap();
    // Pont session utilisateur : même code que le binaire, file shadow temp.
    let bridge_dir = dir.join("run-shadow");
    std::thread::spawn(move || {
        let _ = eve_core::session_bridge::run_bridge(&bridge_dir, false);
    });
    tokio::time::sleep(Duration::from_millis(400)).await;
    Fixture {
        addr: addrs[0],
        dir,
    }
}

async fn http(
    f: &Fixture,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (u16, Value) {
    let mut stream = tokio::net::TcpStream::connect(f.addr).await.unwrap();
    let payload = body.map(|b| b.to_string()).unwrap_or_default();
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\ncontent-type: application/json\r\ncontent-length: {}\r\n",
        payload.len()
    );
    if let Some(t) = token {
        req += &format!("authorization: Bearer {t}\r\n");
    }
    req += &format!("\r\n{payload}");
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).await.unwrap();
    let text = String::from_utf8_lossy(&resp).to_string();
    let status: u16 = text.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = text.split("\r\n\r\n").nth(1).unwrap_or("{}");
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

async fn submit(f: &Fixture, token: &str, id: &str, payload: Value) -> (u16, Value) {
    http(
        f,
        "POST",
        "/api/v1/run/commands",
        Some(token),
        Some(json!({ "id": id, "type": "run.submit", "payload": payload })),
    )
    .await
}

async fn wait_status(f: &Fixture, id: &str, wanted: &[&str], secs: u64) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        let (status, body) = http(
            f,
            "GET",
            &format!("/api/v1/run/{id}"),
            Some("tok-dash"),
            None,
        )
        .await;
        assert_eq!(status, 200, "{body}");
        let current = body["run"]["status"].as_str().unwrap_or("").to_string();
        if wanted.contains(&current.as_str()) {
            return body["run"].clone();
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "run {id} statut {current} jamais {wanted:?} : {body}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::test]
async fn run_shadow_api_wss_parallele_mutex_timeout_annulation_redaction() {
    let f = fixture().await;

    // Scopes : iPhone aucun accès même scopes fuités, sans-scope 403, anonyme 401.
    let (status, body) = submit(
        &f,
        "tok-iphone",
        "it-iphone",
        json!({ "cmd": echo_cmd("x") }),
    )
    .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["details"]["reason"], "iphone_read_only");
    // Lecture run iPhone autorisee (run:read, vues redigees), ecriture non.
    let (status, _) = http(&f, "GET", "/api/v1/run", Some("tok-iphone"), None).await;
    assert_eq!(status, 200);
    let (status, _) = http(&f, "GET", "/api/v1/run", Some("tok-none"), None).await;
    assert_eq!(status, 403);
    let (status, _) = http(&f, "GET", "/api/v1/run", None, None).await;
    assert_eq!(status, 401);

    // Dashboard abonné run : snapshot puis événements.
    let url = format!("ws://{}/ws", f.addr);
    let (mut dash_ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let hello = Envelope::new(
        Kind::Control,
        "sys.hello",
        "sys",
        "dashboard-pc",
        json!({
            "client_id": "dashboard-pc", "token": "tok-dash",
            "protocol_versions": [1], "channels": ["sys", "run"], "last_seq": 0,
        }),
    );
    dash_ws
        .send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
        .await
        .unwrap();

    // Soumission agent-vm + rédaction commande/sortie + idempotence.
    let cmd = echo_cmd("bonjour token=abc123secret");
    let (status, body) = submit(&f, "tok-vm", "it-echo", json!({ "cmd": cmd })).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["run"]["cmd_redacted"],
        echo_cmd("bonjour token=<redacted>")
    );
    let run = wait_status(&f, "it-echo", &["finished"], 20).await;
    assert_eq!(run["exit_code"], 0, "{run}");
    assert!(run["output"].as_str().unwrap().contains("bonjour"), "{run}");
    assert!(
        !run["output"].as_str().unwrap().contains("abc123secret"),
        "{run}"
    );
    let (status, body) = submit(&f, "tok-vm", "it-echo", json!({ "cmd": cmd })).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["run"]["replayed"], true);
    // Sortie paginée.
    let (status, body) = http(
        &f,
        "GET",
        "/api/v1/run/it-echo/output?offset=0&limit=7",
        Some("tok-dash"),
        None,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["output"], "bonjour");
    assert_eq!(body["next_offset"], 7);

    // Parallélisme : deux sleeps tournent en même temps (voies).
    submit(
        &f,
        "tok-dash",
        "it-par1",
        json!({ "cmd": sleep_cmd(2), "lane": "w1" }),
    )
    .await;
    submit(
        &f,
        "tok-dash",
        "it-par2",
        json!({ "cmd": sleep_cmd(2), "lane": "w2" }),
    )
    .await;
    let par1 = wait_status(&f, "it-par1", &["running"], 10).await;
    let par2 = wait_status(&f, "it-par2", &["running"], 10).await;
    assert_eq!(par1["status"], "running");
    assert_eq!(par2["status"], "running", "pas de parallélisme : {par2}");

    // Mutex repo : même tag git:Eve, le second attend le premier.
    submit(
        &f,
        "tok-dash",
        "it-git1",
        json!({ "cmd": sleep_cmd(2), "tags": ["git:Eve"] }),
    )
    .await;
    submit(
        &f,
        "tok-dash",
        "it-git2",
        json!({ "cmd": echo_cmd("git2"), "tags": ["git:Eve"] }),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    let (_, body) = http(&f, "GET", "/api/v1/run/it-git2", Some("tok-dash"), None).await;
    assert_eq!(body["run"]["status"], "queued", "{body}");
    assert!(
        body["run"]["deferred_reason"]
            .as_str()
            .unwrap_or("")
            .starts_with("mutex_git"),
        "{body}"
    );
    wait_status(&f, "it-git2", &["finished"], 20).await;
    wait_status(&f, "it-par1", &["finished"], 20).await;
    wait_status(&f, "it-par2", &["finished"], 20).await;

    // Timeout borné + annulation en cours.
    submit(
        &f,
        "tok-dash",
        "it-timeout",
        json!({ "cmd": sleep_cmd(10), "timeout_s": 1 }),
    )
    .await;
    let run = wait_status(&f, "it-timeout", &["timeout"], 20).await;
    assert_eq!(run["exit_code"], 124);
    submit(&f, "tok-dash", "it-cancel", json!({ "cmd": sleep_cmd(10) })).await;
    wait_status(&f, "it-cancel", &["running"], 10).await;
    let (status, _) = http(
        &f,
        "POST",
        "/api/v1/run/commands",
        Some("tok-dash"),
        Some(json!({
            "id": "it-cancel-req", "type": "run.cancel",
            "payload": { "id": "it-cancel" },
        })),
    )
    .await;
    assert_eq!(status, 200);
    let run = wait_status(&f, "it-cancel", &["cancelled"], 20).await;
    assert_eq!(run["exit_code"], 130);

    // Commande WSS run.submit + événements reçus sans secret.
    let cmd_env = Envelope::new(
        Kind::Command,
        "run.submit",
        "run",
        "dashboard-pc",
        json!({ "cmd": echo_cmd("wss token=xyz987secret") }),
    );
    let wss_id = cmd_env.id.clone();
    dash_ws
        .send(Message::Text(
            serde_json::to_string(&cmd_env).unwrap().into(),
        ))
        .await
        .unwrap();
    let mut seen = Vec::new();
    let deadline = tokio::time::sleep(Duration::from_secs(15));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => break,
            msg = dash_ws.next() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        assert!(!text.contains("xyz987secret"), "secret fuité WSS");
                        assert!(!text.contains("abc123secret"), "secret fuité WSS");
                        if let Ok(env) = serde_json::from_str::<Envelope>(&text) {
                            if env.typ.starts_with("run.") {
                                seen.push(env.typ.clone());
                            }
                        }
                    }
                    _ => break,
                }
            }
        }
        if seen.contains(&"run.snapshot".to_string())
            && seen.contains(&"run.command_result".to_string())
            && seen.iter().filter(|t| *t == "run.finished").count() >= 2
        {
            break;
        }
    }
    assert!(seen.contains(&"run.snapshot".to_string()), "{seen:?}");
    assert!(seen.contains(&"run.queued".to_string()), "{seen:?}");
    assert!(seen.contains(&"run.finished".to_string()), "{seen:?}");
    assert!(seen.contains(&"run.command_result".to_string()), "{seen:?}");
    wait_status(&f, &wss_id, &["finished"], 20).await;

    // Health + liste : pont en ligne, v5 annoncée intacte, bascule non appliquée.
    let (status, body) = http(&f, "GET", "/api/v1/health", Some("tok-dash"), None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["run"]["bridge_online"], true, "{body}");
    assert_eq!(body["run"]["v5_executor"], "prod-intacte");
    assert_eq!(body["run"]["bascule"], "preparee_non_appliquee");
    let (status, body) = http(&f, "GET", "/api/v1/run?limit=5", Some("tok-dash"), None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["executor"], "core-shadow");

    // Arrêt propre du pont de test + nettoyage.
    let _ = std::fs::write(f.dir.join("run-shadow/bridge.stop"), "stop");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let _ = std::fs::remove_dir_all(&f.dir);
}
