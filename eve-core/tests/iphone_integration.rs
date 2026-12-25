//! Integration page iPhone (point 5.3, ticket/iphone-appairage) :
//! GET /iphone vrai Eve Dashboard embarque servi avant auth (aucun secret),
//! token colle ou fragment QR `#...` jamais envoye au serveur ni
//! journalise (localStorage navigateur), WSS meme origine lecture
//! seule sections completes, origine meme-site autorisee
//! (page servie par Core), origine etrangere refusee.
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

struct Fixture {
    addr: std::net::SocketAddr,
    dir: std::path::PathBuf,
}

fn fixture_dir() -> std::path::PathBuf {
    static FIXTURE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "eve-core-iphone-{}-{}-{}",
        std::process::id(),
        FIXTURE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

async fn fixture() -> Fixture {
    let dir = fixture_dir();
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
    let rec = |id: &str, kind: &str, tok: &str, scopes: &[&str]| ClientRecord {
        client_id: id.into(),
        kind: kind.into(),
        token_sha256: hash_token(tok),
        scopes: scopes.iter().map(|s| s.to_string()).collect(),
        revoked: false,
    };
    // Scopes iphone existants (README) : lecture seule, chat:read inclus.
    let auth = AuthStore::from_records(vec![rec(
        "iphone",
        "iphone",
        "tok-iphone-test",
        &["agents:read", "plans:read", "monitor:read", "chat:read"],
    )]);
    let state = AppState::new(cfg, auth, Hub::new(Arc::new(MemoryStore::default())));
    state.refresh_shadow(false).unwrap();
    let addrs = start(state).await.unwrap();
    Fixture {
        addr: addrs[0],
        dir,
    }
}

async fn http_raw(f: &Fixture, request: &str) -> String {
    let mut stream = tokio::net::TcpStream::connect(f.addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut buf = String::new();
    // 30 s et non 5 s : budget d attente sous charge PC parallele,
    // pas une assertion de latence (flaky audit Should 3, suite
    // iphone_scopes mesuree a 37 s sous charge, Elapsed a 5 s).
    tokio::time::timeout(Duration::from_secs(30), stream.read_to_string(&mut buf))
        .await
        .unwrap()
        .unwrap();
    buf
}

#[tokio::test]
async fn dashboard_iphone_vrai_dashboard_ou_503_honnete() {
    let f = fixture().await;
    let resp = http_raw(
        &f,
        &format!(
            "GET /iphone HTTP/1.1\r\nhost: {}\r\nconnection: close\r\n\r\n",
            f.addr
        ),
    )
    .await;
    let lower = resp.to_lowercase();
    // Jamais ancienne page chat lecture seule refusee par Mathieux.
    assert!(
        !resp.contains("chat (lecture seule)"),
        "ancienne page chat servie"
    );
    assert!(!resp.contains("tok-iphone-test"), "token dans la page");
    assert!(!resp.contains("?token"), "token en query");
    assert!(lower.contains("cache-control: no-store"), "{resp:.300}");
    assert!(
        lower.contains("referrer-policy: no-referrer"),
        "{resp:.300}"
    );
    assert!(
        lower.contains("x-content-type-options: nosniff"),
        "{resp:.300}"
    );
    if resp.starts_with("HTTP/1.1 200") {
        // Build dashboard embarque : vrai Eve Dashboard, assets meme origine.
        assert!(lower.contains("content-type: text/html"), "{resp:.300}");
        assert!(resp.contains("id=\"root\""), "root React absent");
        assert!(resp.contains("/assets/"), "assets dashboard absents");
        assert!(resp.contains("Eve Dashboard"), "titre dashboard absent");
        assert!(
            lower.contains("script-src 'self'"),
            "CSP script self absente: {resp:.400}"
        );
        assert!(
            !lower.contains("script-src 'unsafe-inline'"),
            "CSP inline script"
        );
    } else {
        // Core compile avant le build dashboard : 503 honnete, ordre de build dit.
        assert!(resp.starts_with("HTTP/1.1 503"), "{resp:.200}");
        assert!(
            resp.contains("npm run build"),
            "ordre de build absent: {resp:.300}"
        );
    }
    let _ = std::fs::remove_dir_all(&f.dir);
}

#[tokio::test]
async fn assets_dashboard_exact_match_aucune_traversee() {
    let f = fixture().await;
    for path in [
        "/assets/inexistant.js",
        "/assets/../clients.json",
        "/../clients.json",
        "/theme-init.js/..",
    ] {
        let resp = http_raw(
            &f,
            &format!(
                "GET {path} HTTP/1.1\r\nhost: {}\r\nconnection: close\r\n\r\n",
                f.addr
            ),
        )
        .await;
        assert!(
            resp.starts_with("HTTP/1.1 404")
                || resp.starts_with("HTTP/1.1 503")
                || resp.starts_with("HTTP/1.1 401"),
            "{path}: {resp:.200}"
        );
        assert!(!resp.contains("tok-iphone-test"), "{path} fuite token");
    }
    let _ = std::fs::remove_dir_all(&f.dir);
}
#[tokio::test]
async fn page_iphone_origine_etrangere_refusee() {
    let f = fixture().await;
    let resp = http_raw(
        &f,
        &format!(
            "GET /iphone HTTP/1.1\r\nhost: {}\r\norigin: https://evil.example\r\nconnection: close\r\n\r\n",
            f.addr
        ),
    )
    .await;
    assert!(resp.starts_with("HTTP/1.1 403"), "{resp:.200}");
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
async fn ws_iphone_meme_origine_snapshot_chat_ecriture_refusee() {
    let f = fixture().await;
    // Origine meme-site (page servie par Core) : upgrade accepte malgre
    // l'absence de cette origine dans EVE_CORE_ORIGINS.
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
        json!({"client_id": "iphone", "token": "tok-iphone-test",
               "protocol_versions": [1], "client_kind": "iphone", "channels": ["sys", "agents", "monitor", "plans", "chat", "panel", "run"]}),
    );
    ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
        .await
        .unwrap();
    let welcome = next_env(&mut ws, "sys.welcome").await;
    assert!(welcome.payload["channels"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c == "chat"));
    let granted: Vec<&str> = welcome.payload["channels"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c.as_str())
        .collect();
    for want in ["agents", "monitor", "plans", "chat"] {
        assert!(granted.contains(&want), "canal {want} absent: {granted:?}");
    }
    // Scopes fixture sans run:read/panel:read : Core refuse, frontend affiche etat honnete.
    for denied in ["pty", "run", "panel"] {
        assert!(
            !granted.contains(&denied),
            "canal {denied} accorde a tort: {granted:?}"
        );
    }
    let snap = next_env(&mut ws, "chat.snapshot").await;
    assert_eq!(snap.payload["messages"].as_array().unwrap().len(), 1);
    assert_eq!(snap.payload["messages"][0]["text"], "salut Mathieux");
    // Lecture seule : une commande d'ecriture reste refusee cote serveur.
    let post = Envelope::new(
        Kind::Command,
        "chat.post",
        "chat",
        "iphone",
        json!({"channel": "main", "text": "interdit"}),
    );
    ws.send(Message::Text(serde_json::to_string(&post).unwrap().into()))
        .await
        .unwrap();
    let err = next_env(&mut ws, "sys.error").await;
    assert_eq!(err.payload["code"], "forbidden_scope", "{}", err.payload);
    let _ = std::fs::remove_dir_all(&f.dir);
}

#[tokio::test]
async fn ws_origine_etrangere_refusee_avant_upgrade() {
    let f = fixture().await;
    let req = tokio_tungstenite::tungstenite::http::Request::builder()
        .uri(format!("ws://{}/ws", f.addr))
        .header("origin", "https://evil.example")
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
    assert!(
        tokio_tungstenite::connect_async(req).await.is_err(),
        "upgrade origine etrangere accepte !"
    );
    let _ = std::fs::remove_dir_all(&f.dir);
}

#[test]
fn fixture_dirs_uniques_en_parallele() {
    // Regression flaky audit Should 3 : pid + SystemTime nanos ne suffit
    // pas, la resolution horloge Windows fait collisionner des fixtures
    // demarrees en parallele (meme dossier partage, le remove_dir_all
    // d un test supprime les fichiers de l autre, ex. status.json).
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(65));
    let mut handles = Vec::new();
    for _ in 0..64 {
        let b = barrier.clone();
        handles.push(std::thread::spawn(move || {
            b.wait();
            fixture_dir()
        }));
    }
    barrier.wait();
    let dirs: std::collections::HashSet<_> =
        handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(dirs.len(), 64, "collisions fixture_dir: {dirs:?}");
}
