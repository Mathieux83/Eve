use super::*;

#[test]
fn resultat_eve_command_borne_symetrique_et_id_inconnu() {
    assert_eq!(EVE_COMMAND_RESULT_MAX_FRAME, 4 * 1024 * 1024);
    assert!(eve_command_result_relay_allowed(Role::Bridge, 100));
    assert!(!eve_command_result_relay_allowed(Role::Client, 100));
    assert!(eve_command_result_relay_allowed(
        Role::Bridge,
        EVE_COMMAND_RESULT_MAX_FRAME
    ));
    assert!(!eve_command_result_relay_allowed(
        Role::Bridge,
        EVE_COMMAND_RESULT_MAX_FRAME + 1
    ));

    // Resultat > 4 Mio : non relaye tel quel ; l'emettrice suivie
    // recoit une erreur synthetique, le suivi est consomme.
    let mut pending: HashMap<String, PendingCommand> = HashMap::new();
    register_pending_command(&mut pending, "id-1", 2, "echo ok");
    let action = eve_command_result_action(
        Role::Bridge,
        EVE_COMMAND_RESULT_MAX_FRAME + 1,
        "id-1",
        3,
        &mut pending,
    );
    match action {
        EveCommandResultAction::Oversize(Some(fan)) => {
            assert_eq!(fan.sender, 0);
            assert_eq!(fan.target, FanoutTarget::Conn(2));
            assert!(fanout_visible(&fan, 2, Role::Client));
            assert!(!fanout_visible(&fan, 4, Role::Client));
            let back: Envelope = serde_json::from_str(&fan.json).unwrap();
            match back {
                Envelope::EveCommandResult {
                    id, exit, error, ..
                } => {
                    assert_eq!(id, "id-1");
                    assert_eq!(exit, Some(-1));
                    assert_eq!(error.as_deref(), Some("resultat trop gros"));
                }
                _ => panic!("mauvaise variante"),
            }
        }
        _ => panic!("refus resultat trop gros attendu"),
    }
    assert!(!pending.contains_key("id-1"), "suivi consomme");

    // Resultat trop gros avec id inconnu : aucun relais, pas d'erreur.
    let mut pending_b: HashMap<String, PendingCommand> = HashMap::new();
    let action_b = eve_command_result_action(
        Role::Bridge,
        EVE_COMMAND_RESULT_MAX_FRAME + 1,
        "inconnu",
        3,
        &mut pending_b,
    );
    assert!(matches!(action_b, EveCommandResultAction::Oversize(None)));

    // Resultat normal : relaye a l'emettrice suivie, cmd rendue
    // pour l'historique, suivi consomme.
    let mut pending2: HashMap<String, PendingCommand> = HashMap::new();
    register_pending_command(&mut pending2, "id-1", 2, "echo ok");
    let action2 = eve_command_result_action(Role::Bridge, 100, "id-1", 3, &mut pending2);
    match action2 {
        EveCommandResultAction::Relay(target, cmd) => {
            assert_eq!(target, FanoutTarget::Conn(2));
            assert_eq!(cmd, "echo ok");
        }
        _ => panic!("relais attendu"),
    }
    assert!(pending2.is_empty());

    // Id inconnu : aucun relais, suivi intact.
    let mut pending3: HashMap<String, PendingCommand> = HashMap::new();
    register_pending_command(&mut pending3, "id-1", 2, "echo ok");
    let action3 = eve_command_result_action(Role::Bridge, 100, "inconnu", 3, &mut pending3);
    assert!(matches!(action3, EveCommandResultAction::Ignore));
    assert_eq!(pending3.get("id-1").map(|p| p.conn), Some(2));
}

