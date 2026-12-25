//! Migration shadow sans UAC (Adam ID 11, sous Bob ID 1) : preuves
//! repetables sur Core ephemere port 0, dossiers temporaires, jetons
//! factices. Aucun port 2027, aucun secret prod, aucune bascule prod,
//! v5 et write-queue jamais supprimees ni utilisees comme canal :
//!   - panel : ecritures CAS repetees via Core, zero write-queue creee ;
//!   - chat bridge : inbox durable + reponse outbox sans passer par v5 ;
//!   - 5.2 : observation double ecriture repetee, zero perte/doublon ;
//!   - 8.1 : PTY Core observe (open/input/scrollback/health), relay
//!     conserve en fallback, jamais contacte ici ;
//!   - 7.3 : send-command client Core shadow puis retour v5 temp.
//!
//! Pret pour integration Tim ID 6 dans feat : fichier nouveau disjoint.
use eve_core::auth::{hash_token, AuthStore, ClientRecord};
use eve_core::chat_inbox::{ChatInbox, ChatOutbox, INBOX_FILE, OUTBOX_FILE, WAKE_FILE};
use eve_core::config::Config;
use eve_core::hub::Hub;
use eve_core::panel::{ConfigKey, PanelExecutor};
use eve_core::protocol::{Envelope, Kind};
use eve_core::run_client::{Route, RoutedRunClient, RunRequest};
use eve_core::store::MemoryStore;
use eve_core::transport::{start, AppState};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::Message;

struct Fixture {
    addr: std::net::SocketAddr,
    state: Arc<AppState>,
    dir: std::path::PathBuf,
    home: std::path::PathBuf,
    bridge_dir: std::path::PathBuf,
}

static FIXTURE_COUNTER: AtomicU64 = AtomicU64::new(0);

async fn fixture(v5_chat_seed: &str) -> Fixture {
    let dir = std::env::temp_dir().join(format!(
        "eve-core-shadow-migration-{}-{}-{}",
        std::process::id(),
        FIXTURE_COUNTER.fetch_add(1, Ordering::SeqCst),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let home = dir.join("home");
    let bridge_dir = dir.join("bridge");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&bridge_dir).unwrap();
    for key in ConfigKey::all() {
        std::fs::write(
            home.join(key.file_name()),
            format!("# {} shadow\n", key.path_key()),
        )
        .unwrap();
    }
    std::fs::write(
        dir.join("status.json"),
        r#"{"generated_at":"x","agents":[]}"#,
    )
    .unwrap();
    std::fs::write(dir.join("chat.jsonl"), v5_chat_seed).unwrap();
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
            &[
                "panel:read",
                "panel:write",
                "chat:read",
                "chat:write",
                "pty:read",
                "pty:write",
                "run:read",
                "run:write",
                "agents:read",
            ],
        ),
        rec(
            "agent-vm",
            "agent-vm",
            "tok-vm",
            &[
                "panel:execute",
                "chat:read",
                "chat:write",
                "pty:execute",
                "run:read",
                "run:write",
                "agents:read",
            ],
        ),
    ]);
    let state = AppState::new(cfg, auth, Hub::new(Arc::new(MemoryStore::default())));
    state.refresh_shadow(false).unwrap();
    let addrs = start(state.clone()).await.unwrap();
    assert_ne!(addrs[0].port(), 2027, "shadow isole : jamais le port prod");
    Fixture {
        addr: addrs[0],
        state,
        dir,
        home,
        bridge_dir,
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

fn assert_no_write_queue(root: &std::path::Path) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            assert_ne!(
                entry.file_name().to_string_lossy(),
                "write-queue",
                "write-queue creee sous {}",
                path.display()
            );
            if entry.path().is_dir() {
                stack.push(entry.path());
            }
        }
    }
}

