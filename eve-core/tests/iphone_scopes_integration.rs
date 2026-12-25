//! Integration scopes iPhone Dashboard mobile (Sara ID33) :
//! lecture agents/plans/monitor/chat/run (vues redigees) + chat:write
//! seule ecriture autorisee (envoi/edition/suppression douce/pieces
//! jointes, auteur mathieux derive du kind), refus fail-closed de toute
//! autre ecriture et du panneau/PTY meme si des scopes d'ecriture, panel,
//! pty ou admin ont fuite dans la config du client iphone. Le panneau est
//! refuse en totalite (contenu config personnel/infra, liste agent =
//! size+sha256 oracle, evenements panel = sha256) : aucun acces iPhone.
use eve_core::auth::{hash_token, AuthStore, ClientRecord};
use eve_core::config::Config;
use eve_core::hub::Hub;
use eve_core::protocol::{Envelope, Kind};
use eve_core::store::MemoryStore;
use eve_core::transport::{start, AppState};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::Message;

const TOKEN: &str = "tok-iphone-scopes-test";

struct Fixture {
    addr: std::net::SocketAddr,
    dir: std::path::PathBuf,
}

async fn fixture() -> Fixture {
    static FIXTURE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "eve-core-iphone-scopes-{}-{}-{}",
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
    std::fs::write(
        dir.join("chat.jsonl"),
        "{\"id\":\"11111111-1111-4111-8111-111111111111\",\"from\":\"eve\",\"text\":\"salut Mathieux\",\"ts\":\"2026-12-20T20:33:00.000+00:00\",\"type\":\"msg\"}\n",
    )
    .unwrap();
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
    // Pire cas : tous les scopes sensibles ont fuite dans la config iphone.
    // Seuls les 5 lectures + chat:write doivent etre effectifs.
    let leaked = [
        "agents:read",
        "plans:read",
        "monitor:read",
        "chat:read",
        "run:read",
        "admin",
        "agents:write",
        "plans:write",
        "monitor:write",
        "chat:write",
        "run:write",
        "panel:read",
        "panel:write",
        "panel:execute",
        "pty:read",
        "pty:write",
        "pty:execute",
    ];
    let auth = AuthStore::from_records(vec![ClientRecord {
        client_id: "iphone".into(),
        kind: "iphone".into(),
        token_sha256: hash_token(TOKEN),
        scopes: leaked.iter().map(|s| s.to_string()).collect(),
        revoked: false,
    }]);
    let state = AppState::new(cfg, auth, Hub::new(Arc::new(MemoryStore::default())));
    state.refresh_shadow(false).unwrap();
    let addrs = start(state).await.unwrap();
    Fixture {
        addr: addrs[0],
        dir,
    }
}

