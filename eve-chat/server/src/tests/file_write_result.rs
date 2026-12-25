use super::*;

#[test]
fn resultat_eve_file_write_borne_symetrique() {
    assert_eq!(EVE_FILE_WRITE_RESULT_MAX_FRAME, 4 * 1024 * 1024);
    assert!(eve_file_write_result_relay_allowed(Role::Bridge, 100));
    assert!(!eve_file_write_result_relay_allowed(Role::Client, 100));
    assert!(eve_file_write_result_relay_allowed(
        Role::Bridge,
        EVE_FILE_WRITE_RESULT_MAX_FRAME
    ));
    assert!(!eve_file_write_result_relay_allowed(
        Role::Bridge,
        EVE_FILE_WRITE_RESULT_MAX_FRAME + 1
    ));

    // Resultat > 4 Mio : non relaye tel quel ; l'emettrice suivie recoit
    // une erreur synthetique, le suivi est consomme.
    let mut pending: HashMap<String, u64> = HashMap::new();
    pending.insert("id-1".to_string(), 2);
    let action = eve_file_write_result_action(
        Role::Bridge,
        EVE_FILE_WRITE_RESULT_MAX_FRAME + 1,
        "id-1",
        "error",
        3,
        &mut pending,
    );
    match action {
        EveFileWriteResultAction::Oversize(Some(fan)) => {
            assert_eq!(fan.sender, 0);
            assert_eq!(fan.target, FanoutTarget::Conn(2));
            assert!(fanout_visible(&fan, 2, Role::Client));
            assert!(!fanout_visible(&fan, 4, Role::Client));
            let back: Envelope = serde_json::from_str(&fan.json).unwrap();
            match back {
                Envelope::EveFileWriteResult {
                    id, status, error, ..
                } => {
                    assert_eq!(id, "id-1");
                    assert_eq!(status, "error");
                    assert_eq!(error.as_deref(), Some("resultat trop gros"));
                }
                _ => panic!("mauvaise variante"),
            }
        }
        _ => panic!("refus resultat trop gros attendu"),
    }
    assert!(!pending.contains_key("id-1"), "suivi consomme");

    // Resultat normal : relaye a l'emettrice suivie, suivi consomme.
    let mut pending2: HashMap<String, u64> = HashMap::new();
    pending2.insert("id-1".to_string(), 2);
    let action2 = eve_file_write_result_action(Role::Bridge, 100, "id-1", "ok", 3, &mut pending2);
    assert!(matches!(
        action2,
        EveFileWriteResultAction::Relay(FanoutTarget::Conn(2))
    ));
    assert!(pending2.is_empty());

    // Id inconnu ou role client : aucun relais, suivi intact.
    let mut pending3: HashMap<String, u64> = HashMap::new();
    pending3.insert("id-1".to_string(), 2);
    let action3 =
        eve_file_write_result_action(Role::Bridge, 100, "inconnu", "ok", 3, &mut pending3);
    assert!(matches!(action3, EveFileWriteResultAction::Ignore));
    let action4 = eve_file_write_result_action(Role::Client, 100, "id-1", "ok", 2, &mut pending3);
    assert!(matches!(action4, EveFileWriteResultAction::Ignore));
    assert_eq!(pending3.get("id-1"), Some(&2));
}

#[test]
fn resultat_pending_relaye_suivi_conserve_puis_ok_consomme() {
    // pending : relaye a l'emettrice suivie, suivi conserve (le
    // resultat final doit encore pouvoir etre relaye).
    let mut pending: HashMap<String, u64> = HashMap::new();
    pending.insert("id-1".to_string(), 2);
    let action =
        eve_file_write_result_action(Role::Bridge, 100, "id-1", "pending", 3, &mut pending);
    assert!(matches!(
        action,
        EveFileWriteResultAction::Relay(FanoutTarget::Conn(2))
    ));
    assert_eq!(
        pending.get("id-1"),
        Some(&2),
        "pending ne consomme pas le suivi"
    );
    // Un second pending est idempotent.
    let action =
        eve_file_write_result_action(Role::Bridge, 100, "id-1", "pending", 3, &mut pending);
    assert!(matches!(
        action,
        EveFileWriteResultAction::Relay(FanoutTarget::Conn(2))
    ));
    assert_eq!(pending.get("id-1"), Some(&2));
    // ok apres pending : relaye et consomme.
    let action = eve_file_write_result_action(Role::Bridge, 100, "id-1", "ok", 3, &mut pending);
    assert!(matches!(
        action,
        EveFileWriteResultAction::Relay(FanoutTarget::Conn(2))
    ));
    assert!(pending.is_empty(), "ok consomme le suivi");
    // Apres consommation, un nouveau resultat est ignore.
    let action = eve_file_write_result_action(Role::Bridge, 100, "id-1", "ok", 3, &mut pending);
    assert!(matches!(action, EveFileWriteResultAction::Ignore));
    // conflict apres pending : consomme aussi.
    let mut pending2: HashMap<String, u64> = HashMap::new();
    pending2.insert("id-2".to_string(), 2);
    let _ = eve_file_write_result_action(Role::Bridge, 100, "id-2", "pending", 3, &mut pending2);
    let action =
        eve_file_write_result_action(Role::Bridge, 100, "id-2", "conflict", 3, &mut pending2);
    assert!(matches!(
        action,
        EveFileWriteResultAction::Relay(FanoutTarget::Conn(2))
    ));
    assert!(pending2.is_empty(), "conflict consomme le suivi");
}

