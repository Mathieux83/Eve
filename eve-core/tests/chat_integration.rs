//! Intégration étape 5 : Chat Core shadow (import v5 lecture seule
//! idempotent, double écriture transitoire contrôlée sans bascule prod,
//! modèle auteur/date/édition/suppression douce, pièces jointes API,
//! scopes dashboard écriture shadow / iPhone lecture seule / agent-vm Eve,
//! canal WSS chat snapshot/delta/typing/présence, seq/replay/resync sans
//! perte ni doublon après reconnexion).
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
    state: Arc<AppState>,
    dir: std::path::PathBuf,
}

const V5_LINES: &str = concat!(
    "{\"id\":\"11111111-1111-4111-8111-111111111111\",\"from\":\"mathieux\",\"text\":\"salut Eve\",\"ts\":\"2026-12-20T20:32:35.195+00:00\",\"type\":\"msg\"}\n",
    "{\"id\":\"22222222-2222-4222-8222-222222222222\",\"from\":\"eve\",\"text\":\"salut Mathieux\",\"ts\":\"2026-12-20T20:33:00.000+00:00\",\"type\":\"msg\"}\n",
    "{\"id\":\"22222222-2222-4222-8222-222222222222\",\"from\":\"eve\",\"text\":\"salut Mathieux\",\"ts\":\"2026-12-20T20:33:00.000+00:00\",\"type\":\"msg\"}\n",
    "ligne pas json\n",
    "{\"id\":\"33333333-3333-4333-8333-333333333333\",\"from\":\"mathieux\",\"text\":\"on avance\",\"ts\":\"2026-12-21T09:00:00.000+00:00\",\"type\":\"msg\"}\n",
);

async fn fixture() -> Fixture {
    static FIXTURE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "eve-core-chat-{}-{}-{}",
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
        r#"{"generated_at":"2026-12-25T03:00:00+01:00","agents":[]}"#,
    )
    .unwrap();
    std::fs::write(dir.join("chat.jsonl"), V5_LINES).unwrap();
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
        heartbeat_ms: 5_000, // client de test muet : deadline serveur 11 s, pas de course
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
            &["chat:read", "chat:write", "agents:read"],
        ),
        rec(
            "agent-vm",
            "agent-vm",
            "tok-vm",
            &["chat:read", "chat:write", "agents:read"],
        ),
        // chat:write sur iPhone : seule ecriture du kind (chat, auteur mathieux).
        rec(
            "iphone",
            "iphone",
            "tok-iphone",
            &["chat:read", "chat:write"],
        ),
        rec("lecteur", "dashboard-pc", "tok-lecteur", &["chat:read"]),
        rec("sans-scope", "dashboard-pc", "tok-none", &[]),
    ]);
    let state = AppState::new(cfg, auth, Hub::new(Arc::new(MemoryStore::default())));
    state.refresh_shadow(false).unwrap();
    let addrs = start(state.clone()).await.unwrap();
    Fixture {
        addr: addrs[0],
        state,
        dir,
    }
}

