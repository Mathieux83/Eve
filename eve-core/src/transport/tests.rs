//! Tests unitaires transport (deplaces tels quels depuis transport.rs).

use super::*;
use crate::auth::{AuthStore, Principal};
use crate::hub::Hub;
use crate::protocol::Envelope;
use crate::store::{MemoryStore, Store};

struct FailingProjectionStore;
impl Store for FailingProjectionStore {
    fn append(&self, env: &mut Envelope) -> Result<u64, String> {
        env.seq = Some(1);
        Ok(1)
    }
    fn head_seq(&self) -> u64 {
        0
    }
    fn replay(&self, _since: u64, _limit: usize) -> Vec<Envelope> {
        vec![]
    }
    fn oldest_seq(&self) -> u64 {
        1
    }
    fn save_projection(&self, _name: &str, _value: &Value) -> Result<(), String> {
        Err("disque plein (test)".into())
    }
    fn load_projection(&self, _name: &str) -> Option<Value> {
        None
    }
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    static FIXTURE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "eve-core-{tag}-{}-{}-{}",
        std::process::id(),
        FIXTURE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn state_with(
    dir: &std::path::Path,
    export: std::path::PathBuf,
    store: Arc<dyn Store>,
) -> Arc<AppState> {
    let cfg = Config {
        port: 0,
        binds: vec!["127.0.0.1".parse().unwrap()],
        data_dir: dir.to_path_buf(),
        clients_file: dir.join("clients.json"),
        allow: vec![],
        origins: vec![],
        tls_cert: None,
        tls_key: None,
        heartbeat_ms: 200,
        v5_status: None,
        v5_chat: None,
        v5_commands: None,
        poll_ms: 100,
        registry_seed: None,
        v5_export_shadow: export,
        plans_snapshot: None,
        plans_files: vec![],
    };
    AppState::new(cfg, AuthStore::default(), Hub::new(store))
}

fn create_bob(state: &AppState) -> Result<Value, ApiError> {
    let principal = Principal {
        client_id: "agent-vm".into(),
        kind: "agent-vm".into(),
        scopes: vec!["admin".into()],
    };
    let peer: SocketAddr = "127.0.0.1:40000".parse().unwrap();
    state.apply_agent_command(
        &principal,
        peer,
        "agents.create",
        &json!({"agent_id": 1, "name": "Bob", "role": "coordinateur"}),
        "cmd-persist-1",
    )
}

#[test]
fn cors_chat_echo_origine_allowlistee_seulement() {
    let allowed = vec!["http://tauri.localhost".to_string()];
    let cors = cors_headers(Some("http://tauri.localhost"), &allowed);
    assert!(cors.contains("access-control-allow-origin: http://tauri.localhost"));
    assert_eq!(cors_headers(Some("https://evil.example"), &allowed), "");
    assert_eq!(cors_headers(None, &allowed), "");
}

#[test]
fn commande_ne_repond_pas_ok_si_export_echoue() {
    let dir = temp_dir("persist-export");
    // Parent de l'export = un fichier : écriture impossible.
    let blocker = dir.join("blocker");
    std::fs::write(&blocker, "x").unwrap();
    let state = state_with(
        &dir,
        blocker.join("shadow.json"),
        Arc::new(MemoryStore::default()),
    );
    assert!(state.persist_registry().is_err());
    assert_eq!(create_bob(&state).unwrap_err().code, "internal");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn commande_ne_repond_pas_ok_si_projection_echoue() {
    let dir = temp_dir("persist-projection");
    let state = state_with(
        &dir,
        dir.join("status-source.core-shadow.json"),
        Arc::new(FailingProjectionStore),
    );
    let e = state.persist_registry().unwrap_err();
    assert!(e.contains("projection registry"), "{e}");
    assert_eq!(create_bob(&state).unwrap_err().code, "internal");
    let _ = std::fs::remove_dir_all(&dir);
}
