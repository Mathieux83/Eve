use super::*;

#[test]
fn relais_eve_command_vers_bridge_seulement() {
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

    // Garde d'emission : seul un client relaie ; un bridge emetteur
    // est ignore ; une trame > 4 Mio est refusee avant relais.
    assert_eq!(EVE_COMMAND_MAX_FRAME, 4 * 1024 * 1024);
    assert!(eve_command_relay_allowed(Role::Client, 100));
    assert!(!eve_command_relay_allowed(Role::Bridge, 100));
    assert!(eve_command_relay_allowed(
        Role::Client,
        EVE_COMMAND_MAX_FRAME
    ));
    assert!(!eve_command_relay_allowed(
        Role::Client,
        EVE_COMMAND_MAX_FRAME + 1
    ));

    // Resultat : seule la connexion emettrice suivie par id le
    // recoit ; l'autre client ne recoit rien, aucun bridge non plus.
    let mut pending: HashMap<String, PendingCommand> = HashMap::new();
    assert_eq!(
        register_pending_command(&mut pending, "id-1", 2, "echo ok"),
        PendingCommandOutcome::Tracked
    );
    assert_eq!(
        eve_command_result_target(&pending, "id-1"),
        Some(FanoutTarget::Conn(2))
    );
    assert_eq!(eve_command_result_target(&pending, "inconnu"), None);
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
        "l'autre client ne recoit rien"
    );
    assert!(
        !fanout_visible(&res, 5, Role::Bridge),
        "aucun bridge ne recoit le resultat"
    );
}

#[test]
fn relais_resultat_vers_clients() {
    // Frontiere de confiance F3b : un eve_command emis par un role
    // bridge est ignore (aucun suivi) ; un eve_command_result emis
    // par un role client est ignore (aucun relais, suivi intact).
    let mut pending: HashMap<String, PendingCommand> = HashMap::new();
    let action = eve_command_action(Role::Bridge, 100, "id-1", "echo ok", 3, &mut pending);
    assert!(matches!(action, EveCommandAction::Ignore));
    assert!(pending.is_empty());

    assert_eq!(
        register_pending_command(&mut pending, "id-1", 2, "echo ok"),
        PendingCommandOutcome::Tracked
    );
    let action2 = eve_command_result_action(Role::Client, 100, "id-1", 2, &mut pending);
    assert!(matches!(action2, EveCommandResultAction::Ignore));
    assert_eq!(pending.get("id-1").map(|p| p.conn), Some(2));
}

#[test]
fn trame_eve_command_trop_grosse_refus_explicite() {
    // Trame > 4 Mio emise par un client : refus explicite, resultat
    // synthetique (exit non nul, error + stderr explicites) a la
    // seule connexion emettrice, jamais de drop silencieux.
    let env = Envelope::EveCommand {
        id: "id-grosse".to_string(),
        cmd: "a".repeat(EVE_COMMAND_MAX_FRAME),
    };
    let frame = serde_json::to_string(&env).unwrap();
    assert!(frame.len() > EVE_COMMAND_MAX_FRAME, "trame={}", frame.len());

    let mut pending: HashMap<String, PendingCommand> = HashMap::new();
    let action = eve_command_action(
        Role::Client,
        frame.len(),
        "id-grosse",
        "echo",
        2,
        &mut pending,
    );
    match action {
        EveCommandAction::Error(fan) => {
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
                Envelope::EveCommandResult {
                    id,
                    exit,
                    stderr,
                    error,
                    ..
                } => {
                    assert_eq!(id, "id-grosse");
                    assert_eq!(exit, Some(-1));
                    assert_eq!(error.as_deref(), Some("trame trop grosse"));
                    assert!(stderr.contains("trame trop grosse"), "stderr={stderr}");
                }
                _ => panic!("mauvaise variante"),
            }
        }
        _ => panic!("refus explicite attendu"),
    }
    assert!(pending.is_empty(), "une trame refusee n'est pas suivie");

    // Un bridge emetteur d'une eve_command trop grosse reste ignore.
    let mut pending2: HashMap<String, PendingCommand> = HashMap::new();
    let action2 = eve_command_action(
        Role::Bridge,
        frame.len(),
        "id-grosse",
        "echo",
        3,
        &mut pending2,
    );
    assert!(matches!(action2, EveCommandAction::Ignore));

    // Extraction d'id pour le chemin trame illisible en enveloppe.
    assert_eq!(
        extract_eve_command_id(&frame),
        Some("id-grosse".to_string())
    );
    assert_eq!(extract_eve_command_id("{pas du json"), None);
    assert_eq!(
        extract_eve_command_id("{\"type\":\"eve_command\",\"cmd\":\"x\"}"),
        None
    );
    assert_eq!(
        extract_eve_command_id("{\"type\":\"msg\",\"id\":\"x\"}"),
        None
    );
    assert_eq!(
        extract_eve_command_id("{\"type\":\"eve_command\",\"id\":\"\"}"),
        None
    );
    assert_eq!(
        extract_eve_command_result_id("{\"type\":\"eve_command_result\",\"id\":\"r1\"}"),
        Some("r1".to_string())
    );
    assert_eq!(extract_eve_command_result_id(&frame), None);
}

