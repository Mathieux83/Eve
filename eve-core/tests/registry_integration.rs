//! Intégration étape 2 : registre seedé, affectations, progression, push WS,
//! refus auth/scope/écriture tailnet simulée par peer non-loopback (write_gate),
//! resync snapshot, export v5 shadow, idempotence.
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

async fn fixture() -> Fixture {
    static FIXTURE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "eve-core-reg-{}-{}-{}",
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
        r#"{"generated_at":"2026-12-24T22:00:00+01:00","agents":[]}"#,
    )
    .unwrap();
    std::fs::write(dir.join("chat.jsonl"), "").unwrap();
    std::fs::write(dir.join("commands.jsonl"), "").unwrap();
    // Seed 61 identités généré comme le registre VM (plages D5).
    let mut identities = vec![
        json!({"id":0,"name":"Eve","role":"coordinatrice générale","category":"direction","directory":"direction/id-000-eve"}),
        json!({"id":1,"name":"Bob","role":"coordinateur","category":"coordinateurs","directory":"coordinateurs/id-001-bob"}),
    ];
    for id in 2..=5 {
        identities.push(json!({"id":id,"name":format!("Coord{id}"),"role":"coordinateur","category":"coordinateurs","directory":format!("coordinateurs/id-{id:03}")}));
    }
    for id in 6..=15 {
        identities.push(json!({"id":id,"name":format!("Sup{id}"),"role":"superviseur","category":"superviseurs","directory":format!("superviseurs/id-{id:03}")}));
    }
    for id in 16..=40 {
        let name = if id == 28 {
            "Théo".to_string()
        } else {
            format!("Worker{id}")
        };
        identities.push(json!({"id":id,"name":name,"role":"worker","family":"workers","subcategory":"backend/jobs-integrations","specialty":"jobs et intégrations","tags":["jobs"],"path":format!("workers/backend/jobs-integrations/id-{id:03}"),"skills":{"model_invoked":["mp-tdd"],"manual_named":[],"user_invoked_on_mathieux_demand":[]}}));
    }
    for id in 41..=50 {
        identities.push(json!({"id":id,"name":format!("Reviewer{id}"),"role":"reviewer","family":"reviewers","subcategory":"standards","specialty":"revue standards","tags":["revue"],"path":format!("reviewers/standards/id-{id:03}"),"skills":{"model_invoked":["mp-code-review"]}}));
    }
    for id in 51..=60 {
        let role = if id % 2 == 1 { "testeur" } else { "testeuse" };
        identities.push(json!({"id":id,"name":format!("Testeur{id}"),"role":role,"family":"testeurs","subcategory":"fonctionnel-regression","specialty":"tests fonctionnels et régression","tags":["régression"],"path":format!("testeurs/fonctionnel-regression/id-{id:03}"),"skills":{"model_invoked":["mp-tdd"],"manual_named":["security-audit"],"user_invoked_on_mathieux_demand":[]}}));
    }
    std::fs::write(
        dir.join("seed.json"),
        json!({"identities": identities}).to_string(),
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
        heartbeat_ms: 5_000, // client de test muet : deadline serveur 11 s, pas de course
        v5_status: Some(dir.join("status.json")),
        v5_chat: Some(dir.join("chat.jsonl")),
        v5_commands: Some(dir.join("commands.jsonl")),
        poll_ms: 100,
        registry_seed: Some(dir.join("seed.json")),
        v5_export_shadow: dir.join("status-source.core-shadow.json"),
        plans_snapshot: None,
        plans_files: vec![],
    };
    let auth = AuthStore::from_records(vec![
        ClientRecord {
            client_id: "agent-vm".into(),
            kind: "agent-vm".into(),
            token_sha256: hash_token("tok-write"),
            scopes: vec!["agents:read".into(), "agents:write".into()],
            revoked: false,
        },
        ClientRecord {
            client_id: "dashboard-pc".into(),
            kind: "dashboard-pc".into(),
            token_sha256: hash_token("tok-read"),
            scopes: vec!["agents:read".into()],
            revoked: false,
        },
        ClientRecord {
            client_id: "iphone".into(),
            kind: "iphone".into(),
            token_sha256: hash_token("tok-iphone"),
            scopes: vec!["agents:read".into(), "agents:write".into()],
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

async fn http(
    f: &Fixture,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (u16, Value) {
    let mut stream = tokio::net::TcpStream::connect(f.addr).await.unwrap();
    let payload = body.map(|b| b.to_string()).unwrap_or_default();
    let mut req = format!("{method} {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\ncontent-type: application/json\r\ncontent-length: {}\r\n", payload.len());
    if let Some(t) = token {
        req += &format!("authorization: Bearer {t}\r\n");
    }
    req += &format!("\r\n{payload}");
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut resp = String::new();
    stream.read_to_string(&mut resp).await.unwrap();
    let status: u16 = resp.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = resp.split("\r\n\r\n").nth(1).unwrap_or("{}");
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}
async fn cmd(f: &Fixture, token: &str, typ: &str, payload: Value) -> (u16, Value) {
    http(
        f,
        "POST",
        "/api/v1/agents/commands",
        Some(token),
        Some(json!({
            "type": typ, "id": eve_core::protocol::new_ulid(), "payload": payload
        })),
    )
    .await
}

#[tokio::test]
async fn registre_61_affectations_progression_refus_export() {
    let f = fixture().await;
    // Import 61 (51 historiques + 10 testeurs/testeuses).
    let (s, b) = http(&f, "GET", "/api/v1/health", Some("tok-read"), None).await;
    assert_eq!(s, 200);
    assert_eq!(b["registry"]["identities_total"], 61);
    assert!(b["registry"]["divergences"].as_array().unwrap().is_empty());
    assert_eq!(b["write_policy"], "loopback_only_tls_pending");
    let (s, b) = http(&f, "GET", "/api/v1/agents", Some("tok-read"), None).await;
    assert_eq!(s, 200);
    assert_eq!(b["agents"].as_array().unwrap().len(), 61);
    // Carte 61 : famille/sous-catégorie/spécialité/tags/skills exposés.
    let (_, b) = http(&f, "GET", "/api/v1/agents/51", Some("tok-read"), None).await;
    assert_eq!(b["role"], "testeur");
    assert_eq!(b["family"], "testeurs");
    assert_eq!(b["subcategory"], "fonctionnel-regression");
    assert_eq!(b["tags"], json!(["régression"]));
    assert_eq!(b["skills"]["manual_named"], json!(["security-audit"]));
    let (_, b) = http(&f, "GET", "/api/v1/agents/52", Some("tok-read"), None).await;
    assert_eq!(b["role"], "testeuse");
    // Auth refus + scope lecture seule + iPhone écriture refusée.
    let (s, _) = http(&f, "GET", "/api/v1/agents", None, None).await;
    assert_eq!(s, 401);
    let (s, b) = cmd(
        &f,
        "tok-read",
        "agents.assign",
        json!({"agent_id":1,"job":"X"}),
    )
    .await;
    assert_eq!(s, 403);
    assert_eq!(b["code"], "forbidden_scope");
    let (s, b) = cmd(
        &f,
        "tok-iphone",
        "agents.assign",
        json!({"agent_id":1,"job":"X"}),
    )
    .await;
    assert_eq!(s, 403);
    assert_eq!(b["details"]["reason"], "iphone_read_only");
    // Bob projet A, double affectation refusée.
    let (s, b) = cmd(&f, "tok-write", "agents.assign", json!({
        "agent_id":1,"job":"Supervision A","parent_agent_id":0,"project_id":"projet-a","repo_id":"Eve",
        "points":[{"point_id":"2.1","weight":30},{"point_id":"2.2","weight":20}]
    })).await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["card"]["name"], "Bob");
    assert_eq!(b["card"]["parent"]["name"], "Eve");
    let (s, b) = cmd(
        &f,
        "tok-write",
        "agents.assign",
        json!({"agent_id":1,"job":"Double"}),
    )
    .await;
    assert_eq!(s, 409);
    assert_eq!(b["code"], "already_assigned");
    // Points pondérés : officielle 60, estimation 80 séparée.
    let (s, _) = cmd(
        &f,
        "tok-write",
        "agents.prove_point",
        json!({"agent_id":1,"point_id":"2.1","evidence":"cargo test ok"}),
    )
    .await;
    assert_eq!(s, 200);
    let (s, _) = cmd(
        &f,
        "tok-write",
        "agents.declare_estimate",
        json!({"agent_id":1,"estimate_pct":80}),
    )
    .await;
    assert_eq!(s, 200);
    let (_, b) = http(&f, "GET", "/api/v1/agents/1", Some("tok-read"), None).await;
    assert_eq!(b["progress_official_pct"], 60);
    assert_eq!(b["progress_estimate_pct"], 80);
    // Blocked figé.
    let (s, _) = cmd(
        &f,
        "tok-write",
        "agents.set_status",
        json!({"agent_id":1,"status":"blocked","reason":"attente"}),
    )
    .await;
    assert_eq!(s, 200);
    let (s, b) = cmd(
        &f,
        "tok-write",
        "agents.prove_point",
        json!({"agent_id":1,"point_id":"2.2","evidence":"x"}),
    )
    .await;
    assert_eq!(s, 409);
    assert_eq!(b["code"], "invalid_transition");
    let (_, b) = http(&f, "GET", "/api/v1/agents/1", Some("tok-read"), None).await;
    assert_eq!(b["progress_official_pct"], 60);
    assert_eq!(b["frozen"], true);
    // Clôture A puis B : historique séparé.
    let (s, _) = cmd(
        &f,
        "tok-write",
        "agents.unassign",
        json!({"agent_id":1,"outcome":"done","summary":"A clos"}),
    )
    .await;
    assert_eq!(s, 200);
    let (s, _) = cmd(&f, "tok-write", "agents.assign", json!({
        "agent_id":1,"job":"Supervision B","parent_agent_id":0,"project_id":"projet-b","repo_id":"Eve"
    })).await;
    assert_eq!(s, 200);
    let (_, b) = http(
        &f,
        "GET",
        "/api/v1/agents/1/history?project_id=projet-a",
        Some("tok-read"),
        None,
    )
    .await;
    assert_eq!(b["history"].as_array().unwrap().len(), 1);
    assert_eq!(b["history"][0]["summary"], "A clos");
    let (_, b) = http(
        &f,
        "GET",
        "/api/v1/agents/1/memory/export",
        Some("tok-read"),
        None,
    )
    .await;
    assert!(b["history_md"]
        .as_str()
        .unwrap()
        .contains("### projet-a / Eve"));
    assert!(b["profile_md"].as_str().unwrap().contains("Bob"));
    // Export v5 shadow généré, ID conservé.
    let (_, b) = http(
        &f,
        "GET",
        "/api/v1/registry/export-v5",
        Some("tok-read"),
        None,
    )
    .await;
    assert_eq!(b["agents"][0]["agent_id"], 1);
    assert!(f.dir.join("status-source.core-shadow.json").exists());
    let _ = std::fs::remove_dir_all(&f.dir);
}

#[tokio::test]
async fn ws_snapshot_push_commande_et_resync() {
    let f = fixture().await;
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{}/ws", f.addr))
        .await
        .unwrap();
    let hello = Envelope::new(
        Kind::Control,
        "sys.hello",
        "sys",
        "dashboard-pc",
        json!({
            "protocol_versions":[1],"client_id":"dashboard-pc","client_kind":"dashboard-pc",
            "last_seq":0,"token":"tok-read","channels":["sys","agents"]
        }),
    );
    ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
        .await
        .unwrap();
    let mut snapshot = None;
    for _ in 0..10 {
        let env = next_env(&mut ws).await;
        if env.typ == "agents.snapshot" {
            snapshot = Some(env);
            break;
        }
    }
    let snapshot = snapshot.expect("agents.snapshot push");
    assert_eq!(snapshot.payload["agents"].as_array().unwrap().len(), 61);
    // Commande d'écriture via WS lecture seule : refus scope.
    let command = Envelope::new(
        Kind::Command,
        "agents.assign",
        "agents",
        "dashboard-pc",
        json!({"agent_id":1,"job":"Interdit"}),
    );
    ws.send(Message::Text(
        serde_json::to_string(&command).unwrap().into(),
    ))
    .await
    .unwrap();
    let mut refusal = None;
    for _ in 0..20 {
        let env = next_env(&mut ws).await;
        if env.kind == Kind::Error {
            refusal = Some(env);
            break;
        }
    }
    assert_eq!(refusal.unwrap().payload["code"], "forbidden_scope");
    // Écriture loopback via API -> delta poussé sur le WS abonné.
    let (s, _) = cmd(&f, "tok-write", "agents.assign", json!({
        "agent_id":28,"job":"Point Théo","parent_agent_id":1,"project_id":"eve-core","repo_id":"Eve"
    })).await;
    assert_eq!(s, 200);
    let mut delta = None;
    for _ in 0..30 {
        let env = next_env(&mut ws).await;
        if env.typ == "agents.assigned" {
            delta = Some(env);
            break;
        }
    }
    let delta = delta.expect("delta agents.assigned poussé");
    assert_eq!(delta.payload["card"]["name"], "Théo");
    assert!(delta.seq.unwrap() > 0);
    // Resync explicite -> snapshot.
    let resync = Envelope::new(
        Kind::Control,
        "sys.resync",
        "sys",
        "dashboard-pc",
        json!({"channel":"agents","since_seq":0}),
    );
    ws.send(Message::Text(
        serde_json::to_string(&resync).unwrap().into(),
    ))
    .await
    .unwrap();
    let mut snap2 = None;
    for _ in 0..30 {
        let env = next_env(&mut ws).await;
        if env.typ == "agents.snapshot" {
            snap2 = Some(env);
            break;
        }
    }
    assert!(snap2.is_some(), "snapshot de resync reçu");
    let _ = std::fs::remove_dir_all(&f.dir);
}

#[tokio::test]
async fn write_gate_tailnet_refuse_sans_certificat() {
    let f = fixture().await;
    let principal = eve_core::auth::Principal {
        client_id: "agent-vm".into(),
        kind: "agent-vm".into(),
        scopes: vec!["agents:read".into(), "agents:write".into()],
    };
    let tailnet_peer: std::net::SocketAddr = std::net::SocketAddr::from(([100, 100, 1, 1], 40000));
    let err = f
        .state
        .write_gate(&principal, tailnet_peer, "agents.assign")
        .unwrap_err();
    assert_eq!(err.code, "forbidden_scope");
    assert_eq!(err.details["reason"], "write_loopback_only_tls_pending");
    let loopback_peer: std::net::SocketAddr = "127.0.0.1:40000".parse().unwrap();
    assert!(f
        .state
        .write_gate(&principal, loopback_peer, "agents.assign")
        .is_ok());
    let _ = std::fs::remove_dir_all(&f.dir);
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
async fn ws_reconnect_last_seq_recoit_agents_snapshot() {
    // Regression etape 6 : l'agent VM ne publie status-source qu'apres
    // agents.snapshot (seed). Une reconnexion avec last_seq > 0 (replay
    // couvert ou deja a jour) doit donc recevoir le snapshot agents,
    // sinon la publication meurt en silence apres un restart Core.
    let f = fixture().await;
    for last_seq in [1_u64, 999_999] {
        let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{}/ws", f.addr))
            .await
            .unwrap();
        let hello = Envelope::new(
            Kind::Control,
            "sys.hello",
            "sys",
            "dashboard-pc",
            json!({
                "protocol_versions":[1],"client_id":"dashboard-pc","client_kind":"dashboard-pc",
                "last_seq":last_seq,"token":"tok-read","channels":["sys","agents"]
            }),
        );
        ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
            .await
            .unwrap();
        let mut snapshot = None;
        for _ in 0..15 {
            let env = next_env(&mut ws).await;
            if env.typ == "agents.snapshot" {
                snapshot = Some(env);
                break;
            }
        }
        let snapshot = snapshot.unwrap_or_else(|| {
            panic!("agents.snapshot absent a la reconnexion last_seq={last_seq}")
        });
        assert_eq!(snapshot.payload["agents"].as_array().unwrap().len(), 61);
        let _ = ws.close(None).await;
    }
    let _ = std::fs::remove_dir_all(&f.dir);
}