#[test]
fn deconnexion_ne_purge_pas_pending_commands() {
    // Spec amendee : la deconnexion d'une connexion ne purge plus
    // pending_commands (pending_writes, lui, reste purge). La map
    // est bornee par le plafond 128 et chaque resultat retire son
    // entree : une commande survivant a la deconnexion de son
    // emettrice peut encore etre annulee apres reconnexion, et son
    // resultat arrete repart vers la connexion vivante (rebind).
    let mut pending: HashMap<String, PendingCommand> = HashMap::new();
    register_pending_command(&mut pending, "id-a", 2, "echo a");
    register_pending_command(&mut pending, "id-b", 2, "echo b");
    register_pending_command(&mut pending, "id-c", 4, "echo c");
    // Deconnexion de la connexion 2 : aucune purge des commandes.
    assert_eq!(pending.len(), 3);
    assert_eq!(pending.get("id-a").map(|p| p.conn), Some(2));
    assert_eq!(pending.get("id-b").map(|p| p.conn), Some(2));
    assert_eq!(pending.get("id-c").map(|p| p.conn), Some(4));
    // Le resultat d'une commande de l'emettrice partie est encore
    // relaye (et historise) au lieu d'etre perdu, puis l'entree
    // est retiree par ce resultat.
    let action = eve_command_result_action(Role::Bridge, 100, "id-a", 3, &mut pending);
    match action {
        EveCommandResultAction::Relay(target, cmd) => {
            assert_eq!(target, FanoutTarget::Conn(2));
            assert_eq!(cmd, "echo a");
        }
        _ => panic!("resultat apres deconnexion non relaye"),
    }
    assert!(!pending.contains_key("id-a"));
    assert!(pending.contains_key("id-b"));
    assert!(pending.contains_key("id-c"));
}

#[test]
fn annulation_eve_command_relais_authentifie_rebind_reconnexion() {
    let mut pending: HashMap<String, PendingCommand> = HashMap::new();
    register_pending_command(&mut pending, "id-1", 2, "sleep 60");

    // Role Bridge emetteur : ignore, aucun relais, aucun rebind.
    let action = eve_command_cancel_action(Role::Bridge, 100, "id-1", 3, &mut pending);
    assert!(matches!(action, EveCommandCancelAction::Ignore));
    assert_eq!(pending.get("id-1").map(|p| p.conn), Some(2));

    // Id inconnu (ou deja termine) : aucun relais, no-op silencieux.
    let action = eve_command_cancel_action(Role::Client, 100, "inconnu", 2, &mut pending);
    assert!(matches!(action, EveCommandCancelAction::Ignore));
    assert_eq!(pending.get("id-1").map(|p| p.conn), Some(2));

    // Trame trop grosse : aucun relais (meme borne que eve_command),
    // aucun rebind.
    let action = eve_command_cancel_action(
        Role::Client,
        EVE_COMMAND_MAX_FRAME + 1,
        "id-1",
        9,
        &mut pending,
    );
    assert!(matches!(action, EveCommandCancelAction::Ignore));
    assert_eq!(pending.get("id-1").map(|p| p.conn), Some(2));

    // Nouveau comportement (spec amendee) : autre connexion que
    // l'emettrice suivie (reconnexion de l'app) : l'annulation est
    // relayee et tracked.conn est rebind sur la connexion
    // emettrice du cancel, indifferemment meme connexion ou
    // reconnexion.
    let action = eve_command_cancel_action(Role::Client, 100, "id-1", 4, &mut pending);
    assert!(matches!(action, EveCommandCancelAction::Relay));
    assert_eq!(
        pending.get("id-1").map(|p| p.conn),
        Some(4),
        "rebind sur la connexion vivante"
    );

    // Id en attente + meme connexion : relais aux bridges, rebind
    // idempotent.
    let action = eve_command_cancel_action(Role::Client, 100, "id-1", 4, &mut pending);
    assert!(matches!(action, EveCommandCancelAction::Relay));
    assert_eq!(pending.get("id-1").map(|p| p.conn), Some(4));

    // Pending conserve apres annulation : le resultat arrete doit
    // encore etre relaye, cible sur la nouvelle connexion, et
    // historise (cmd rendue).
    let action = eve_command_result_action(Role::Bridge, 100, "id-1", 3, &mut pending);
    match action {
        EveCommandResultAction::Relay(target, cmd) => {
            assert_eq!(target, FanoutTarget::Conn(4));
            assert_eq!(cmd, "sleep 60");
        }
        _ => panic!("resultat apres annulation non relaye"),
    }
    assert!(pending.is_empty());
}

