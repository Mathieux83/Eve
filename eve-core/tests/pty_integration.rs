//! Integration etape 8 : PTY unifie backend shadow.
//! Core orchestre (canal pty, scopes dashboard pty:read/write, iPhone
//! aucun acces meme scopes fuites, agent-vm seul executant), faux agent
//! scripte sur la meme connexion WSS unique, reconnexion sans doublon,
//! controleur unique, flood sortie sans coupure rate-limit, API
//! liste/detail/scrollback. Le shell reel est prouve cote agent VM
//! (pty_agent unix) et en live shadow.
use eve_core::auth::{hash_token, AuthStore, ClientRecord};
use eve_core::config::Config;
use eve_core::hub::Hub;
use eve_core::protocol::{Envelope, Kind};
use eve_core::store::MemoryStore;
use eve_core::transport::{start, AppState};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::Message;

struct Fixture {
    addr: std::net::SocketAddr,
    #[allow(dead_code)]
    dir: std::path::PathBuf,
    agent_opens: Arc<AtomicU64>,
}

async fn fixture() -> Fixture {
    static FIXTURE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "eve-core-pty-it-{}-{}-{}",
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
            &["pty:read", "pty:write", "agents:read"],
        ),
        rec("agent-vm", "agent-vm", "tok-vm", &["pty:execute"]),
        // Scopes PTY volontaires sur iPhone : aucun acces quand meme.
        rec(
            "iphone",
            "iphone",
            "tok-iphone",
            &["pty:read", "pty:write", "pty:execute"],
        ),
        rec("sans-scope", "dashboard-pc", "tok-none", &[]),
    ]);
    let state = AppState::new(cfg, auth, Hub::new(Arc::new(MemoryStore::default())));
    state.refresh_shadow(false).unwrap();
    let addrs = start(state).await.unwrap();
    let agent_opens = Arc::new(AtomicU64::new(0));
    spawn_fake_agent(addrs[0], agent_opens.clone());
    let fixture = Fixture {
        addr: addrs[0],
        dir,
        agent_opens,
    };
    // Registration agent : poller health (le tick shadow du serveur
    // de test partage le runtime mono-thread, delais variables).
    for _ in 0..50 {
        let (_, health) = http(&fixture, "GET", "/api/v1/health", Some("tok-dash"), None).await;
        if health["pty"]["agent_online"] == true {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    fixture
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    ws: Ws,
    inbox: Vec<Envelope>,
    client_id: String,
}

impl Client {
    async fn connect(addr: std::net::SocketAddr, client_id: &str, token: &str) -> Self {
        let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
            .await
            .unwrap();
        let hello = Envelope::new(
            Kind::Control,
            "sys.hello",
            "sys",
            client_id,
            json!({
                "client_id": client_id, "token": token,
                "protocol_versions": [1],
                "channels": ["sys", "pty", "agents"], "last_seq": 0,
            }),
        );
        ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
            .await
            .unwrap();
        let mut client = Self {
            ws,
            inbox: Vec::new(),
            client_id: client_id.into(),
        };
        client.wait_for("sys.welcome").await;
        client
    }
    async fn send_env(&mut self, env: &Envelope) {
        self.ws
            .send(Message::Text(serde_json::to_string(env).unwrap().into()))
            .await
            .unwrap();
    }
    async fn command(&mut self, typ: &str, payload: Value) -> String {
        let env = Envelope::new(Kind::Command, typ, "pty", &self.client_id, payload);
        let id = env.id.clone();
        self.send_env(&env).await;
        id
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
    async fn wait_for_any(&mut self, types: &[&str]) -> Envelope {
        if let Some(pos) = self
            .inbox
            .iter()
            .position(|e| types.contains(&e.typ.as_str()))
        {
            return self.inbox.remove(pos);
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        loop {
            let msg = tokio::time::timeout_at(deadline, self.ws.next())
                .await
                .unwrap_or_else(|_| panic!("timeout attente {types:?}"))
                .expect("connexion fermee")
                .expect("message WS");
            if let Message::Text(text) = msg {
                let env: Envelope = serde_json::from_str(&text).expect("enveloppe JSON");
                if types.contains(&env.typ.as_str()) {
                    return env;
                }
                self.inbox.push(env);
            }
        }
    }

    async fn wait_output_contains(&mut self, needle: &str) -> String {
        let mut acc = String::new();
        // Rejouer d'abord les sorties deja recues.
        let mut rest = Vec::new();
        for env in self.inbox.drain(..) {
            if env.typ == "pty.output" {
                let bytes =
                    eve_core::chat::base64_decode(env.payload["data_b64"].as_str().unwrap_or(""))
                        .unwrap_or_default();
                acc.push_str(&String::from_utf8_lossy(&bytes));
            } else {
                rest.push(env);
            }
        }
        self.inbox = rest;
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

fn spawn_fake_agent(addr: std::net::SocketAddr, opens: Arc<AtomicU64>) {
    tokio::spawn(async move {
        let mut agent = Client::connect(addr, "agent-vm", "tok-vm").await;
        let mut seq: u64 = 0;
        let send_output = |session_id: &str, text: &str, seq: &mut u64| {
            *seq += 1;
            Envelope::new(
                Kind::Event,
                "pty.output",
                "pty",
                "agent-vm",
                json!({
                    "session_id": session_id, "pty_seq": *seq,
                    "data_b64": eve_core::chat::base64_encode(text.as_bytes()),
                }),
            )
        };
        loop {
            let msg = match agent.ws.next().await {
                Some(Ok(m)) => m,
                _ => return,
            };
            let Message::Text(text) = msg else { continue };
            let Ok(env) = serde_json::from_str::<Envelope>(&text) else {
                continue;
            };
            let sid = env.payload["session_id"].as_str().unwrap_or("").to_string();
            match env.typ.as_str() {
                "pty.open" => {
                    opens.fetch_add(1, Ordering::SeqCst);
                    let opened = Envelope::new(
                        Kind::Event,
                        "pty.opened",
                        "pty",
                        "agent-vm",
                        json!({
                            "session_id": sid, "pid": 4242,
                            "cols": env.payload["cols"], "rows": env.payload["rows"],
                        }),
                    );
                    agent.send_env(&opened).await;
                    let out = send_output(&sid, "prompt-fake$ ", &mut seq);
                    agent.send_env(&out).await;
                }
                "pty.input" => {
                    let data = eve_core::chat::base64_decode(
                        env.payload["data_b64"].as_str().unwrap_or(""),
                    )
                    .unwrap_or_default();
                    let text = String::from_utf8_lossy(&data).to_string();
                    if text.contains("FLOOD") {
                        for i in 0..200 {
                            let out = send_output(&sid, &format!("flood-{i}\n"), &mut seq);
                            agent.send_env(&out).await;
                        }
                        let out = send_output(&sid, "flood-fini\n", &mut seq);
                        agent.send_env(&out).await;
                    } else {
                        let out = send_output(&sid, &format!("recu:{text}"), &mut seq);
                        agent.send_env(&out).await;
                    }
                }
                "pty.resize" => {
                    let out = send_output(
                        &sid,
                        &format!("resize {}x{}\n", env.payload["cols"], env.payload["rows"]),
                        &mut seq,
                    );
                    agent.send_env(&out).await;
                }
                "pty.close" => {
                    let exited = Envelope::new(
                        Kind::Event,
                        "pty.exited",
                        "pty",
                        "agent-vm",
                        json!({
                            "session_id": sid, "exit_code": 0,
                            "reason": "dashboard_close",
                        }),
                    );
                    agent.send_env(&exited).await;
                }
                _ => {}
            }
        }
    });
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

#[tokio::test]
async fn flux_complet_open_input_resize_scrollback_close() {
    let f = fixture().await;
    let mut dash = Client::connect(f.addr, "dashboard-pc", "tok-dash").await;
    let snap = dash.wait_for("pty.snapshot").await;
    assert_eq!(snap.payload["agent_online"], true);
    assert_eq!(snap.payload["relay_fallback"], "8767/8768_conserve");

    dash.command(
        "pty.open",
        json!({"session_id": "session-it-1", "target": "vm", "cols": 100, "rows": 30}),
    )
    .await;
    let result = dash.wait_for("pty.command_result").await;
    assert_eq!(result.payload["session"]["pid"], 4242);
    assert_eq!(result.payload["session"]["state"], "open");
    dash.wait_output_contains("prompt-fake$").await;

    dash.command(
        "pty.input",
        json!({
            "session_id": "session-it-1",
            "data_b64": eve_core::chat::base64_encode(b"ls -la\n"),
        }),
    )
    .await;
    dash.wait_output_contains("recu:ls -la").await;

    dash.command(
        "pty.resize",
        json!({"session_id": "session-it-1", "cols": 132, "rows": 43}),
    )
    .await;
    dash.wait_output_contains("resize 132x43").await;

    // API liste/detail/scrollback (dashboard pty:read).
    let (status, body) = http(&f, "GET", "/api/v1/pty", Some("tok-dash"), None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["sessions"][0]["session_id"], "session-it-1");
    let (status, body) = http(
        &f,
        "GET",
        "/api/v1/pty/session-it-1/scrollback",
        Some("tok-dash"),
        None,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let scrollback = String::from_utf8_lossy(
        &eve_core::chat::base64_decode(body["data_b64"].as_str().unwrap()).unwrap(),
    )
    .to_string();
    assert!(scrollback.contains("prompt-fake$"), "{scrollback:?}");
    assert!(scrollback.contains("recu:ls -la"), "{scrollback:?}");

    dash.command("pty.close", json!({"session_id": "session-it-1"}))
        .await;
    let exited = dash.wait_for("pty.exited").await;
    assert_eq!(exited.payload["session"]["exit_code"], 0);
    let (status, body) = http(
        &f,
        "GET",
        "/api/v1/pty/session-it-1",
        Some("tok-dash"),
        None,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["session"]["state"], "exited");
}

#[tokio::test]
async fn negatifs_scopes_iphone_spoof_cible_pc() {
    let f = fixture().await;
    // iPhone : canal refuse + commande refusee malgre scopes fuites.
    let mut iphone = Client::connect(f.addr, "iphone", "tok-iphone").await;
    let err = iphone.wait_for("sys.error").await;
    assert_eq!(err.payload["details"]["reason"], "iphone_aucun_acces_pty");
    iphone
        .command(
            "pty.open",
            json!({"session_id": "session-iphone", "cols": 80, "rows": 24}),
        )
        .await;
    let err = iphone.wait_for("sys.error").await;
    assert_eq!(err.payload["code"], "forbidden_scope");
    let (status, _) = http(&f, "GET", "/api/v1/pty", Some("tok-iphone"), None).await;
    assert_eq!(status, 403);

    // Sans scope : refuse.
    let mut none = Client::connect(f.addr, "sans-scope", "tok-none").await;
    none.command(
        "pty.open",
        json!({"session_id": "session-none-1", "cols": 80, "rows": 24}),
    )
    .await;
    // La premiere erreur peut etre le refus de canal ; chercher la
    // seconde si besoin.
    let err = none.wait_for("sys.error").await;
    assert_eq!(err.payload["code"], "forbidden_scope");

    // Dashboard spoof sortie agent : refuse executant.
    let mut dash = Client::connect(f.addr, "dashboard-pc", "tok-dash").await;
    let spoof = Envelope::new(
        Kind::Event,
        "pty.output",
        "pty",
        "dashboard-pc",
        json!({
            "session_id": "session-it-1", "pty_seq": 999,
            "data_b64": eve_core::chat::base64_encode(b"spoof"),
        }),
    );
    dash.send_env(&spoof).await;
    let err = dash.wait_for("sys.error").await;
    assert_eq!(err.payload["code"], "forbidden_scope");
    assert_eq!(err.payload["details"]["reason"], "agent_vm_seul_executant");

    // Cible PC sans pont frais : refus type 8.2, aucune session fantome.
    dash.command(
        "pty.open",
        json!({"session_id": "session-pc-1", "target": "pc", "cols": 80, "rows": 24}),
    )
    .await;
    let err = dash.wait_for("sys.error").await;
    assert_eq!(err.payload["code"], "pty_pc_bridge_offline");
    assert_eq!(err.payload["details"]["point"], "8.2");
    dash.command(
        "pty.open",
        json!({"session_id": "session-dims-1", "cols": 10, "rows": 24}),
    )
    .await;
    let err = dash.wait_for("sys.error").await;
    assert_eq!(err.payload["code"], "validation_failed");
    // Aucune session fantome creee par les refus.
    let (status, body) = http(&f, "GET", "/api/v1/pty", Some("tok-dash"), None).await;
    assert_eq!(status, 200);
    assert_eq!(body["sessions"].as_array().unwrap().len(), 0, "{body}");
}

#[tokio::test]
async fn reconnexion_rattache_sans_doublon_controleur_unique() {
    let f = fixture().await;
    let mut dash = Client::connect(f.addr, "dashboard-pc", "tok-dash").await;
    dash.command(
        "pty.open",
        json!({"session_id": "session-it-2", "cols": 80, "rows": 24}),
    )
    .await;
    dash.wait_for("pty.command_result").await;
    dash.wait_output_contains("prompt-fake$").await;
    assert_eq!(f.agent_opens.load(Ordering::SeqCst), 1);

    // Deuxieme connexion pendant controle : conflit.
    let mut dash2 = Client::connect(f.addr, "dashboard-pc", "tok-dash").await;
    dash2
        .command(
            "pty.open",
            json!({"session_id": "session-it-2", "cols": 80, "rows": 24}),
        )
        .await;
    let err = dash2.wait_for("sys.error").await;
    assert_eq!(err.payload["code"], "conflict");
    assert_eq!(err.payload["details"]["reason"], "single_controller");
    dash2
        .command(
            "pty.input",
            json!({
                "session_id": "session-it-2",
                "data_b64": eve_core::chat::base64_encode(b"vole\n"),
            }),
        )
        .await;
    let err = dash2.wait_for("sys.error").await;
    assert_eq!(err.payload["code"], "conflict");

    // Deconnexion controleur, rattachement : meme shell, rejeu.
    drop(dash);
    // Le detachement serveur peut prendre un tick : conflit est
    // retryable, on retente l'ouverture (contrat Jade).
    let mut result = None;
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(300)).await;
        dash2
            .command(
                "pty.open",
                json!({"session_id": "session-it-2", "cols": 80, "rows": 24}),
            )
            .await;
        let env = dash2
            .wait_for_any(&["pty.command_result", "sys.error"])
            .await;
        if env.typ == "pty.command_result" {
            result = Some(env);
            break;
        }
        assert_eq!(env.payload["code"], "conflict");
    }
    let result = result.expect("rattachement apres detachement");
    assert_eq!(result.payload["reattached"], true);
    assert_eq!(result.payload["session"]["pid"], 4242);
    dash2.wait_output_contains("prompt-fake$").await;
    assert_eq!(
        f.agent_opens.load(Ordering::SeqCst),
        1,
        "aucun second shell apres reconnexion"
    );
    dash2
        .command("pty.close", json!({"session_id": "session-it-2"}))
        .await;
    dash2.wait_for("pty.exited").await;
}

#[tokio::test]
async fn flood_sortie_sans_coupure_entree_preservee() {
    let f = fixture().await;
    let mut dash = Client::connect(f.addr, "dashboard-pc", "tok-dash").await;
    dash.command(
        "pty.open",
        json!({"session_id": "session-it-3", "cols": 80, "rows": 24}),
    )
    .await;
    dash.wait_for("pty.command_result").await;
    dash.command(
        "pty.input",
        json!({
            "session_id": "session-it-3",
            "data_b64": eve_core::chat::base64_encode(b"FLOOD\n"),
        }),
    )
    .await;
    // 200 chunks > compteur generique 120/10 s : aucune coupure.
    let out = dash.wait_output_contains("flood-fini").await;
    assert!(out.contains("flood-0"), "debut flood perdu");
    assert!(out.contains("flood-199"), "fin flood perdue");
    // Entree toujours traitee apres flood (Ctrl+C + commande).
    dash.command(
        "pty.input",
        json!({
            "session_id": "session-it-3",
            "data_b64": eve_core::chat::base64_encode(b"\x03echo apres\n"),
        }),
    )
    .await;
    dash.wait_output_contains("recu:").await;
    dash.command("pty.close", json!({"session_id": "session-it-3"}))
        .await;
    dash.wait_for("pty.exited").await;
}