#[test]
fn resultat_pending_id_inconnu_ignore() {
    // pending sur un id inconnu : aucun relais, suivi intact.
    let mut pending: HashMap<String, u64> = HashMap::new();
    pending.insert("id-1".to_string(), 2);
    let action =
        eve_file_write_result_action(Role::Bridge, 100, "inconnu", "pending", 3, &mut pending);
    assert!(matches!(action, EveFileWriteResultAction::Ignore));
    assert_eq!(pending.get("id-1"), Some(&2));
    // pending emis par un client : ignore aussi (bridge seul).
    let action =
        eve_file_write_result_action(Role::Client, 100, "id-1", "pending", 2, &mut pending);
    assert!(matches!(action, EveFileWriteResultAction::Ignore));
    assert_eq!(pending.get("id-1"), Some(&2));
}

#[test]
fn resultat_pending_trop_gros_erreur_synthetique_consomme() {
    // pending trop gros : meme borne symetrique que les autres
    // statuts - erreur synthetique a l'emettrice, suivi consomme.
    let mut pending: HashMap<String, u64> = HashMap::new();
    pending.insert("id-1".to_string(), 2);
    let action = eve_file_write_result_action(
        Role::Bridge,
        EVE_FILE_WRITE_RESULT_MAX_FRAME + 1,
        "id-1",
        "pending",
        3,
        &mut pending,
    );
    match action {
        EveFileWriteResultAction::Oversize(Some(fan)) => {
            assert_eq!(fan.target, FanoutTarget::Conn(2));
            let back: Envelope = serde_json::from_str(&fan.json).unwrap();
            match back {
                Envelope::EveFileWriteResult {
                    id, status, error, ..
                } => {
                    assert_eq!(id, "id-1");
                    assert_eq!(status, "error");
                    assert_eq!(error.as_deref(), Some("resultat trop gros"));
                }
                _ => panic!("mauvaise variante"),
            }
        }
        _ => panic!("refus pending trop gros attendu"),
    }
    assert!(
        !pending.contains_key("id-1"),
        "suivi consomme malgre pending"
    );
}

#[test]
fn persist_eve_info_exerce_et_presence_toutes_connexions() {
    // persist_eve_info exerce de bout en bout (dossier de donnees temporaire).
    let dir = std::env::temp_dir().join(format!("eve-t12-persist-info-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::env::set_var("EVE_CHAT_DIR", &dir);
    let info = serde_json::json!({
        "schema": 1,
        "settings": {"agent_name": "Eve"},
        "config_files": [{"key": "tools", "content": "contenu de test"}],
        "skills": [],
        "tools": []
    });
    persist_eve_info(&info);
    let path = eve_info_path();
    let read_back: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(read_back, info);
    let restes_tmp: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(
        restes_tmp.is_empty(),
        "aucun tmp ne doit rester : {restes_tmp:?}"
    );
    std::env::remove_var("EVE_CHAT_DIR");
    let _ = std::fs::remove_dir_all(&dir);

    // Presence : fanout All / sender 0 atteint toutes les connexions.
    let (tx, mut rx) = broadcast::channel::<Fanout>(4);
    let shared = Shared {
        history: Mutex::new(Vec::new()),
        presence: Mutex::new((1, 1)),
        tx,
        token: "test".to_string(),
        user_name: "user".to_string(),
        agent_name: "agent".to_string(),
        pending_writes: Mutex::new(HashMap::new()),
        pending_commands: Mutex::new(HashMap::new()),
        commands_history: Mutex::new(()),
    };
    broadcast_presence(&shared);
    let fan = rx.try_recv().unwrap();
    assert_eq!(fan.sender, 0);
    assert_eq!(fan.target, FanoutTarget::All);
    assert!(fanout_visible(&fan, 2, Role::Client));
    assert!(fanout_visible(&fan, 3, Role::Bridge));
    assert!(fanout_visible(&fan, 4, Role::Client));
}

#[test]
fn persistance_eve_info_relu_identique() {
    let dir = std::env::temp_dir().join(format!("eve-t12-persist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("eve-info.json");
    let info = serde_json::json!({
        "schema": 1,
        "settings": {"agent_name": "Eve"},
        "config_files": [{"key": "tools", "content": "contenu de test"}],
        "skills": [],
        "tools": []
    });
    persist_json(&path, &info).unwrap();
    let read_back: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(read_back, info);
    let restes_tmp: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(
        restes_tmp.is_empty(),
        "aucun tmp ne doit rester : {restes_tmp:?}"
    );
    assert!(eve_info_path().ends_with("eve-info.json"));
    let _ = std::fs::remove_dir_all(&dir);
}