async fn http(
    f: &Fixture,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (u16, String, Value) {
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
    let body = text.split("\r\n\r\n").nth(1).unwrap_or("{}").to_string();
    let value = serde_json::from_str(&body).unwrap_or(Value::Null);
    (status, body, value)
}

async fn cmd(f: &Fixture, token: &str, id: &str, typ: &str, payload: Value) -> (u16, Value) {
    let (s, _, b) = http(
        f,
        "POST",
        "/api/v1/chat/commands",
        Some(token),
        Some(json!({"type": typ, "id": id, "payload": payload})),
    )
    .await;
    (s, b)
}

async fn messages(f: &Fixture, token: &str) -> Value {
    let (s, _, b) = http(
        f,
        "GET",
        "/api/v1/chat/main/messages?limit=500",
        Some(token),
        None,
    )
    .await;
    assert_eq!(s, 200, "{b}");
    b
}

#[tokio::test]
async fn chat_import_post_edit_delete_attachment_scopes_reconciliation() {
    let f = fixture().await;
    // Scopes lecture : sans token 401, sans scope 403, iPhone lecture OK.
    assert_eq!(
        http(&f, "GET", "/api/v1/chat/main/messages", None, None)
            .await
            .0,
        401
    );
    assert_eq!(
        http(
            &f,
            "GET",
            "/api/v1/chat/main/messages",
            Some("tok-none"),
            None
        )
        .await
        .0,
        403
    );
    let b = messages(&f, "tok-iphone").await;
    assert_eq!(b["shadow"], true, "{b}");
    assert_eq!(b["source"], "eve-core-chat-shadow");
    assert_eq!(b["channel"], "main");
    let msgs = b["messages"].as_array().unwrap();
    // Import v5 : 3 uniques, doublon et ligne invalide écartés, ordre chrono.
    assert_eq!(msgs.len(), 3, "{b}");
    assert_eq!(msgs[0]["author"], "mathieux");
    assert_eq!(msgs[0]["text"], "salut Eve");
    assert_eq!(msgs[0]["source"], "v5-import");
    assert_eq!(msgs[1]["author"], "eve");
    assert_eq!(b["counts"]["total"], 3);
    assert_eq!(b["counts"]["imported"], 3);
    // Pagination : limit + cursor.
    let (s, _, page) = http(
        &f,
        "GET",
        "/api/v1/chat/main/messages?limit=2",
        Some("tok-dash"),
        None,
    )
    .await;
    assert_eq!(s, 200, "{page}");
    assert_eq!(page["messages"].as_array().unwrap().len(), 2);
    let cursor = page["next_cursor"].as_str().unwrap().to_string();
    let (s, _, page2) = http(
        &f,
        "GET",
        &format!("/api/v1/chat/main/messages?limit=2&cursor={cursor}"),
        Some("tok-dash"),
        None,
    )
    .await;
    assert_eq!(s, 200, "{page2}");
    assert_eq!(page2["messages"].as_array().unwrap().len(), 1);

    // Écriture refusée : iPhone (kind lecture seule) et lecteur (scope absent).
    for tok in ["tok-lecteur", "tok-none"] {
        let (s, b) = cmd(
            &f,
            tok,
            "cmd-refus",
            "chat.post",
            json!({"channel": "main", "text": "interdit"}),
        )
        .await;
        assert_eq!(s, 403, "{tok} {b}");
        assert_eq!(b["code"], "forbidden_scope");
    }
    // Dashboard écrit en shadow ; auteur dérivé du kind, payload ignoré.
    let (s, b) = cmd(
        &f,
        "tok-dash",
        "cmd-1",
        "chat.post",
        json!({"channel": "main", "text": "message shadow dashboard",
               "id": "msg-client-1", "author": "eve"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["message"]["id"], "msg-client-1");
    assert_eq!(b["message"]["author"], "mathieux");
    assert_eq!(b["message"]["source"], "core-shadow");
    assert_eq!(b["shadow"], true);
    // Idempotence commande (reconnexion) : même id de commande rejoué.
    let (s, b2) = cmd(
        &f,
        "tok-dash",
        "cmd-1",
        "chat.post",
        json!({"channel": "main", "text": "message shadow dashboard",
               "id": "msg-client-1"}),
    )
    .await;
    assert_eq!(s, 200, "{b2}");
    assert_eq!(b2["replayed"], true);
    // Idempotence message : autre commande, même id client, aucun doublon.
    let (s, b3) = cmd(
        &f,
        "tok-dash",
        "cmd-2",
        "chat.post",
        json!({"channel": "main", "text": "message shadow dashboard",
               "id": "msg-client-1"}),
    )
    .await;
    assert_eq!(s, 200, "{b3}");
    assert_eq!(b3["duplicate"], true);
    assert_eq!(messages(&f, "tok-dash").await["counts"]["total"], 4);
    // Agent VM écrit comme Eve (pont messages Eve).
    let (s, b) = cmd(
        &f,
        "tok-vm",
        "cmd-3",
        "chat.post",
        json!({"channel": "main", "text": "réponse Eve shadow", "id": "msg-eve-1"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["message"]["author"], "eve");

    // Édition : auteur seul, edited_at posé ; autre auteur refusé.
    let (s, b) = cmd(
        &f,
        "tok-vm",
        "cmd-4",
        "chat.edit",
        json!({"message_id": "msg-client-1", "text": "piraté"}),
    )
    .await;
    assert_eq!(s, 403, "{b}");
    let (s, b) = cmd(
        &f,
        "tok-dash",
        "cmd-5",
        "chat.edit",
        json!({"message_id": "msg-client-1", "text": "message shadow corrigé"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["message"]["text"], "message shadow corrigé");
    assert!(b["message"]["edited_at"].is_string(), "{b}");
    // Suppression douce : tombstone, texte masqué, compteur conservé.
    let (s, b) = cmd(
        &f,
        "tok-dash",
        "cmd-6",
        "chat.delete",
        json!({"message_id": "msg-client-1"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["message"]["deleted"], true);
    assert_eq!(b["message"]["text"], "");
    assert!(b["message"]["deleted_at"].is_string());
    let (s, _) = cmd(
        &f,
        "tok-dash",
        "cmd-7",
        "chat.edit",
        json!({"message_id": "msg-client-1", "text": "zombie"}),
    )
    .await;
    assert_eq!(s, 409);
    let b = messages(&f, "tok-dash").await;
    assert_eq!(b["counts"]["total"], 5);
    assert_eq!(b["counts"]["deleted"], 1);

    // Pièce jointe API : upload base64, hash, limites type, download binaire.
    let (s, _, b) = http(
        &f,
        "POST",
        "/api/v1/chat/attachments",
        Some("tok-iphone"),
        Some(json!({"filename": "note.txt", "content_type": "text/plain",
                    "content_base64": "Ym9uam91cg=="})),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["attachment"]["uploaded_by"], "mathieux");
    let (s, _, b) = http(
        &f,
        "POST",
        "/api/v1/chat/attachments",
        Some("tok-dash"),
        Some(json!({"filename": "note.txt", "content_type": "text/plain",
                    "content_base64": "Ym9uam91cg=="})),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let file_id = b["attachment"]["file_id"].as_str().unwrap().to_string();
    assert_eq!(b["attachment"]["size"], 7);
    // sha256("bonjour") connu indépendamment.
    assert_eq!(
        b["attachment"]["sha256"],
        "2cb4b1431b84ec15d35ed83bb927e27e8967d75f4bcd9cc4b25c8d879ae23e18"
    );
    assert_eq!(b["attachment"]["sha256"].as_str().unwrap().len(), 64);
    let (s, _, b) = http(
        &f,
        "POST",
        "/api/v1/chat/attachments",
        Some("tok-dash"),
        Some(json!({"filename": "evil.exe",
                    "content_type": "application/x-msdownload",
                    "content_base64": "TVo="})),
    )
    .await;
    assert_eq!(s, 422, "{b}");
    let (s, raw, _) = http(
        &f,
        "GET",
        &format!("/api/v1/chat/attachments/{file_id}"),
        Some("tok-iphone"),
        None,
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(raw, "bonjour");
    assert_eq!(
        http(
            &f,
            "GET",
            &format!("/api/v1/chat/attachments/{file_id}"),
            Some("tok-none"),
            None
        )
        .await
        .0,
        403
    );
    // Message avec pièce jointe référencée ; id inconnu refusé.
    let (s, b) = cmd(
        &f,
        "tok-dash",
        "cmd-8",
        "chat.post",
        json!({"channel": "main", "text": "avec pièce", "id": "msg-att-1",
               "attachment_ids": [file_id]}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["message"]["attachments"][0]["filename"], "note.txt");
    let (s, _) = cmd(
        &f,
        "tok-dash",
        "cmd-9",
        "chat.post",
        json!({"channel": "main", "text": "pièce fantôme",
               "attachment_ids": ["inconnu"]}),
    )
    .await;
    assert_eq!(s, 422);
    // Propriete piece jointe : autre auteur (eve) refuse, meme auteur
    // autre appareil (iphone) accepte.
    let (s, _) = cmd(
        &f,
        "tok-vm",
        "cmd-10",
        "chat.post",
        json!({"channel": "main", "text": "piece volee", "id": "msg-vol-1",
               "attachment_ids": [file_id.clone()]}),
    )
    .await;
    assert_eq!(s, 422);
    let (s, b) = cmd(
        &f,
        "tok-iphone",
        "cmd-11",
        "chat.post",
        json!({"channel": "main", "text": "piece iphone", "id": "msg-iphone-att",
               "attachment_ids": [file_id]}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["message"]["author"], "mathieux");
    assert_eq!(b["message"]["author_client_id"], "iphone");
    // iPhone ne touche pas aux messages d'Eve, edite les siens.
    let (s, _) = cmd(
        &f,
        "tok-iphone",
        "cmd-12",
        "chat.edit",
        json!({"message_id": "msg-eve-1", "text": "pirate"}),
    )
    .await;
    assert_eq!(s, 403);
    let (s, _) = cmd(
        &f,
        "tok-iphone",
        "cmd-13",
        "chat.delete",
        json!({"message_id": "msg-eve-1"}),
    )
    .await;
    assert_eq!(s, 403);
    let (s, b) = cmd(
        &f,
        "tok-iphone",
        "cmd-14",
        "chat.edit",
        json!({"message_id": "msg-iphone-att", "text": "piece iphone corrigee"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    // Idempotence par client : l'id de commande dashboard cmd-1 rejoue
    // par iphone ne supprime pas son envoi (pas de replay croise).
    let (s, b) = cmd(
        &f,
        "tok-iphone",
        "cmd-1",
        "chat.post",
        json!({"channel": "main", "text": "commande iphone", "id": "msg-iphone-cmd"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_ne!(b["replayed"], true, "{b}");
    assert_eq!(b["message"]["id"], "msg-iphone-cmd");

    // Réconciliation double écriture : nouveau message v5 importé une fois,
    // divergence même id signalée sans écraser, re-refresh sans doublon.
    let chat_path = f.dir.join("chat.jsonl");
    let mut content = std::fs::read_to_string(&chat_path).unwrap();
    content.push_str("{\"id\":\"44444444-4444-4444-8444-444444444444\",\"from\":\"eve\",\"text\":\"nouveau v5\",\"ts\":\"2026-12-25T03:05:00.000+00:00\",\"type\":\"msg\"}\n");
    content.push_str("{\"id\":\"11111111-1111-4111-8111-111111111111\",\"from\":\"mathieux\",\"text\":\"TEXTE DIVERGENT\",\"ts\":\"2026-12-20T20:32:35.195+00:00\",\"type\":\"msg\"}\n");
    std::fs::write(&chat_path, content).unwrap();
    f.state.refresh_shadow(true).unwrap();
    let b = messages(&f, "tok-dash").await;
    assert_eq!(b["counts"]["total"], 9, "{b}");
    let texts: Vec<&str> = b["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["text"].as_str().unwrap())
        .collect();
    assert!(texts.contains(&"nouveau v5"));
    assert!(
        texts.contains(&"salut Eve"),
        "original jamais écrasé: {texts:?}"
    );
    assert!(!texts.contains(&"TEXTE DIVERGENT"));
    f.state.refresh_shadow(true).unwrap();
    assert_eq!(messages(&f, "tok-dash").await["counts"]["total"], 9);
    let (s, _, health) = http(&f, "GET", "/api/v1/health", Some("tok-dash"), None).await;
    assert_eq!(s, 200, "{health}");
    assert_eq!(health["chat"]["messages_total"], 9);
    assert!(
        health["chat"]["last_import"]["divergences"]
            .as_u64()
            .unwrap()
            >= 1
    );
    let _ = std::fs::remove_dir_all(&f.dir);
}

async fn ws_connect(
    f: &Fixture,
    client_id: &str,
    token: &str,
    last_seq: u64,
) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{}/ws", f.addr))
        .await
        .unwrap();
    let hello = Envelope::new(
        Kind::Control,
        "sys.hello",
        "sys",
        client_id,
        json!({"client_id": client_id, "token": token,
               "protocol_versions": [1], "channels": ["sys", "chat:main"],
               "last_seq": last_seq}),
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
    want: &str,
) -> Envelope {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            match ws.next().await {
                Some(Ok(Message::Text(t))) => {
                    let env: Envelope = serde_json::from_str(&t).unwrap();
                    if env.typ == want {
                        return env;
                    }
                }
                Some(Ok(Message::Ping(d))) => {
                    let _ = ws.send(Message::Pong(d)).await;
                }
                other => panic!("WS fermé en attendant {want}: {other:?}"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timeout en attendant {want}"))
}

#[tokio::test]
async fn chat_wss_snapshot_delta_typing_replay_sans_doublon() {
    let f = fixture().await;
    // Sans scope chat : erreur typée, aucun snapshot chat.
    let mut ws_none = ws_connect(&f, "sans-scope", "tok-none", 0).await;
    let err = next_env(&mut ws_none, "sys.error").await;
    assert_eq!(err.payload["code"], "forbidden_scope");
    drop(ws_none);

    let mut ws = ws_connect(&f, "dashboard-pc", "tok-dash", 0).await;
    let welcome = next_env(&mut ws, "sys.welcome").await;
    assert!(welcome.payload["channels"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c == "chat"));
    let snap = next_env(&mut ws, "chat.snapshot").await;
    assert_eq!(snap.channel, "chat");
    assert_eq!(snap.payload["messages"].as_array().unwrap().len(), 3);
    assert_eq!(snap.payload["shadow"], true);
    let mut last_seq = snap.seq.unwrap_or(0);

    // Delta live : post agent-vm reçu par dashboard avec seq monotone.
    let (s, _) = cmd(
        &f,
        "tok-vm",
        "ws-1",
        "chat.post",
        json!({"channel": "main", "text": "delta live", "id": "msg-live-1"}),
    )
    .await;
    assert_eq!(s, 200);
    let ev = next_env(&mut ws, "chat.message_posted").await;
    assert_eq!(ev.payload["message"]["id"], "msg-live-1");
    assert!(ev.seq.unwrap() > last_seq);
    last_seq = ev.seq.unwrap();

    // Typing éphémère : reçu, sans seq journalisé.
    let mut ws_vm = ws_connect(&f, "agent-vm", "tok-vm", 0).await;
    let _ = next_env(&mut ws_vm, "chat.snapshot").await;
    let typing = Envelope::new(
        Kind::Command,
        "chat.typing",
        "chat",
        "agent-vm",
        json!({"channel": "main", "typing": true}),
    );
    ws_vm
        .send(Message::Text(
            serde_json::to_string(&typing).unwrap().into(),
        ))
        .await
        .unwrap();
    let ev = next_env(&mut ws, "chat.typing_changed").await;
    assert_eq!(ev.payload["author"], "eve");
    assert_eq!(ev.payload["typing"], true);
    assert_eq!(ev.seq, None);
    drop(ws_vm);
    drop(ws);

    // Reconnexion : 2 messages pendant l'absence, replay exact, zéro doublon.
    for (i, id) in ["msg-away-1", "msg-away-2"].iter().enumerate() {
        let (s, _) = cmd(
            &f,
            "tok-vm",
            &format!("ws-away-{i}"),
            "chat.post",
            json!({"channel": "main", "text": format!("absent {i}"), "id": id}),
        )
        .await;
        assert_eq!(s, 200);
    }
    let mut ws2 = ws_connect(&f, "dashboard-pc", "tok-dash", last_seq).await;
    let mut replayed_ids = Vec::new();
    for _ in 0..2 {
        let ev = next_env(&mut ws2, "chat.message_posted").await;
        assert!(ev.seq.unwrap() > last_seq);
        replayed_ids.push(ev.payload["message"]["id"].as_str().unwrap().to_string());
    }
    assert_eq!(replayed_ids, vec!["msg-away-1", "msg-away-2"]);
    // Aucun troisième doublon dans la fenêtre courte.
    let extra = tokio::time::timeout(Duration::from_millis(600), async {
        loop {
            match ws2.next().await {
                Some(Ok(Message::Text(t))) => {
                    let env: Envelope = serde_json::from_str(&t).unwrap();
                    if env.typ == "chat.message_posted" {
                        return Some(env);
                    }
                }
                Some(Ok(Message::Ping(d))) => {
                    let _ = ws2.send(Message::Pong(d)).await;
                }
                _ => return None,
            }
        }
    })
    .await;
    assert!(extra.is_err(), "doublon replay inattendu: {extra:?}");
    let _ = std::fs::remove_dir_all(&f.dir);
}
