//! Intégration étape 4 : Plans live (modèle, import idempotent double
//! lecture, progression officielle points prouvés, API HTTPS + canal WSS
//! plans snapshot/delta/resync, scopes dashboard/iPhone lecture,
//! agent-vm écriture, export markdown, rétention 30 jours).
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
    fixture_inner(false).await
}
async fn fixture_inner(with_source: bool) -> Fixture {
    static FIXTURE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "eve-core-plans-{}-{}-{}",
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
    if with_source {
        std::fs::write(
            dir.join("plan-source.md"),
            "# Plan source caf\u{e9}\n\n## \u{c9}tape 1\n\n- Point 1.1 : socle\n",
        )
        .unwrap();
    }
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
        plans_files: if with_source {
            vec![(dir.join("plan-source.md"), Some("eve-core".into()))]
        } else {
            vec![]
        },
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
            "agent-vm",
            "agent-vm",
            "tok-vm",
            &["plans:read", "plans:write", "agents:read"],
        ),
        rec(
            "dashboard-pc",
            "dashboard-pc",
            "tok-dash",
            &["plans:read", "agents:read", "panel:read", "panel:write"],
        ),
        // plans:write volontaire sur iPhone : le kind reste lecture seule.
        rec(
            "iphone",
            "iphone",
            "tok-iphone",
            &["plans:read", "plans:write", "panel:read", "panel:write"],
        ),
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
    let mut req = format!("{method} {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\ncontent-type: application/json\r\ncontent-length: {}\r\n", payload.len());
    if let Some(t) = token {
        req += &format!("authorization: Bearer {t}\r\n");
    }
    req += &format!("\r\n{payload}");
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut resp = String::new();
    stream.read_to_string(&mut resp).await.unwrap();
    let status: u16 = resp.split_whitespace().nth(1).unwrap().parse().unwrap();
    let head = resp.split("\r\n\r\n").next().unwrap_or("").to_lowercase();
    let body = resp.split("\r\n\r\n").nth(1).unwrap_or("{}").to_string();
    let value = serde_json::from_str(&body).unwrap_or(Value::Null);
    (status, format!("{head}\n{body}"), value)
}
async fn cmd(f: &Fixture, token: &str, id: &str, typ: &str, payload: Value) -> (u16, Value) {
    let (s, _, b) = http(
        f,
        "POST",
        "/api/v1/plans/commands",
        Some(token),
        Some(json!({"type": typ, "id": id, "payload": payload})),
    )
    .await;
    (s, b)
}

fn snapshot_nodes() -> Value {
    json!([{
        "id": "plan-eve-core", "title": "Eve Core", "status": "en_cours", "project_id": "eve-core",
        "source": "instantane-2026-12-24", "updated": "24 déc. 2026",
        "children": [{
            "id": "etape-4", "title": "Étape 4 — Plans live", "status": "en_cours",
            "children": [
                {"id": "point-4-1", "title": "Modèle", "status": "termine", "proof": "cargo test plans ok", "agent_id": 27, "task_id": "etape4"},
                {"id": "point-4-2", "title": "Import", "status": "termine"},
                {"id": "point-4-3", "title": "UI Jade", "status": "a_faire", "depends_on": ["point-4-1"], "declared_progress_pct": 80}
            ]
        }]
    }])
}

