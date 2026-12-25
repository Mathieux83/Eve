use super::*;

#[test]
fn relais_eve_file_write_vers_bridge_seulement() {
    // Requete emise par le client #2, relaiee aux bridges seuls :
    // un autre client ne la recoit pas, l'emetteur non plus.
    let fan = Fanout {
        sender: 2,
        target: FanoutTarget::Role(Role::Bridge),
        json: "{}".to_string(),
    };
    assert!(
        fanout_visible(&fan, 3, Role::Bridge),
        "le bridge doit recevoir"
    );
    assert!(
        !fanout_visible(&fan, 4, Role::Client),
        "un autre client ne recoit pas"
    );
    assert!(
        !fanout_visible(&fan, 2, Role::Client),
        "l'emetteur ne recoit pas son echo"
    );

    // Garde d'emission : seul un client relaie ; un bridge emetteur est
    // ignore ; une trame > 4 Mio est refusee avant relais.
    assert!(eve_file_write_relay_allowed(Role::Client, 100));
    assert!(!eve_file_write_relay_allowed(Role::Bridge, 100));
    assert!(eve_file_write_relay_allowed(
        Role::Client,
        EVE_FILE_WRITE_MAX_FRAME
    ));
    assert!(!eve_file_write_relay_allowed(
        Role::Client,
        EVE_FILE_WRITE_MAX_FRAME + 1
    ));

    // Resultat : cible la connexion emettrice suivie par id, personne d'autre.
    let mut pending: HashMap<String, u64> = HashMap::new();
    pending.insert("id-1".to_string(), 2);
    assert_eq!(
        eve_file_write_result_target(&pending, "id-1"),
        Some(FanoutTarget::Conn(2))
    );
    assert_eq!(eve_file_write_result_target(&pending, "inconnu"), None);
    let res = Fanout {
        sender: 3,
        target: FanoutTarget::Conn(2),
        json: "{}".to_string(),
    };
    assert!(
        fanout_visible(&res, 2, Role::Client),
        "l'emettrice recoit le resultat"
    );
    assert!(
        !fanout_visible(&res, 4, Role::Client),
        "un autre client ne recoit pas"
    );
    assert!(
        !fanout_visible(&res, 5, Role::Bridge),
        "aucun bridge ne recoit le resultat"
    );
}

#[test]
fn pire_cas_eve_file_write_512kio_controle_relaye() {
    // Pire cas legal : 512 Kio de caracteres de controle, echappes
    // en \uXXXX (x6) par serde_json, soit ~3 Mio de trame. La borne
    // serveur doit couvrir ce pire cas (4 Mio), pas 1 Mio.
    assert_eq!(EVE_FILE_WRITE_MAX_FRAME, 4 * 1024 * 1024);
    let content = "\u{0001}".repeat(512 * 1024);
    let env = Envelope::EveFileWrite {
        id: "3f6b2c1e-0000-4000-8000-000000000001".to_string(),
        path_key: "tools".to_string(),
        content,
        base_sha256: "a".repeat(64),
    };
    let frame = serde_json::to_string(&env).unwrap();
    assert!(frame.len() > 1024 * 1024, "trame={}", frame.len());
    assert!(
        frame.len() <= EVE_FILE_WRITE_MAX_FRAME,
        "trame={}",
        frame.len()
    );
    assert!(eve_file_write_relay_allowed(Role::Client, frame.len()));
    assert!(!eve_file_write_relay_allowed(
        Role::Client,
        EVE_FILE_WRITE_MAX_FRAME + 1
    ));
    // Le pire cas legal est effectivement relaye et suivi.
    let mut pending: HashMap<String, u64> = HashMap::new();
    let action = eve_file_write_action(
        Role::Client,
        frame.len(),
        "3f6b2c1e-0000-4000-8000-000000000001",
        2,
        &mut pending,
    );
    assert!(matches!(action, EveFileWriteAction::Relay));
    assert_eq!(
        pending.get("3f6b2c1e-0000-4000-8000-000000000001"),
        Some(&2)
    );
}

