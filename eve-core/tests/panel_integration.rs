//! Intégration étape 6 : Panneau Eve fichiers API + WSS shadow.
//! Core orchestre/autorise (dashboard panel:read/write, iPhone aucun
//! accès même scopes fuités), agent-vm seul exécutant sur copie
//! temporaire de l'allowlist 7 fichiers (aucun fichier réel touché),
//! CAS sha256, conflit sans écriture, idempotence, événement
//! panel.file_changed, write-queue v5 conservée en fallback.
use eve_core::auth::{hash_token, AuthStore, ClientRecord};
use eve_core::config::Config;
use eve_core::hub::Hub;
use eve_core::panel::{ConfigKey, PanelExecutor};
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
    home: std::path::PathBuf,
}

async fn fixture() -> Fixture {
    static FIXTURE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "eve-core-panel-{}-{}-{}",
        std::process::id(),
        FIXTURE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    for key in ConfigKey::all() {
        std::fs::write(
            home.join(key.file_name()),
            format!("# {} café\n", key.path_key()),
        )
        .unwrap();
    }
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
        heartbeat_ms: 5_000,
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
            &["panel:read", "panel:write", "agents:read"],
        ),
        rec("agent-vm", "agent-vm", "tok-vm", &["panel:execute"]),
        // Scopes panneau volontaires sur iPhone : aucun accès quand même.
        rec(
            "iphone",
            "iphone",
            "tok-iphone",
            &["panel:read", "panel:write", "panel:execute"],
        ),
        rec("sans-scope", "dashboard-pc", "tok-none", &[]),
    ]);
    let state = AppState::new(cfg, auth, Hub::new(Arc::new(MemoryStore::default())));
    state.refresh_shadow(false).unwrap();
    let addrs = start(state).await.unwrap();
    Fixture {
        addr: addrs[0],
        dir,
        home,
    }
}