#[test]
fn historique_commandes_error_persiste_et_anciennes_lignes() {
    let dir =
        std::env::temp_dir().join(format!("eve-console-vm-historique-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("eve-commands.jsonl");
    // Ancienne ligne sans champ error : reste lisible et conservee.
    std::fs::write(
        &path,
        "{\"id\":\"ancien\",\"ts\":\"2026-12-21T12:00:00+01:00\",\"cmd\":\"echo ok\",\"exit\":0,\"duration_ms\":5,\"truncated\":false,\"stdout\":\"ok\\n\",\"stderr\":\"\"}\n",
    )
    .unwrap();
    // Commande arretee : error persiste tel quel.
    let stopped = eve_command_history_line(
        "id-arretee",
        "2026-12-22T11:40:00+01:00",
        "sleep 60",
        None,
        42000,
        false,
        "partiel\n",
        "",
        Some("arrêtée par l'utilisateur"),
    );
    append_eve_command_history(&path, &stopped).unwrap();
    // Commande normale : error null explicite.
    let ok = eve_command_history_line(
        "id-ok",
        "2026-12-22T11:41:00+01:00",
        "echo ok",
        Some(0),
        12,
        false,
        "ok\n",
        "",
        None,
    );
    append_eve_command_history(&path, &ok).unwrap();

    let content = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<serde_json::Value> = content
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["id"], "ancien");
    assert!(lines[0].get("error").is_none(), "ancienne ligne inchangee");
    assert_eq!(lines[1]["id"], "id-arretee");
    assert!(lines[1]["exit"].is_null());
    assert_eq!(lines[1]["error"], "arrêtée par l'utilisateur");
    assert_eq!(lines[2]["id"], "id-ok");
    assert!(lines[2]["error"].is_null(), "error null explicite");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn historique_commandes_rotation_20() {
    assert_eq!(EVE_COMMANDS_HISTORY_KEEP, 20);
    let dir = std::env::temp_dir().join(format!("eve-t13-historique-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("eve-commands.jsonl");
    // Ligne invalide preexistante : ignoree a la reecriture.
    std::fs::write(&path, "pas du json\n").unwrap();
    for i in 0..25 {
        let line = eve_command_history_line(
            &format!("id-{i}"),
            "2026-12-21T12:00:00+01:00",
            &format!("echo {i}"),
            Some(0),
            10 + i as u64,
            false,
            &format!("{i}\n"),
            "",
            None,
        );
        append_eve_command_history(&path, &line).unwrap();
    }
    let content = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = content.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(lines.len(), 20, "rotation a 20 lignes");
    let first: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(first["id"], "id-5", "les plus recentes sont gardees");
    let last: serde_json::Value = serde_json::from_str(lines[19]).unwrap();
    assert_eq!(last["id"], "id-24");
    assert_eq!(last["cmd"], "echo 24", "cmd retrouve par id via le suivi");
    assert_eq!(last["ts"], "2026-12-21T12:00:00+01:00");
    assert_eq!(last["exit"], 0);
    assert_eq!(last["duration_ms"], 34);
    assert_eq!(last["truncated"], false);
    assert_eq!(last["stdout"], "24\n");
    assert_eq!(last["stderr"], "");
    assert!(last["error"].is_null(), "error null explicite");
    // Timeout : exit null conserve dans l'historique.
    let timeout_line = eve_command_history_line(
        "id-timeout",
        "2026-12-21T12:01:00+01:00",
        "sleep 60",
        None,
        30000,
        false,
        "",
        "",
        None,
    );
    append_eve_command_history(&path, &timeout_line).unwrap();
    let content2 = std::fs::read_to_string(&path).unwrap();
    let last2: serde_json::Value = serde_json::from_str(content2.lines().last().unwrap()).unwrap();
    assert_eq!(last2["id"], "id-timeout");
    assert!(last2["exit"].is_null(), "exit null (timeout) conserve");
    // Aucun tmp residuel.
    let restes: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(restes.is_empty(), "aucun tmp ne doit rester : {restes:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