#[test]
fn trame_eve_file_write_trop_grosse_refus_explicite() {
    // Trame > 4 Mio emise par un client : refus explicite, resultat
    // error a la seule connexion emettrice, jamais de drop silencieux.
    let env = Envelope::EveFileWrite {
        id: "id-grosse".to_string(),
        path_key: "tools".to_string(),
        content: "a".repeat(EVE_FILE_WRITE_MAX_FRAME),
        base_sha256: "a".repeat(64),
    };
    let frame = serde_json::to_string(&env).unwrap();
    assert!(
        frame.len() > EVE_FILE_WRITE_MAX_FRAME,
        "trame={}",
        frame.len()
    );

    let mut pending: HashMap<String, u64> = HashMap::new();
    let action = eve_file_write_action(Role::Client, frame.len(), "id-grosse", 2, &mut pending);
    match action {
        EveFileWriteAction::Error(fan) => {
            assert_eq!(fan.sender, 0, "emettrice serveur, pas l'echo client");
            assert_eq!(fan.target, FanoutTarget::Conn(2));
            assert!(
                fanout_visible(&fan, 2, Role::Client),
                "l'emettrice recoit l'erreur"
            );
            assert!(
                !fanout_visible(&fan, 4, Role::Client),
                "un autre client ne recoit pas"
            );
            assert!(
                !fanout_visible(&fan, 3, Role::Bridge),
                "aucun bridge ne recoit"
            );
            let back: Envelope = serde_json::from_str(&fan.json).unwrap();
            match back {
                Envelope::EveFileWriteResult {
                    id, status, error, ..
                } => {
                    assert_eq!(id, "id-grosse");
                    assert_eq!(status, "error");
                    assert_eq!(error.as_deref(), Some("trame trop grosse"));
                }
                _ => panic!("mauvaise variante"),
            }
        }
        _ => panic!("refus explicite attendu"),
    }
    assert!(pending.is_empty(), "une trame refusee n'est pas suivie");

    // Un bridge emetteur d'une eve_file_write reste ignore (pas d'erreur).
    let mut pending2: HashMap<String, u64> = HashMap::new();
    let action2 = eve_file_write_action(Role::Bridge, frame.len(), "id-grosse", 3, &mut pending2);
    assert!(matches!(action2, EveFileWriteAction::Ignore));

    // Extraction d'id pour le chemin trame illisible : id present ou non.
    assert_eq!(
        extract_eve_file_write_id(&frame),
        Some("id-grosse".to_string())
    );
    assert_eq!(extract_eve_file_write_id("{pas du json"), None);
    assert_eq!(
        extract_eve_file_write_id("{\"type\":\"eve_file_write\",\"path_key\":\"tools\"}"),
        None
    );
    assert_eq!(
        extract_eve_file_write_id("{\"type\":\"msg\",\"id\":\"x\"}"),
        None
    );
    assert_eq!(
        extract_eve_file_write_id("{\"type\":\"eve_file_write\",\"id\":\"\"}"),
        None
    );
}