#[test]
fn pending_commands_plafond_et_doublon_refus_explicites() {
    // Plafond 128 atteint : erreur synthetique a l'emettrice, la
    // demande n'est pas suivie, aucun refus silencieux.
    assert_eq!(EVE_COMMAND_MAX_PENDING, 128);
    let mut pending: HashMap<String, PendingCommand> = HashMap::new();
    for i in 0..EVE_COMMAND_MAX_PENDING {
        pending.insert(
            format!("id-{i}"),
            PendingCommand {
                conn: 9,
                cmd: "echo".to_string(),
            },
        );
    }
    assert_eq!(
        register_pending_command(&mut pending, "id-nouveau", 2, "echo ok"),
        PendingCommandOutcome::Full
    );
    let action = eve_command_action(Role::Client, 100, "id-nouveau", "echo ok", 2, &mut pending);
    match action {
        EveCommandAction::Error(fan) => {
            assert_eq!(fan.target, FanoutTarget::Conn(2));
            assert!(fanout_visible(&fan, 2, Role::Client));
            assert!(!fanout_visible(&fan, 4, Role::Client));
            let back: Envelope = serde_json::from_str(&fan.json).unwrap();
            match back {
                Envelope::EveCommandResult {
                    id, exit, error, ..
                } => {
                    assert_eq!(id, "id-nouveau");
                    assert_eq!(exit, Some(-1));
                    assert_eq!(error.as_deref(), Some("trop de demandes en attente"));
                }
                _ => panic!("mauvaise variante"),
            }
        }
        _ => panic!("refus explicite attendu"),
    }
    assert_eq!(pending.len(), EVE_COMMAND_MAX_PENDING);
    assert!(!pending.contains_key("id-nouveau"));

    // Id deja en attente : la seconde commande est refusee avec
    // erreur, l'emettrice et la cmd suivies ne sont pas ecrasees.
    let mut pending2: HashMap<String, PendingCommand> = HashMap::new();
    pending2.insert(
        "id-1".to_string(),
        PendingCommand {
            conn: 2,
            cmd: "echo premier".to_string(),
        },
    );
    assert_eq!(
        register_pending_command(&mut pending2, "id-1", 4, "echo second"),
        PendingCommandOutcome::Duplicate
    );
    let action2 = eve_command_action(Role::Client, 100, "id-1", "echo second", 4, &mut pending2);
    match action2 {
        EveCommandAction::Error(fan) => {
            assert_eq!(
                fan.target,
                FanoutTarget::Conn(4),
                "la seconde emettrice recoit l'erreur"
            );
            let back: Envelope = serde_json::from_str(&fan.json).unwrap();
            match back {
                Envelope::EveCommandResult { exit, error, .. } => {
                    assert_eq!(exit, Some(-1));
                    assert_eq!(error.as_deref(), Some("id deja en attente"));
                }
                _ => panic!("mauvaise variante"),
            }
        }
        _ => panic!("refus explicite attendu"),
    }
    assert_eq!(
        pending2.get("id-1").map(|p| p.conn),
        Some(2),
        "emettrice suivie non ecrasee"
    );
    assert_eq!(
        pending2.get("id-1").map(|p| p.cmd.as_str()),
        Some("echo premier"),
        "cmd suivie non ecrasee"
    );

    // Cas normal : suivi (connexion + cmd) puis relais.
    let mut pending3: HashMap<String, PendingCommand> = HashMap::new();
    assert_eq!(
        register_pending_command(&mut pending3, "id-ok", 2, "echo ok"),
        PendingCommandOutcome::Tracked
    );
    assert_eq!(pending3.get("id-ok").map(|p| p.conn), Some(2));
    assert_eq!(
        pending3.get("id-ok").map(|p| p.cmd.as_str()),
        Some("echo ok")
    );
    let action3 = eve_command_action(Role::Client, 100, "id-ok2", "echo ok", 2, &mut pending3);
    assert!(matches!(action3, EveCommandAction::Relay));
}