async fn http(
    f: &Fixture,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
    extra_headers: &str,
) -> (u16, Value) {
    let mut stream = tokio::net::TcpStream::connect(f.addr).await.unwrap();
    let payload = body.map(|b| b.to_string()).unwrap_or_default();
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\ncontent-type: application/json\r\ncontent-length: {}\r\n{extra_headers}",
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

/// Faux agent-vm : même exécutant que le binaire, sur la copie temp.
async fn spawn_agent(f: &Fixture) {
    let executor = Arc::new(PanelExecutor::new(
        f.home.clone(),
        f.dir.join("journal.jsonl"),
    ));
    let url = format!("ws://{}/ws", f.addr);
    tokio::spawn(async move {
        let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
        let hello = Envelope::new(
            Kind::Control,
            "sys.hello",
            "sys",
            "agent-vm",
            json!({
                "client_id": "agent-vm", "token": "tok-vm",
                "protocol_versions": [1], "channels": ["sys", "panel"], "last_seq": 0,
            }),
        );
        ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
            .await
            .unwrap();
        while let Some(msg) = ws.next().await {
            let Ok(Message::Text(text)) = msg else {
                eprintln!("fake agent: fin session {msg:?}");
                break;
            };
            let Ok(env) = serde_json::from_str::<Envelope>(&text) else {
                continue;
            };
            if env.typ == "sys.heartbeat" {
                let hb =
                    Envelope::new(Kind::Control, "sys.heartbeat", "sys", "agent-vm", json!({}));
                let _ = ws
                    .send(Message::Text(serde_json::to_string(&hb).unwrap().into()))
                    .await;
                continue;
            }
            if env.kind == Kind::Command && env.typ.starts_with("panel.") {
                let command_id = env
                    .payload
                    .get("command_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let actor = env
                    .payload
                    .get("actor_client_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("?")
                    .to_string();
                let payload = match executor.execute(&env.typ, &env.payload, &command_id, &actor) {
                    Ok(value) => json!({ "ok": true, "result": value }),
                    Err(e) => json!({ "ok": false, "error": serde_json::to_value(&e).unwrap() }),
                };
                let mut resp =
                    Envelope::new(Kind::Response, "panel.result", "panel", "agent-vm", payload);
                resp.correlation_id = Some(env.id.clone());
                if ws
                    .send(Message::Text(serde_json::to_string(&resp).unwrap().into()))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
}

#[tokio::test]
async fn panneau_api_wss_cas_conflit_idempotence_scopes() {
    let f = fixture().await;
    // Agent hors ligne : 503 typé, fallback write-queue annoncé.
    let (status, body) = http(&f, "GET", "/api/v1/panel/files", Some("tok-dash"), None, "").await;
    assert_eq!(status, 503, "{body}");
    assert_eq!(body["code"], "panel_agent_offline");
    // iPhone aucun accès, même agent en ligne ensuite et scopes fuités.
    let (status, body) = http(
        &f,
        "GET",
        "/api/v1/panel/files",
        Some("tok-iphone"),
        None,
        "",
    )
    .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["details"]["reason"], "iphone_aucun_acces_panel");
    let (status, _) = http(&f, "GET", "/api/v1/panel/files", Some("tok-none"), None, "").await;
    assert_eq!(status, 403);
    let (status, _) = http(&f, "GET", "/api/v1/panel/files", None, None, "").await;
    assert_eq!(status, 401);

    spawn_agent(&f).await;

    // Liste 7 fichiers + lecture réelle de la copie, hash présent.
    let (status, body) = http(&f, "GET", "/api/v1/panel/files", Some("tok-dash"), None, "").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["files"].as_array().unwrap().len(), 7);
    let (status, body) = http(
        &f,
        "GET",
        "/api/v1/panel/files/tools",
        Some("tok-dash"),
        None,
        "",
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["content"], "# tools café\n");
    let base = body["result"]["sha256"].as_str().unwrap().to_string();

    // Traversal / hors allowlist refusés avant l'agent.
    let (status, body) = http(
        &f,
        "GET",
        "/api/v1/files?path=../AGENTS.md",
        Some("tok-dash"),
        None,
        "",
    )
    .await;
    assert_eq!(status, 422, "{body}");
    assert_eq!(body["details"]["reason"], "hors_allowlist");

    // Dashboard abonné panel : reçoit panel.file_changed sans contenu.
    let url = format!("ws://{}/ws", f.addr);
    let (mut dash_ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let hello = Envelope::new(
        Kind::Control,
        "sys.hello",
        "sys",
        "dashboard-pc",
        json!({
            "client_id": "dashboard-pc", "token": "tok-dash",
            "protocol_versions": [1], "channels": ["sys", "panel"], "last_seq": 0,
        }),
    );
    dash_ws
        .send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
        .await
        .unwrap();

    // Écriture CAS via PUT + If-Match.
    let (status, body) = http(
        &f,
        "PUT",
        "/api/v1/panel/files/tools",
        Some("tok-dash"),
        Some(json!({ "id": "cmd-write-1", "content": "# outils café — été\n" })),
        &format!("if-match: \"{base}\"\r\n"),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["replayed"], false);
    let bak = body["result"]["backup_name"].as_str().unwrap().to_string();
    assert!(f.home.join(&bak).exists());
    assert_eq!(
        std::fs::read_to_string(f.home.join("TOOLS.md")).unwrap(),
        "# outils café — été\n"
    );

    // Idempotence : même id, contenu différent ignoré.
    let (status, body) = http(
        &f,
        "PUT",
        "/api/v1/panel/files/tools",
        Some("tok-dash"),
        Some(json!({ "id": "cmd-write-1", "content": "autre", "base_sha256": base })),
        "",
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["replayed"], true);

    // Conflit CAS : base périmée, 409, fichier inchangé.
    let (status, body) = http(
        &f,
        "POST",
        "/api/v1/panel/commands",
        Some("tok-dash"),
        Some(json!({
            "id": "cmd-conflict", "type": "panel.write",
            "payload": { "path_key": "tools", "content": "écrasé", "base_sha256": base },
        })),
        "",
    )
    .await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["code"], "conflict");
    assert_eq!(
        std::fs::read_to_string(f.home.join("TOOLS.md")).unwrap(),
        "# outils café — été\n"
    );

    // Événements reçus : snapshot, file_changed, write_conflict.
    let mut seen = Vec::new();
    let deadline = tokio::time::sleep(Duration::from_secs(3));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => break,
            msg = dash_ws.next() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(env) = serde_json::from_str::<Envelope>(&text) {
                            if env.typ.starts_with("panel.") {
                                assert!(env.payload.get("content").is_none(), "contenu fuité: {}", env.typ);
                                seen.push(env.typ.clone());
                            }
                        }
                    }
                    _ => break,
                }
            }
        }
        if seen.contains(&"panel.file_changed".to_string())
            && seen.contains(&"panel.write_conflict".to_string())
        {
            break;
        }
    }
    assert!(seen.contains(&"panel.snapshot".to_string()), "{seen:?}");
    assert!(seen.contains(&"panel.file_changed".to_string()), "{seen:?}");
    assert!(
        seen.contains(&"panel.write_conflict".to_string()),
        "{seen:?}"
    );

    // Commande WSS panel.read + spoof panel.result refusé.
    let cmd = Envelope::new(
        Kind::Command,
        "panel.read",
        "panel",
        "dashboard-pc",
        json!({ "path_key": "soul" }),
    );
    dash_ws
        .send(Message::Text(serde_json::to_string(&cmd).unwrap().into()))
        .await
        .unwrap();
    let spoof = Envelope::new(
        Kind::Response,
        "panel.result",
        "panel",
        "dashboard-pc",
        json!({ "ok": true, "result": {} }),
    );
    dash_ws
        .send(Message::Text(serde_json::to_string(&spoof).unwrap().into()))
        .await
        .unwrap();
    let mut got_result = false;
    let mut got_spoof_refusal = false;
    let deadline = tokio::time::sleep(Duration::from_secs(3));
    tokio::pin!(deadline);
    while !got_result || !got_spoof_refusal {
        tokio::select! {
            _ = &mut deadline => break,
            msg = dash_ws.next() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(env) = serde_json::from_str::<Envelope>(&text) {
                            if env.typ == "panel.command_result" {
                                assert_eq!(env.payload["result"]["content"], "# soul café\n");
                                got_result = true;
                            }
                            if env.typ == "sys.error"
                                && env.payload["details"]["reason"] == "agent_vm_seul_executant" {
                                got_spoof_refusal = true;
                            }
                        }
                    }
                    _ => break,
                }
            }
        }
    }
    assert!(got_result, "panel.command_result absent");
    assert!(got_spoof_refusal, "spoof panel.result non refusé");

    // Health : agent en ligne, allowlist, fallback write-queue.
    let (status, body) = http(&f, "GET", "/api/v1/health", Some("tok-dash"), None, "").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["panel"]["agent_online"], true, "health={body}");
    assert_eq!(body["panel"]["allowlist"].as_array().unwrap().len(), 7);
    assert_eq!(body["panel"]["write_queue_v5"], "fallback_conserve");
}