#[test]
fn pending_writes_plafond_et_doublon_refus_explicites() {
    // Plafond 128 atteint : erreur synthetique a l'emettrice, pas de
    // refus silencieux, la demande n'est pas suivie.
    let mut pending: HashMap<String, u64> = HashMap::new();
    for i in 0..EVE_FILE_WRITE_MAX_PENDING {
        pending.insert(format!("id-{i}"), 9);
    }
    assert_eq!(
        register_pending_write(&mut pending, "id-nouveau", 2),
        PendingWriteOutcome::Full
    );
    let action = eve_file_write_action(Role::Client, 100, "id-nouveau", 2, &mut pending);
    match action {
        EveFileWriteAction::Error(fan) => {
            assert_eq!(fan.target, FanoutTarget::Conn(2));
            assert!(fanout_visible(&fan, 2, Role::Client));
            assert!(!fanout_visible(&fan, 4, Role::Client));
            let back: Envelope = serde_json::from_str(&fan.json).unwrap();
            match back {
                Envelope::EveFileWriteResult {
                    id, status, error, ..
                } => {
                    assert_eq!(id, "id-nouveau");
                    assert_eq!(status, "error");
                    assert_eq!(error.as_deref(), Some("trop de demandes en attente"));
                }
                _ => panic!("mauvaise variante"),
            }
        }
        _ => panic!("refus explicite attendu"),
    }
    assert_eq!(pending.len(), EVE_FILE_WRITE_MAX_PENDING);
    assert!(!pending.contains_key("id-nouveau"));

    // Id deja en attente : la seconde ecriture est refusee avec error,
    // l'emettrice suivie n'est pas ecrasee.
    let mut pending2: HashMap<String, u64> = HashMap::new();
    pending2.insert("id-1".to_string(), 2);
    assert_eq!(
        register_pending_write(&mut pending2, "id-1", 4),
        PendingWriteOutcome::Duplicate
    );
    let action2 = eve_file_write_action(Role::Client, 100, "id-1", 4, &mut pending2);
    match action2 {
        EveFileWriteAction::Error(fan) => {
            assert_eq!(
                fan.target,
                FanoutTarget::Conn(4),
                "la seconde emettrice recoit l'erreur"
            );
            let back: Envelope = serde_json::from_str(&fan.json).unwrap();
            match back {
                Envelope::EveFileWriteResult { status, error, .. } => {
                    assert_eq!(status, "error");
                    assert_eq!(error.as_deref(), Some("id deja en attente"));
                }
                _ => panic!("mauvaise variante"),
            }
        }
        _ => panic!("refus explicite attendu"),
    }
    assert_eq!(
        pending2.get("id-1"),
        Some(&2),
        "emettrice suivie non ecrasee"
    );

    // Cas normal : suivi puis relais.
    let mut pending3: HashMap<String, u64> = HashMap::new();
    assert_eq!(
        register_pending_write(&mut pending3, "id-ok", 2),
        PendingWriteOutcome::Tracked
    );
    assert_eq!(pending3.get("id-ok"), Some(&2));
}

#[test]
fn garde_eve_info_objet_schema_et_borne() {
    assert_eq!(EVE_INFO_MAX_SERIALIZED, 4 * 1024 * 1024);
    let valide = serde_json::json!({"schema": 1, "settings": {"agent_name": "Eve"}});
    assert!(eve_info_valide(&valide));

    // Les 7 fichiers legitimes depassent 64 Kio : aucun rejet a cette taille.
    let gros_legitime = serde_json::json!({
        "schema": 1,
        "config_files": [{"key": "tools", "content": "a".repeat(100 * 1024)}]
    });
    assert!(serde_json::to_string(&gros_legitime).unwrap().len() > 64 * 1024);
    assert!(eve_info_valide(&gros_legitime));

    // Objet + schema == 1 exiges.
    assert!(!eve_info_valide(&serde_json::json!([1, 2])));
    assert!(!eve_info_valide(&serde_json::json!("texte")));
    assert!(!eve_info_valide(&serde_json::json!({"settings": {}})));
    assert!(!eve_info_valide(&serde_json::json!({"schema": 2})));
    assert!(!eve_info_valide(&serde_json::json!({"schema": "1"})));

    // Borne serialisee exacte : a la borne accepte, un octet de plus refuse.
    let base = serde_json::to_string(&serde_json::json!({"schema": 1, "x": ""}))
        .unwrap()
        .len();
    let a_la_borne =
        serde_json::json!({"schema": 1, "x": "a".repeat(EVE_INFO_MAX_SERIALIZED - base)});
    assert_eq!(
        serde_json::to_string(&a_la_borne).unwrap().len(),
        EVE_INFO_MAX_SERIALIZED
    );
    assert!(eve_info_valide(&a_la_borne));
    let trop_gros =
        serde_json::json!({"schema": 1, "x": "a".repeat(EVE_INFO_MAX_SERIALIZED - base + 1)});
    assert!(!eve_info_valide(&trop_gros));

    // Garde bridge-only du bras EveInfo : un client emetteur est ignore.
    assert!(eve_info_persist_allowed(Role::Bridge, &valide));
    assert!(!eve_info_persist_allowed(Role::Client, &valide));
    assert!(!eve_info_persist_allowed(Role::Bridge, &trop_gros));
}