/// Agent VM shadow unique : panel (vrai PanelExecutor sur copie temp),
/// PTY scripte, chat depose dans l'inbox durable du bridge.
async fn spawn_agent(f: &Fixture) {
    let executor = Arc::new(PanelExecutor::new(
        f.home.clone(),
        f.dir.join("journal.jsonl"),
    ));
    let bridge_dir = f.bridge_dir.clone();
    let url = format!("ws://{}/ws", f.addr);
    tokio::spawn(async move {
        let mut inbox = ChatInbox::open(&bridge_dir).unwrap();
        let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
        let hello = Envelope::new(
            Kind::Control,
            "sys.hello",
            "sys",
            "agent-vm",
            json!({
                "client_id": "agent-vm", "token": "tok-vm",
                "protocol_versions": [1],
                "channels": ["sys", "panel", "chat", "pty"],
                "last_seq": 0,
            }),
        );
        ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
            .await
            .unwrap();
        let mut pty_seq: u64 = 0;
        while let Some(msg) = ws.next().await {
            let Ok(Message::Text(text)) = msg else { break };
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
            if env.typ.starts_with("chat.") {
                let _ = inbox.handle_event(&env.typ, &env.payload, env.seq);
                continue;
            }
            if env.kind == Kind::Command && env.typ.starts_with("panel.") {
                let command_id = env.payload["command_id"].as_str().unwrap_or("").to_string();
                let actor = env.payload["actor_client_id"]
                    .as_str()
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
                continue;
            }
            let sid = env.payload["session_id"].as_str().unwrap_or("").to_string();
            let send = |typ: &str, payload: Value| {
                Envelope::new(Kind::Event, typ, "pty", "agent-vm", payload)
            };
            match env.typ.as_str() {
                "pty.open" => {
                    let opened = send(
                        "pty.opened",
                        json!({
                            "session_id": sid, "pid": 4242,
                            "cols": env.payload["cols"], "rows": env.payload["rows"],
                        }),
                    );
                    let _ = ws
                        .send(Message::Text(
                            serde_json::to_string(&opened).unwrap().into(),
                        ))
                        .await;
                    pty_seq += 1;
                    let out = send(
                        "pty.output",
                        json!({
                            "session_id": sid, "pty_seq": pty_seq,
                            "data_b64": eve_core::chat::base64_encode(b"prompt-shadow$ "),
                        }),
                    );
                    let _ = ws
                        .send(Message::Text(serde_json::to_string(&out).unwrap().into()))
                        .await;
                }
                "pty.input" => {
                    let data = eve_core::chat::base64_decode(
                        env.payload["data_b64"].as_str().unwrap_or(""),
                    )
                    .unwrap_or_default();
                    let text = String::from_utf8_lossy(&data).to_string();
                    pty_seq += 1;
                    let out = send(
                        "pty.output",
                        json!({
                            "session_id": sid, "pty_seq": pty_seq,
                            "data_b64": eve_core::chat::base64_encode(
                                format!("recu:{text}").as_bytes()
                            ),
                        }),
                    );
                    let _ = ws
                        .send(Message::Text(serde_json::to_string(&out).unwrap().into()))
                        .await;
                }
                "pty.close" => {
                    let exited = send(
                        "pty.exited",
                        json!({
                            "session_id": sid, "exit_code": 0,
                            "reason": "dashboard_close",
                        }),
                    );
                    let _ = ws
                        .send(Message::Text(
                            serde_json::to_string(&exited).unwrap().into(),
                        ))
                        .await;
                }
                _ => {}
            }
        }
    });
    // Enregistrement agent : poller health borne.
    for _ in 0..50 {
        let (status, health) = http(f, "GET", "/api/v1/health", Some("tok-dash"), None, "").await;
        if status == 200
            && health["panel"]["agent_online"] == true
            && health["pty"]["agent_online"] == true
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("agent shadow jamais en ligne (panel+pty)");
}

async fn chat_cmd(f: &Fixture, token: &str, id: &str, payload: Value) -> (u16, Value) {
    http(
        f,
        "POST",
        "/api/v1/chat/commands",
        Some(token),
        Some(json!({ "type": "chat.post", "id": id, "payload": payload })),
        "",
    )
    .await
}

async fn chat_messages(f: &Fixture) -> Value {
    let (status, body) = http(
        f,
        "GET",
        "/api/v1/chat/main/messages?limit=500",
        Some("tok-dash"),
        None,
        "",
    )
    .await;
    assert_eq!(status, 200, "{body}");
    body
}

#[tokio::test]
async fn panel_ecritures_cas_repetees_sans_write_queue() {
    let f = fixture("").await;
    spawn_agent(&f).await;
    for i in 1..=3 {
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
        let base = body["result"]["sha256"].as_str().unwrap().to_string();
        let (status, body) = http(
            &f,
            "PUT",
            "/api/v1/panel/files/tools",
            Some("tok-dash"),
            Some(json!({
                "id": format!("cmd-shadow-panel-{i}"),
                "content": format!("# outils shadow {i}\n"),
            })),
            &format!("if-match: \"{base}\"\r\n"),
        )
        .await;
        assert_eq!(status, 200, "ecriture {i}: {body}");
        assert_eq!(body["result"]["replayed"], false, "{body}");
        let bak = body["result"]["backup_name"].as_str().unwrap();
        assert!(f.home.join(bak).exists(), "backup {i} absent");
        assert_eq!(
            std::fs::read_to_string(f.home.join("TOOLS.md")).unwrap(),
            format!("# outils shadow {i}\n")
        );
        assert_no_write_queue(&f.dir);
    }
    let journal = std::fs::read_to_string(f.dir.join("journal.jsonl")).unwrap();
    for i in 1..=3 {
        assert!(
            journal.contains(&format!("cmd-shadow-panel-{i}")),
            "journal sans cmd {i}"
        );
    }
    let (status, health) = http(&f, "GET", "/api/v1/health", Some("tok-dash"), None, "").await;
    assert_eq!(status, 200, "{health}");
    assert_eq!(health["panel"]["agent_online"], true);
    assert_eq!(health["panel"]["write_queue_v5"], "fallback_conserve");
    assert_no_write_queue(&f.dir);
    let _ = std::fs::remove_dir_all(&f.dir);
}

#[tokio::test]
async fn chat_bridge_inbox_reponse_sans_v5() {
    let f = fixture("").await;
    spawn_agent(&f).await;
    let v5_before = std::fs::read_to_string(f.dir.join("chat.jsonl")).unwrap();

    let (status, body) = chat_cmd(
        &f,
        "tok-dash",
        "cmd-shadow-chat-1",
        json!({
            "channel": "main",
            "text": "message shadow bridge",
            "id": "msg-shadow-bridge-1",
        }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["message"]["author"], "mathieux");

    // Inbox durable du bridge : depot unique + signal de reveil.
    let inbox_path = f.bridge_dir.join(INBOX_FILE);
    let mut lines = Vec::new();
    for _ in 0..50 {
        if let Ok(text) = std::fs::read_to_string(&inbox_path) {
            lines = text.lines().map(str::to_string).collect();
            if !lines.is_empty() {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(lines.len(), 1, "inbox bridge: {lines:?}");
    let record: Value = serde_json::from_str(&lines[0]).unwrap();
    assert_eq!(record["message_id"], "msg-shadow-bridge-1");
    assert_eq!(record["text"], "message shadow bridge");
    let wake = std::fs::read_to_string(f.bridge_dir.join(WAKE_FILE)).unwrap();
    assert_eq!(wake.lines().count(), 1);

    // Replay du meme evenement : aucun second depot (dedup durable).
    let mut reopened = ChatInbox::open(&f.bridge_dir).unwrap();
    let deposited = reopened
        .handle_event(
            "chat.message_posted",
            &json!({ "message": record["message"] }),
            None,
        )
        .unwrap();
    assert_eq!(deposited, 0);
    assert_eq!(
        std::fs::read_to_string(&inbox_path)
            .unwrap()
            .lines()
            .count(),
        1
    );

    // Reponse Eve via outbox du bridge, envoyee a Core en agent-vm.
    std::fs::write(
        f.bridge_dir.join(OUTBOX_FILE),
        "{\"id\":\"msg-shadow-eve-1\",\"type\":\"chat.post\",\"text\":\"reponse Eve shadow\"}\n",
    )
    .unwrap();
    let mut outbox = ChatOutbox::open(&f.bridge_dir).unwrap();
    let (commands, offset, invalid) = outbox.poll().unwrap();
    assert_eq!(invalid, 0);
    assert_eq!(commands.len(), 1);
    outbox.commit(offset).unwrap();
    assert_eq!(
        outbox.poll().unwrap().0.len(),
        0,
        "outbox relue apres commit"
    );
    let (status, body) = chat_cmd(&f, "tok-vm", &commands[0].id, commands[0].payload.clone()).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["message"]["author"], "eve");

    let messages = chat_messages(&f).await;
    assert_eq!(messages["counts"]["total"], 2, "{messages}");
    let texts: Vec<&str> = messages["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["text"].as_str().unwrap())
        .collect();
    assert!(texts.contains(&"message shadow bridge"), "{texts:?}");
    assert!(texts.contains(&"reponse Eve shadow"), "{texts:?}");
    // v5 jamais ecrite ni lue comme canal de reponse.
    assert_eq!(
        std::fs::read_to_string(f.dir.join("chat.jsonl")).unwrap(),
        v5_before
    );
    assert_no_write_queue(&f.dir);
    let _ = std::fs::remove_dir_all(&f.dir);
}

#[tokio::test]
async fn double_ecriture_5_2_observation_repete_sans_perte_ni_doublon() {
    let seed = concat!(
        "{\"id\":\"11111111-1111-4111-8111-111111111111\",\"from\":\"mathieux\",\"text\":\"salut Eve\",\"ts\":\"2026-12-20T20:32:35.195+00:00\",\"type\":\"msg\"}\n",
        "{\"id\":\"22222222-2222-4222-8222-222222222222\",\"from\":\"eve\",\"text\":\"salut Mathieux\",\"ts\":\"2026-12-20T20:33:00.000+00:00\",\"type\":\"msg\"}\n",
    );
    let f = fixture(seed).await;
    assert_eq!(chat_messages(&f).await["counts"]["total"], 2);

    // Double ecriture observee : un message arrive par v5, un par Core.
    let mut v5 = std::fs::read_to_string(f.dir.join("chat.jsonl")).unwrap();
    v5.push_str("{\"id\":\"33333333-3333-4333-8333-333333333333\",\"from\":\"mathieux\",\"text\":\"nouveau v5 observe\",\"ts\":\"2026-12-25T19:35:00.000+00:00\",\"type\":\"msg\"}\n");
    std::fs::write(f.dir.join("chat.jsonl"), &v5).unwrap();
    let (status, body) = chat_cmd(
        &f,
        "tok-dash",
        "cmd-shadow-5-2",
        json!({
            "channel": "main",
            "text": "nouveau Core observe",
            "id": "msg-shadow-5-2",
        }),
    )
    .await;
    assert_eq!(status, 200, "{body}");

    // Observation repetee : reconciliation rejouee, compte stable.
    for round in 1..=3 {
        f.state.refresh_shadow(true).unwrap();
        let messages = chat_messages(&f).await;
        assert_eq!(messages["counts"]["total"], 4, "round {round}: {messages}");
        let ids: HashSet<&str> = messages["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids.len(), 4, "doublon round {round}: {ids:?}");
        let texts: Vec<&str> = messages["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["text"].as_str().unwrap())
            .collect();
        for expected in [
            "salut Eve",
            "salut Mathieux",
            "nouveau v5 observe",
            "nouveau Core observe",
        ] {
            assert!(texts.contains(&expected), "perte {expected} round {round}");
        }
    }
    let (status, health) = http(&f, "GET", "/api/v1/health", Some("tok-dash"), None, "").await;
    assert_eq!(status, 200, "{health}");
    assert_eq!(health["chat"]["messages_total"], 4);
    let _ = std::fs::remove_dir_all(&f.dir);
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct DashClient {
    ws: Ws,
    inbox: Vec<Envelope>,
}

impl DashClient {
    async fn connect(addr: std::net::SocketAddr) -> Self {
        let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
            .await
            .unwrap();
        let hello = Envelope::new(
            Kind::Control,
            "sys.hello",
            "sys",
            "dashboard-pc",
            json!({
                "client_id": "dashboard-pc", "token": "tok-dash",
                "protocol_versions": [1],
                "channels": ["sys", "pty"],
                "last_seq": 0,
            }),
        );
        ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
            .await
            .unwrap();
        let mut client = Self {
            ws,
            inbox: Vec::new(),
        };
        client.wait_for("sys.welcome").await;
        client
    }

    async fn command(&mut self, typ: &str, payload: Value) {
        let env = Envelope::new(Kind::Command, typ, "pty", "dashboard-pc", payload);
        self.ws
            .send(Message::Text(serde_json::to_string(&env).unwrap().into()))
            .await
            .unwrap();
    }

    async fn wait_for(&mut self, typ: &str) -> Envelope {
        if let Some(pos) = self.inbox.iter().position(|e| e.typ == typ) {
            return self.inbox.remove(pos);
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        loop {
            let msg = tokio::time::timeout_at(deadline, self.ws.next())
                .await
                .unwrap_or_else(|_| panic!("timeout attente {typ}, inbox={:?}", self.inbox))
                .expect("flux WS ferme")
                .expect("erreur WS");
            if let Message::Text(text) = msg {
                let env: Envelope = serde_json::from_str(&text).unwrap();
                if env.typ == typ {
                    return env;
                }
                self.inbox.push(env);
            }
        }
    }

    async fn wait_output_contains(&mut self, needle: &str) -> String {
        let mut acc = String::new();
        while !acc.contains(needle) {
            let env = self.wait_for("pty.output").await;
            let bytes =
                eve_core::chat::base64_decode(env.payload["data_b64"].as_str().unwrap_or(""))
                    .unwrap_or_default();
            acc.push_str(&String::from_utf8_lossy(&bytes));
        }
        acc
    }
}

#[tokio::test]
async fn pty_core_8_1_observe_sans_relay() {
    let f = fixture("").await;
    spawn_agent(&f).await;
    let mut dash = DashClient::connect(f.addr).await;
    let snap = dash.wait_for("pty.snapshot").await;
    assert_eq!(snap.payload["agent_online"], true, "{snap:?}");
    assert_eq!(snap.payload["relay_fallback"], "8767/8768_conserve");

    dash.command(
        "pty.open",
        json!({
            "session_id": "session-shadow-8-1",
            "target": "vm", "cols": 100, "rows": 30,
        }),
    )
    .await;
    let result = dash.wait_for("pty.command_result").await;
    assert_eq!(result.payload["session"]["pid"], 4242, "{result:?}");
    assert_eq!(result.payload["session"]["state"], "open");
    dash.wait_output_contains("prompt-shadow$").await;
    dash.command(
        "pty.input",
        json!({
            "session_id": "session-shadow-8-1",
            "data_b64": eve_core::chat::base64_encode(b"echo shadow-8-1\n"),
        }),
    )
    .await;
    dash.wait_output_contains("recu:echo shadow-8-1").await;

    // Observation par API : liste, scrollback, health.
    let (status, body) = http(&f, "GET", "/api/v1/pty", Some("tok-dash"), None, "").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["sessions"][0]["session_id"], "session-shadow-8-1");
    let (status, body) = http(
        &f,
        "GET",
        "/api/v1/pty/session-shadow-8-1/scrollback",
        Some("tok-dash"),
        None,
        "",
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let scrollback = String::from_utf8_lossy(
        &eve_core::chat::base64_decode(body["data_b64"].as_str().unwrap()).unwrap(),
    )
    .to_string();
    assert!(scrollback.contains("prompt-shadow$"), "{scrollback:?}");
    assert!(
        scrollback.contains("recu:echo shadow-8-1"),
        "{scrollback:?}"
    );
    let (status, health) = http(&f, "GET", "/api/v1/health", Some("tok-dash"), None, "").await;
    assert_eq!(status, 200, "{health}");
    assert_eq!(health["pty"]["agent_online"], true, "{health}");

    dash.command("pty.close", json!({ "session_id": "session-shadow-8-1" }))
        .await;
    let exited = dash.wait_for("pty.exited").await;
    assert_eq!(exited.payload["session"]["exit_code"], 0);
    let _ = std::fs::remove_dir_all(&f.dir);
}

#[tokio::test]
async fn send_command_client_core_shadow_puis_retour_v5() {
    let f = fixture("").await;
    let bridge_dir = f.dir.join("run-shadow");
    let bridge_thread_dir = bridge_dir.clone();
    std::thread::spawn(move || {
        let _ = eve_core::session_bridge::run_bridge(&bridge_thread_dir, false);
    });
    tokio::time::sleep(Duration::from_millis(400)).await;

    let v5_dir = f.dir.join("v5-temp");
    let base = format!("http://127.0.0.1:{}", f.addr.port());
    let mut client = RoutedRunClient::isolated(&base, "tok-vm", v5_dir.clone()).unwrap();
    assert_eq!(client.route(), Route::V5, "defaut fail-closed v5");
    client.switch_to_core_isolated().unwrap();
    assert_eq!(client.route(), Route::Core);
    let echo = if cfg!(windows) {
        "Write-Output 'core-shadow-ok'"
    } else {
        "echo 'core-shadow-ok'"
    };
    let req = RunRequest {
        cmd: echo.into(),
        lane: Some("Adam".into()),
        tags: vec!["shadow-migration".into()],
        cwd: None,
        timeout_s: 30,
    };
    let outcome = tokio::task::spawn_blocking({
        let client = client.clone();
        move || client.submit_and_wait(&req)
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(outcome.route, "core-isole", "{outcome:?}");
    assert_eq!(outcome.exit_code, 0, "{outcome:?}");
    assert!(outcome.output.contains("core-shadow-ok"), "{outcome:?}");
    assert!(
        !v5_dir.join("commands.jsonl").exists(),
        "aucune commande v5 pendant la phase Core shadow"
    );

    // Retour v5 : idempotent, une seule route active, file temp prouvee.
    client.rollback_to_v5();
    client.rollback_to_v5();
    assert_eq!(client.route(), Route::V5);
    let v5_watch = v5_dir.clone();
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let text = std::fs::read_to_string(v5_watch.join("commands.jsonl")).unwrap_or_default();
            if let Some(line) = text.lines().next() {
                let v: Value = serde_json::from_str(line).unwrap();
                let id = v["id"].as_str().unwrap().to_string();
                let results = v5_watch.join("results");
                std::fs::create_dir_all(&results).unwrap();
                std::fs::write(results.join(format!("{id}.txt")), "v5-retour-ok\n").unwrap();
                std::fs::write(results.join(format!("{id}.exit")), "0").unwrap();
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "commande v5 jamais recue"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    let req2 = RunRequest {
        cmd: echo.into(),
        lane: Some("Adam".into()),
        tags: vec![],
        cwd: None,
        timeout_s: 30,
    };
    let outcome2 = tokio::task::spawn_blocking({
        let client = client.clone();
        move || client.submit_and_wait(&req2)
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(outcome2.route, "v5", "{outcome2:?}");
    assert_eq!(outcome2.exit_code, 0, "{outcome2:?}");
    assert!(outcome2.output.contains("v5-retour-ok"), "{outcome2:?}");
    assert_eq!(
        std::fs::read_to_string(v5_dir.join("commands.jsonl"))
            .unwrap()
            .lines()
            .count(),
        1,
        "une seule commande v5 apres retour"
    );
    let _ = std::fs::write(bridge_dir.join("bridge.stop"), "stop");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let _ = std::fs::remove_dir_all(&f.dir);
}