async fn http(f: &Fixture, method: &str, path: &str, body: Option<&str>) -> String {
    let body = body.unwrap_or("");
    let req = format!(
        "{method} {path} HTTP/1.1\r\nhost: {}\r\nauthorization: Bearer {TOKEN}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        f.addr,
        body.len()
    );
    let mut stream = tokio::net::TcpStream::connect(f.addr).await.unwrap();
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut buf = String::new();
    tokio::time::timeout(Duration::from_secs(30), stream.read_to_string(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert!(
        buf.to_lowercase().contains("cache-control: no-store"),
        "no-store absent {method} {path}: {:.300}",
        buf
    );
    assert!(!buf.contains(TOKEN), "token reflete {method} {path}");
    buf
}

fn assert_status(resp: &str, status: u16, what: &str) {
    assert!(
        resp.starts_with(&format!("HTTP/1.1 {status}")),
        "{what}: attendu {status}, recu {:.300}",
        resp
    );
}

#[tokio::test]
async fn http_iphone_lecture_dashboard_complete() {
    let f = fixture().await;
    for path in [
        "/api/v1/agents",
        "/api/v1/plans",
        "/api/v1/monitor/vm",
        "/api/v1/chat/channels",
        "/api/v1/run",
    ] {
        let resp = http(&f, "GET", path, None).await;
        assert_status(&resp, 200, path);
    }
    // Commande lecture run via API commandes.
    let resp = http(
        &f,
        "POST",
        "/api/v1/run/commands",
        Some(r#"{"id":"r1","type":"run.list","payload":{}}"#),
    )
    .await;
    assert_status(&resp, 200, "run.list");
    let _ = std::fs::remove_dir_all(&f.dir);
}

#[tokio::test]
async fn http_iphone_refus_ecritures_panel_pty_admin() {
    let f = fixture().await;
    // Panneau : refus total, liste comprise (decision fail-closed).
    for path in [
        "/api/v1/panel/files",
        "/api/v1/panel/files/agents",
        "/api/v1/files?path=agents",
        "/api/v1/plans/source-files",
        "/api/v1/pty",
    ] {
        let resp = http(&f, "GET", path, None).await;
        assert_status(&resp, 403, path);
        assert!(resp.contains("forbidden_scope"), "{path}: {resp:.300}");
    }
    let posts: [(&str, &str); 9] = [
        (
            "/api/v1/run/commands",
            r#"{"id":"x1","type":"run.submit","payload":{"cmd":"Write-Output interdit"}}"#,
        ),
        (
            "/api/v1/run/commands",
            r#"{"id":"x2","type":"run.cancel","payload":{"id":"run-1"}}"#,
        ),
        (
            "/api/v1/panel/commands",
            r#"{"id":"x3","type":"panel.list","payload":{}}"#,
        ),
        (
            "/api/v1/panel/commands",
            r#"{"id":"x4","type":"panel.read","payload":{"path_key":"agents"}}"#,
        ),
        (
            "/api/v1/panel/commands",
            r#"{"id":"x5","type":"panel.write","payload":{"path_key":"agents","content":"x","base_sha256":"0000000000000000000000000000000000000000000000000000000000000000"}}"#,
        ),
        (
            "/api/v1/pty/commands",
            r#"{"id":"x6","type":"pty.list","payload":{}}"#,
        ),
        (
            "/api/v1/agents/commands",
            r#"{"id":"x7","type":"agents.create","payload":{"agent_id":99,"name":"X","role":"worker"}}"#,
        ),
        (
            "/api/v1/agents/commands",
            r#"{"id":"x8","type":"monitor.vm_publish","payload":{}}"#,
        ),
        (
            "/api/v1/plans/commands",
            r#"{"id":"x9","type":"plans.node_upsert","payload":{}}"#,
        ),
    ];
    for (path, body) in posts {
        let resp = http(&f, "POST", path, Some(body)).await;
        assert_status(&resp, 403, body);
        assert!(resp.contains("forbidden_scope"), "{body}: {resp:.300}");
    }
    let resp = http(
        &f,
        "PUT",
        "/api/v1/panel/files/agents",
        Some(r#"{"id":"x11","content":"x","base_sha256":"0000000000000000000000000000000000000000000000000000000000000000"}"#),
    )
    .await;
    assert_status(&resp, 403, "PUT panel");
    let _ = std::fs::remove_dir_all(&f.dir);
}

#[tokio::test]
async fn dashboard_iphone_no_store_sans_token_fragment_bundle() {
    let f = fixture().await;
    let req = format!(
        "GET /iphone HTTP/1.1\r\nhost: {}\r\nconnection: close\r\n\r\n",
        f.addr
    );
    let mut stream = tokio::net::TcpStream::connect(f.addr).await.unwrap();
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut buf = String::new();
    tokio::time::timeout(Duration::from_secs(30), stream.read_to_string(&mut buf))
        .await
        .unwrap()
        .unwrap();
    // Integration Jade : GET /iphone sert le vrai Dashboard embarque
    // (shell index.html) ou un 503 honnete si Core compile avant le
    // build dashboard. Jamais l'ancienne page chat lecture seule.
    assert!(buf.to_lowercase().contains("cache-control: no-store"));
    assert!(!buf.contains(TOKEN), "token dans la page");
    assert!(!buf.contains("chat (lecture seule)"), "ancienne page chat");
    if buf.starts_with("HTTP/1.1 200") {
        assert!(buf.contains("id=\"root\""), "root Dashboard absent");
        assert!(buf.contains("Eve Dashboard"), "titre Dashboard absent");
        // Asset JS principal : capture fragment QR (replaceState +
        // cle localStorage iPhone), aucun token embarque. L'ordre
        // effacement avant stockage est prouve par le test frontend
        // eve-iphone-mode sur la source iphone-mode.ts.
        let start = buf.find("/assets/").expect("asset dashboard absent");
        let end = buf[start..].find(".js").expect("asset js absent") + start + 3;
        let asset = &buf[start..end];
        let req = format!(
            "GET {asset} HTTP/1.1\r\nhost: {}\r\nconnection: close\r\n\r\n",
            f.addr
        );
        let mut stream = tokio::net::TcpStream::connect(f.addr).await.unwrap();
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut js = String::new();
        tokio::time::timeout(Duration::from_secs(30), stream.read_to_string(&mut js))
            .await
            .unwrap()
            .unwrap();
        assert_status(&js, 200, "GET asset dashboard");
        assert!(js.contains("replaceState"), "replaceState absent du bundle");
        assert!(js.contains("eve-iphone-token"), "cle token iPhone absente");
        assert!(!js.contains(TOKEN), "token dans le bundle");
    } else {
        assert_status(&buf, 503, "GET /iphone sans dist");
        assert!(buf.contains("npm run build"), "ordre de build absent");
    }
    let _ = std::fs::remove_dir_all(&f.dir);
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
                other => panic!("WS ferme en attendant {want}: {other:?}"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timeout en attendant {want}"))
}

#[tokio::test]
async fn ws_iphone_canaux_lecture_refus_panel_pty_ecritures() {
    let f = fixture().await;
    let req = tokio_tungstenite::tungstenite::http::Request::builder()
        .uri(format!("ws://{}/ws", f.addr))
        .header("origin", format!("http://{}", f.addr))
        .header("host", f.addr.to_string())
        .header("connection", "Upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header(
            "sec-websocket-key",
            tokio_tungstenite::tungstenite::handshake::client::generate_key(),
        )
        .body(())
        .unwrap();
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    let hello = Envelope::new(
        Kind::Control,
        "sys.hello",
        "sys",
        "iphone",
        json!({"client_id": "iphone", "token": TOKEN,
               "protocol_versions": [1],
               "channels": ["sys", "agents", "plans", "monitor", "chat", "run", "panel", "pty"]}),
    );
    ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
        .await
        .unwrap();
    let welcome = next_env(&mut ws, "sys.welcome").await;
    let channels: Vec<&str> = welcome.payload["channels"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c.as_str())
        .collect();
    for want in ["sys", "agents", "plans", "monitor", "chat", "run"] {
        assert!(
            channels.contains(&want),
            "canal {want} absent: {channels:?}"
        );
    }
    for denied in ["panel", "pty"] {
        assert!(
            !channels.contains(&denied),
            "canal {denied} accorde a iphone: {channels:?}"
        );
    }
    // Scopes effectifs exposes au client : 5 lectures + chat:write.
    let scopes: Vec<&str> = welcome.payload["scopes"]
        .as_array()
        .expect("scopes absents du welcome")
        .iter()
        .filter_map(|s| s.as_str())
        .collect();
    assert_eq!(
        scopes,
        vec![
            "agents:read",
            "plans:read",
            "monitor:read",
            "chat:read",
            "chat:write",
            "run:read"
        ]
    );
    assert_eq!(welcome.payload["client_kind"], "iphone");
    // Refus panel + pty signales, snapshots lecture recus.
    let mut reasons = Vec::new();
    for _ in 0..2 {
        let err = next_env(&mut ws, "sys.error").await;
        assert_eq!(err.payload["code"], "forbidden_scope");
        reasons.push(
            err.payload["details"]["reason"]
                .as_str()
                .unwrap_or("")
                .to_string(),
        );
    }
    assert!(
        reasons.iter().any(|r| r == "iphone_aucun_acces_panel"),
        "{reasons:?}"
    );
    assert!(
        reasons.iter().any(|r| r == "iphone_aucun_acces_pty"),
        "{reasons:?}"
    );
    let _ = next_env(&mut ws, "agents.snapshot").await;
    let _ = next_env(&mut ws, "plans.snapshot").await;
    let _ = next_env(&mut ws, "chat.snapshot").await;
    let _ = next_env(&mut ws, "run.snapshot").await;
    let _ = next_env(&mut ws, "monitor.pc_snapshot").await;
    let _ = next_env(&mut ws, "monitor.vm_snapshot").await;

    // Lecture run par commande.
    for (typ, channel, want) in [("run.list", "run", "run.command_result")] {
        let cmd = Envelope::new(Kind::Command, typ, channel, "iphone", json!({}));
        ws.send(Message::Text(serde_json::to_string(&cmd).unwrap().into()))
            .await
            .unwrap();
        let _ = next_env(&mut ws, want).await;
    }
    // Ecritures / panel / pty / admin : 403 forbidden_scope systematique.
    for (typ, channel, payload) in [
        ("run.submit", "run", json!({"cmd": "Write-Output interdit"})),
        ("run.cancel", "run", json!({"id": "run-1"})),
        ("panel.list", "panel", json!({})),
        ("panel.read", "panel", json!({"path_key": "agents"})),
        ("pty.list", "pty", json!({})),
        ("pty.open", "pty", json!({"target": "vm"})),
        (
            "agents.create",
            "agents",
            json!({"agent_id": 99, "name": "X", "role": "worker"}),
        ),
        ("monitor.vm_publish", "monitor", json!({})),
        // Commandes monitor refusees a iphone meme en lecture : la lecture
        // monitor passe par le canal (push) et GET /api/v1/monitor/*.
        ("monitor.pc_snapshot", "monitor", json!({})),
        ("monitor.vm_snapshot", "monitor", json!({})),
    ] {
        let cmd = Envelope::new(Kind::Command, typ, channel, "iphone", payload);
        ws.send(Message::Text(serde_json::to_string(&cmd).unwrap().into()))
            .await
            .unwrap();
        let err = next_env(&mut ws, "sys.error").await;
        assert_eq!(
            err.payload["code"], "forbidden_scope",
            "{typ}: {}",
            err.payload
        );
    }
    // Ecriture chat WS autorisee : typing + post, auteur mathieux.
    for (typ, payload) in [
        ("chat.typing", json!({"channel": "main", "typing": true})),
        (
            "chat.post",
            json!({"channel": "main", "text": "depuis iphone ws", "id": "msg-iphone-ws"}),
        ),
    ] {
        let cmd = Envelope::new(Kind::Command, typ, "chat", "iphone", payload);
        ws.send(Message::Text(serde_json::to_string(&cmd).unwrap().into()))
            .await
            .unwrap();
        let res = next_env(&mut ws, "chat.command_result").await;
        assert_eq!(res.payload["ok"], true, "{typ}: {}", res.payload);
        if typ == "chat.post" {
            assert_eq!(res.payload["message"]["author"], "mathieux");
            assert_eq!(res.payload["message"]["author_client_id"], "iphone");
        }
    }
    let _ = std::fs::remove_dir_all(&f.dir);
}

fn json_body(resp: &str) -> serde_json::Value {
    let body = resp.split("\r\n\r\n").nth(1).unwrap_or("{}");
    serde_json::from_str(body).unwrap_or(serde_json::Value::Null)
}

async fn chat_cmd(
    f: &Fixture,
    id: &str,
    typ: &str,
    payload: serde_json::Value,
) -> (u16, serde_json::Value) {
    let body = json!({"id": id, "type": typ, "payload": payload}).to_string();
    let resp = http(f, "POST", "/api/v1/chat/commands", Some(&body)).await;
    let status: u16 = resp.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, json_body(&resp))
}

#[tokio::test]
async fn http_iphone_chat_ecriture_propriete_pieces_jointes() {
    let f = fixture().await;
    // Envoi : auteur derive du kind (payload author ignore), provenance client.
    let (s, b) = chat_cmd(
        &f,
        "ic-1",
        "chat.post",
        json!({"channel": "main", "text": "depuis iphone", "id": "msg-iphone-1", "author": "eve"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["message"]["author"], "mathieux");
    assert_eq!(b["message"]["author_client_id"], "iphone");
    // Rejeu meme id de commande : idempotent, aucun doublon.
    let (s, b) = chat_cmd(
        &f,
        "ic-1",
        "chat.post",
        json!({"channel": "main", "text": "depuis iphone", "id": "msg-iphone-1"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["replayed"], true);
    // Edition de son message.
    let (s, b) = chat_cmd(
        &f,
        "ic-2",
        "chat.edit",
        json!({"message_id": "msg-iphone-1", "text": "depuis iphone corrige"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["message"]["text"], "depuis iphone corrige");
    assert!(b["message"]["edited_at"].is_string(), "{b}");
    // Propriete : le message importe d'Eve (fixture) est intouchable.
    for (id, typ, payload) in [
        (
            "ic-3",
            "chat.edit",
            json!({"message_id": "11111111-1111-4111-8111-111111111111", "text": "pirate"}),
        ),
        (
            "ic-4",
            "chat.delete",
            json!({"message_id": "11111111-1111-4111-8111-111111111111"}),
        ),
    ] {
        let (s, b) = chat_cmd(&f, id, typ, payload).await;
        assert_eq!(s, 403, "{typ} {b}");
        assert_eq!(b["code"], "forbidden_scope");
        assert_eq!(b["details"]["reason"], "not_author");
    }
    // Suppression douce de son message : tombstone, texte masque.
    let (s, _) = chat_cmd(
        &f,
        "ic-5",
        "chat.post",
        json!({"channel": "main", "text": "a supprimer", "id": "msg-iphone-2"}),
    )
    .await;
    assert_eq!(s, 200);
    let (s, b) = chat_cmd(
        &f,
        "ic-6",
        "chat.delete",
        json!({"message_id": "msg-iphone-2"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["message"]["deleted"], true);
    assert_eq!(b["message"]["text"], "");
    assert!(b["message"]["deleted_at"].is_string(), "{b}");
    // Typing + accuse de lecture.
    let (s, _) = chat_cmd(
        &f,
        "ic-7",
        "chat.typing",
        json!({"channel": "main", "typing": true}),
    )
    .await;
    assert_eq!(s, 200);
    let (s, _) = chat_cmd(
        &f,
        "ic-8",
        "chat.read",
        json!({"channel": "main", "up_to_message_id": "msg-iphone-1"}),
    )
    .await;
    assert_eq!(s, 200);
    // Piece jointe deja supportee : upload borne + reference dans un post.
    let resp = http(
        &f,
        "POST",
        "/api/v1/chat/attachments",
        Some(r#"{"filename":"note.txt","content_type":"text/plain","content_base64":"Ym9uam91cg=="}"#),
    )
    .await;
    assert_status(&resp, 200, "upload piece jointe iphone");
    let up = json_body(&resp);
    assert_eq!(up["attachment"]["uploaded_by"], "mathieux");
    let file_id = up["attachment"]["file_id"].as_str().unwrap().to_string();
    let (s, b) = chat_cmd(
        &f,
        "ic-9",
        "chat.post",
        json!({"channel": "main", "text": "avec piece", "id": "msg-iphone-3", "attachment_ids": [file_id]}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["message"]["attachments"][0]["filename"], "note.txt");
    // Type refuse et piece inconnue : 422, aucun elargissement.
    let resp = http(
        &f,
        "POST",
        "/api/v1/chat/attachments",
        Some(r#"{"filename":"evil.exe","content_type":"application/x-msdownload","content_base64":"TVo="}"#),
    )
    .await;
    assert_status(&resp, 422, "upload type refuse iphone");
    let (s, _) = chat_cmd(
        &f,
        "ic-10",
        "chat.post",
        json!({"channel": "main", "text": "piece fantome", "attachment_ids": ["inconnu"]}),
    )
    .await;
    assert_eq!(s, 422);
    let _ = std::fs::remove_dir_all(&f.dir);
}
