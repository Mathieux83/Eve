//! Integration 7.3 isolee : client Core send-command + retour v5.
//! Core ephemere port 0 (jamais 2027), file v5 temporaire, aucun token prod.
use eve_core::auth::{hash_token, AuthStore, ClientRecord};
use eve_core::config::Config;
use eve_core::hub::Hub;
use eve_core::run_client::{Route, RoutedRunClient, RunRequest};
use eve_core::store::MemoryStore;
use eve_core::transport::{start, AppState};
use std::sync::Arc;
use std::time::Duration;

fn echo_cmd(text: &str) -> String {
    if cfg!(windows) {
        format!("Write-Output '{text}'")
    } else {
        format!("echo '{text}'")
    }
}

#[tokio::test]
async fn client_core_isole_puis_rollback_v5_temp() {
    static FIXTURE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "eve-core-run-client-it-{}-{}-{}",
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
    let auth = AuthStore::from_records(vec![ClientRecord {
        client_id: "agent-vm".into(),
        kind: "agent-vm".into(),
        token_sha256: hash_token("tok-vm-test"),
        scopes: vec!["run:read".into(), "run:write".into()],
        revoked: false,
    }]);
    let state = AppState::new(cfg, auth, Hub::new(Arc::new(MemoryStore::default())));
    state.refresh_shadow(false).unwrap();
    let addrs = start(state).await.unwrap();
    assert_ne!(addrs[0].port(), 2027);
    let bridge_dir = dir.join("run-shadow");
    std::thread::spawn(move || {
        let _ = eve_core::session_bridge::run_bridge(&bridge_dir, false);
    });
    tokio::time::sleep(Duration::from_millis(400)).await;

    let v5_dir = dir.join("v5-temp");
    let base = format!("http://127.0.0.1:{}", addrs[0].port());
    let mut client = RoutedRunClient::isolated(&base, "tok-vm-test", v5_dir.clone()).unwrap();
    assert_eq!(client.route(), Route::V5);
    client.switch_to_core_isolated().unwrap();
    assert_eq!(client.route(), Route::Core);
    let req = RunRequest {
        cmd: echo_cmd("core-isole-ok"),
        lane: Some("Adam".into()),
        tags: vec![],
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
    assert_eq!(outcome.route, "core-isole");
    assert_eq!(outcome.status, "finished", "{outcome:?}");
    assert_eq!(outcome.exit_code, 0, "{outcome:?}");
    assert!(outcome.output.contains("core-isole-ok"), "{outcome:?}");
    assert!(!v5_dir.join("commands.jsonl").exists());

    client.rollback_to_v5();
    client.rollback_to_v5();
    assert_eq!(client.route(), Route::V5);
    let v5_watch = v5_dir.clone();
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let text = std::fs::read_to_string(v5_watch.join("commands.jsonl")).unwrap_or_default();
            if let Some(line) = text.lines().next() {
                let v: serde_json::Value = serde_json::from_str(line).unwrap();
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
        cmd: echo_cmd("v5-retour-ok"),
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
    assert_eq!(outcome2.route, "v5");
    assert_eq!(outcome2.exit_code, 0, "{outcome2:?}");
    assert!(outcome2.output.contains("v5-retour-ok"), "{outcome2:?}");
    let lines = std::fs::read_to_string(v5_dir.join("commands.jsonl")).unwrap();
    assert_eq!(
        lines.lines().count(),
        1,
        "une seule commande v5 apres rollback"
    );

    let _ = std::fs::write(dir.join("run-shadow/bridge.stop"), "stop");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let _ = std::fs::remove_dir_all(&dir);
}