#[tokio::test]
async fn plans_import_progression_scopes_export_retention() {
    let f = fixture().await;
    // Lecture sans scope / sans token refusée ; dashboard + iPhone lecture OK (vide).
    assert_eq!(http(&f, "GET", "/api/v1/plans", None, None).await.0, 401);
    assert_eq!(
        http(&f, "GET", "/api/v1/plans", Some("tok-none"), None)
            .await
            .0,
        403
    );
    let (s, _, b) = http(&f, "GET", "/api/v1/plans", Some("tok-dash"), None).await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["plans"].as_array().unwrap().len(), 0);

    // Écriture dashboard et iPhone refusée même avec scope ; agent-vm acceptée.
    for tok in ["tok-dash", "tok-iphone"] {
        let (s, b) = cmd(
            &f,
            tok,
            "cmd-refus",
            "plans.upsert_node",
            json!({"id": "x", "kind": "plan", "title": "X", "status": "actif"}),
        )
        .await;
        assert_eq!(s, 403, "{tok} {b}");
        assert_eq!(b["code"], "forbidden_scope");
    }
    // Import instantané (nested) par agent-vm, puis réimport idempotent.
    let import =
        json!({"source": "instantane-2026-12-24", "format": "json", "nodes": snapshot_nodes()});
    let (s, _, b) = http(
        &f,
        "POST",
        "/api/v1/plans/import",
        Some("tok-vm"),
        Some(import.clone()),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["added"], 5, "{b}");
    assert_eq!(b["replayed"], false);
    let (s, _, b2) = http(
        &f,
        "POST",
        "/api/v1/plans/import",
        Some("tok-vm"),
        Some(import),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(b2["replayed"], true, "{b2}");
    assert_eq!(b2["added"], 0);

    // Progression officielle : 1 point prouvé / 3, déclaré 80 ignoré, termine sans preuve ne compte pas.
    let (s, _, b) = http(
        &f,
        "GET",
        "/api/v1/plans/plan-eve-core",
        Some("tok-iphone"),
        None,
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["progress_official_pct"], 33, "{b}");
    assert_eq!(b["proven_points"], 1);
    assert_eq!(b["total_points"], 3);
    let etape = &b["children"][0];
    assert_eq!(etape["kind"], "etape");
    assert_eq!(etape["children"][0]["kind"], "point");
    assert_eq!(etape["children"][0]["agent_id"], 27);
    assert_eq!(etape["children"][2]["depends_on"], json!(["point-4-1"]));
    // Projet (route plan §5.3) + filtres/recherche.
    let (s, _, b) = http(
        &f,
        "GET",
        "/api/v1/projects/eve-core/plan",
        Some("tok-dash"),
        None,
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["plans"].as_array().unwrap().len(), 1);
    let (_, _, b) = http(&f, "GET", "/api/v1/plans?q=Import", Some("tok-dash"), None).await;
    assert!(
        b["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["id"] == "point-4-2"),
        "{b}"
    );

    // termine sans preuve refusé ; avec preuve accepté, idempotence commande.
    let (s, b) = cmd(
        &f,
        "tok-vm",
        "cmd-proof-1",
        "plans.set_status",
        json!({"id": "point-4-3", "status": "termine"}),
    )
    .await;
    assert_eq!(s, 422, "{b}");
    assert_eq!(b["code"], "proof_missing");
    let (s, b) = cmd(
        &f,
        "tok-vm",
        "cmd-proof-2",
        "plans.set_status",
        json!({"id": "point-4-3", "status": "termine", "proof": "capture Jade + tests verts"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["node"]["progress_official_pct"], 100);
    let (s, b) = cmd(
        &f,
        "tok-vm",
        "cmd-proof-2",
        "plans.set_status",
        json!({"id": "point-4-3", "status": "termine", "proof": "capture Jade + tests verts"}),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(b["replayed"], true, "{b}");

    // Double lecture : réimport divergent ne perd pas l'état live, écart expliqué.
    let divergent = json!({"source": "instantane-2026-12-24", "format": "json", "nodes": [{
        "id": "plan-eve-core", "title": "Eve Core", "status": "parque", "children": [{
            "id": "etape-4", "title": "Étape 4 — Plans live", "status": "en_cours", "children": [
                {"id": "point-4-3", "title": "UI Jade", "status": "a_faire"}]}]}]});
    let (s, _, b) = http(
        &f,
        "POST",
        "/api/v1/plans/import",
        Some("tok-vm"),
        Some(divergent),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert!(!b["divergences"].as_array().unwrap().is_empty(), "{b}");
    let (_, _, b) = http(
        &f,
        "GET",
        "/api/v1/plans/plan-eve-core",
        Some("tok-dash"),
        None,
    )
    .await;
    assert_eq!(b["status"], "en_cours", "état live préservé: {b}");
    assert_eq!(b["children"][0]["children"][2]["status"], "termine");

    // Dépendance cyclique / inconnue refusée, lien agent/tâche accepté.
    let (s, b) = cmd(
        &f,
        "tok-vm",
        "cmd-link-cycle",
        "plans.link",
        json!({"id": "point-4-1", "depends_on": ["point-4-3"]}),
    )
    .await;
    assert_eq!(s, 422, "{b}");
    let (s, b) = cmd(
        &f,
        "tok-vm",
        "cmd-link-agent",
        "plans.link",
        json!({"id": "point-4-3", "agent_id": 19, "task_id": "jade-ui"}),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["node"]["agent_id"], 19);

    // Import markdown fichier plan : étapes/points, idempotent par source+contenu.
    let md = "# Plan fichier\n\n## Étape 1 — Socle\n\n- Point 1.1 : modèle\n- [x] Point 1.2 : tests\n\n## Étape 2 — Suite\n\n- Point 2.1 : UI\n";
    let imp = json!({"source": "plan-fichier.md", "format": "markdown", "content": md, "project_id": "eve-core"});
    let (s, _, b) = http(
        &f,
        "POST",
        "/api/v1/plans/import",
        Some("tok-vm"),
        Some(imp.clone()),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert!(b["added"].as_u64().unwrap() >= 5, "{b}");
    let (_, _, b) = http(
        &f,
        "POST",
        "/api/v1/plans/import",
        Some("tok-vm"),
        Some(imp),
    )
    .await;
    assert_eq!(b["replayed"], true);

    // Export markdown lisible, content-type markdown.
    let (s, raw, _) = http(
        &f,
        "GET",
        "/api/v1/plans/plan-eve-core/export.md",
        Some("tok-dash"),
        None,
    )
    .await;
    assert_eq!(s, 200, "{raw}");
    assert!(raw.contains("text/markdown"), "{raw}");
    assert!(
        raw.contains("# Eve Core") && raw.contains("point-4-1"),
        "{raw}"
    );

    // Rétention : plan fini depuis >30 j purgé, récent conservé (seam domaine).
    let (s, _) = cmd(
        &f,
        "tok-vm",
        "cmd-old",
        "plans.upsert_node",
        json!({
        "id": "plan-ancien", "kind": "plan", "title": "Ancien", "status": "termine",
        "proof": "fait", "finished_at": "2026-11-01T00:00:00+01:00"}),
    )
    .await;
    assert_eq!(s, 200);
    let purged = f.state.purge_finished_plans("2026-12-25T00:00:00+01:00");
    assert_eq!(purged, vec!["plan-ancien".to_string()]);
    assert_eq!(
        http(
            &f,
            "GET",
            "/api/v1/plans/plan-ancien",
            Some("tok-dash"),
            None
        )
        .await
        .0,
        404
    );
    let _ = std::fs::remove_dir_all(&f.dir);
}

async fn ws_hello(
    f: &Fixture,
    client: &str,
    token: &str,
    channels: &[&str],
    last_seq: u64,
) -> futures_util::stream::SplitStream<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
> {
    let url = format!("ws://{}/ws", f.addr);
    let (ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let (mut sink, source) = ws.split();
    let hello = Envelope::new(
        Kind::Control,
        "sys.hello",
        "sys",
        client,
        json!({
        "client_id": client, "token": token, "protocol_versions": [1],
        "channels": channels, "last_seq": last_seq }),
    );
    sink.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
        .await
        .unwrap();
    // Garder le sink vivant via fuite contrôlée du test (fermeture à la fin du process de test).
    std::mem::forget(sink);
    source
}
async fn next_typ(
    source: &mut futures_util::stream::SplitStream<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    >,
    typ: &str,
) -> Envelope {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            match source.next().await {
                Some(Ok(Message::Text(t))) => {
                    let env: Envelope = serde_json::from_str(&t).unwrap();
                    if env.typ == typ {
                        return env;
                    }
                }
                other => panic!("WS fermé en attendant {typ}: {other:?}"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timeout en attendant {typ}"))
}

#[tokio::test]
async fn plans_wss_snapshot_delta_resync_et_scope_canal() {
    let f = fixture().await;
    let import =
        json!({"source": "instantane-2026-12-24", "format": "json", "nodes": snapshot_nodes()});
    assert_eq!(
        http(
            &f,
            "POST",
            "/api/v1/plans/import",
            Some("tok-vm"),
            Some(import)
        )
        .await
        .0,
        200
    );
    // Abonné dashboard plans:read : welcome + snapshot plans.
    let mut dash = ws_hello(&f, "dashboard-pc", "tok-dash", &["sys", "plans"], 0).await;
    let welcome = next_typ(&mut dash, "sys.welcome").await;
    assert!(
        welcome.payload["channels"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == "plans"),
        "{}",
        welcome.payload
    );
    let snap = next_typ(&mut dash, "plans.snapshot").await;
    assert_eq!(snap.channel, "plans");
    assert_eq!(snap.payload["plans"].as_array().unwrap().len(), 1);
    // Delta live après écriture agent-vm (HTTP), seq présent.
    let (s, _) = cmd(
        &f,
        "tok-vm",
        "cmd-delta",
        "plans.set_status",
        json!({"id": "point-4-2", "status": "termine", "proof": "import prouvé"}),
    )
    .await;
    assert_eq!(s, 200);
    let delta = next_typ(&mut dash, "plans.node_changed").await;
    assert_eq!(delta.channel, "plans");
    assert!(delta.seq.unwrap() > 0);
    assert_eq!(delta.payload["node"]["id"], "point-4-2");
    assert_eq!(
        delta.payload["plan"]["progress_official_pct"], 66,
        "{}",
        delta.payload
    );
    // Sans scope : canal plans refusé (pas dans welcome), erreur typée.
    let mut none = ws_hello(&f, "sans-scope", "tok-none", &["sys", "plans"], 0).await;
    let welcome = next_typ(&mut none, "sys.welcome").await;
    assert!(!welcome.payload["channels"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c == "plans"));
    let err = next_typ(&mut none, "sys.error").await;
    assert_eq!(err.payload["code"], "forbidden_scope");
    assert_eq!(err.payload["details"]["required_scope"], "plans:read");
    let _ = std::fs::remove_dir_all(&f.dir);
}

#[tokio::test]
async fn plans_source_files_allowlist_cas_bak_reimport() {
    let f = fixture_inner(true).await;
    let (s, _, b) = http(
        &f,
        "GET",
        "/api/v1/plans/source-files",
        Some("tok-dash"),
        None,
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let files = b["result"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 1, "{b}");
    assert_eq!(files[0]["file_name"], "plan-source.md");
    assert_eq!(files[0]["project_id"], "eve-core");
    let key = files[0]["source_key"].as_str().unwrap().to_string();
    assert!(
        !key.contains('/') && !key.contains('\\') && !key.contains(".."),
        "{key}"
    );
    assert_eq!(
        http(
            &f,
            "GET",
            "/api/v1/plans/source-files",
            Some("tok-iphone"),
            None
        )
        .await
        .0,
        403
    );
    assert_eq!(
        http(
            &f,
            "GET",
            "/api/v1/plans/source-files",
            Some("tok-none"),
            None
        )
        .await
        .0,
        403
    );
    let (s, _, b) = http(
        &f,
        "GET",
        &format!("/api/v1/plans/source-files/{key}"),
        Some("tok-dash"),
        None,
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let base = b["result"]["sha256"].as_str().unwrap().to_string();
    assert!(b["result"]["content"]
        .as_str()
        .unwrap()
        .contains("Point 1.1"));
    for bad in [
        "..%2F..%2Fsecret.md",
        "autre.md",
        "C%3A%5CWindows%5Cwin.ini",
    ] {
        let (s, _, b) = http(
            &f,
            "GET",
            &format!("/api/v1/plans/source-files/{bad}"),
            Some("tok-dash"),
            None,
        )
        .await;
        assert_eq!(s, 422, "{bad} {b}");
        assert_eq!(b["details"]["reason"], "hors_allowlist", "{b}");
    }
    let before = std::fs::read(f.dir.join("plan-source.md")).unwrap();
    let (s, _, b) = http(
        &f,
        "PUT",
        &format!("/api/v1/plans/source-files/{key}"),
        Some("tok-dash"),
        Some(json!({"id":"src-cmd-conflit","content":"# ecrase\n","base_sha256":"0".repeat(64)})),
    )
    .await;
    assert_eq!(s, 409, "{b}");
    assert_eq!(std::fs::read(f.dir.join("plan-source.md")).unwrap(), before);
    let nouveau = "# Plan source caf\u{e9}\n\n## \u{c9}tape 1\n\n- Point 1.1 : socle\n- Point 1.2 : ajout \u{e9}dit\u{e9}\n";
    let (s, _, b) = http(
        &f,
        "PUT",
        &format!("/api/v1/plans/source-files/{key}"),
        Some("tok-dash"),
        Some(json!({"id":"src-cmd-1","content":nouveau,"base_sha256":base})),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let bak = b["result"]["backup_name"].as_str().unwrap().to_string();
    assert!(bak.starts_with("plan-source.md.bak-"), "{bak}");
    assert_eq!(std::fs::read(f.dir.join(&bak)).unwrap(), before);
    assert_eq!(
        std::fs::read(f.dir.join("plan-source.md")).unwrap(),
        nouveau.as_bytes()
    );
    assert!(f.dir.join("plans-source-writes.jsonl").exists());
    let (s, _, b) = http(&f, "GET", "/api/v1/plans?q=ajout", Some("tok-dash"), None).await;
    assert_eq!(s, 200);
    assert!(
        b["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["title"].as_str().unwrap_or("").contains("ajout")),
        "{b}"
    );
    let count_bak = |f: &Fixture| {
        std::fs::read_dir(&f.dir)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .contains(".bak-")
            })
            .count()
    };
    let nb_bak = count_bak(&f);
    let (s, _, b) = http(
        &f,
        "PUT",
        &format!("/api/v1/plans/source-files/{key}"),
        Some("tok-dash"),
        Some(json!({"id":"src-cmd-1","content":nouveau,"base_sha256":base})),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["result"]["replayed"], true, "{b}");
    assert_eq!(count_bak(&f), nb_bak);
    let _ = std::fs::remove_dir_all(&f.dir);
}
