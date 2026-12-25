use super::*;
use std::fs;

#[test]
fn accuse_ok_trame_finale_nettoyage_apres_envoi() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "appliqué\n", &base);
    let id = request.id.clone();
    deposit_pending(&roots, &request);
    // L'agent applique (outil sanctionné simulé) puis dépose l'accusé.
    fs::write(&tools_path, "appliqué\n").unwrap();
    write_ack(
        &roots,
        &id,
        &serde_json::json!({
            "schema": 1,
            "type": "eve_file_write_result",
            "id": id,
            "status": "ok",
            "new_sha256": sha256_hex("appliqué\n".as_bytes()),
            "mtime": "2026-01-15T10:31:06+01:00",
            "backup_name": "TOOLS.md.bak-20260115-103106",
        }),
    );
    let deliveries = collect_write_acks(&roots);
    assert_eq!(deliveries.len(), 1);
    let delivery = &deliveries[0];
    assert_eq!(delivery.frame["status"], "ok");
    assert_eq!(delivery.frame["id"], id);
    assert_eq!(
        delivery.frame["new_sha256"],
        sha256_hex("appliqué\n".as_bytes())
    );
    assert_eq!(
        delivery.frame["backup_name"],
        "TOOLS.md.bak-20260115-103106"
    );
    assert_eq!(delivery.frame["mtime"], "2026-01-15T10:31:06+01:00");
    assert!(delivery.info_refresh, "ok déclenche un eve_info frais");
    // Avant envoi WS réussi : rien n'est nettoyé.
    assert_eq!(delivery.cleanup_paths.len(), 3);
    for p in &delivery.cleanup_paths {
        assert!(p.exists(), "nettoyé trop tôt: {p:?}");
    }
    // Après envoi simulé : nettoyage complet, cible conservée.
    cleanup_ack_files(&delivery.cleanup_paths);
    for p in &delivery.cleanup_paths {
        assert!(!p.exists(), "résidu après nettoyage: {p:?}");
    }
    assert_eq!(fs::read_to_string(&tools_path).unwrap(), "appliqué\n");
    assert!(collect_write_acks(&roots).is_empty());
}

#[test]
fn accuse_ok_sha_incoherent_erreur_synthetique() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "nouveau\n", &base);
    let id = request.id.clone();
    deposit_pending(&roots, &request);
    write_ack(
        &roots,
        &id,
        &serde_json::json!({
            "schema": 1, "type": "eve_file_write_result", "id": id,
            "status": "ok",
            "new_sha256": sha256_hex(b"autre contenu\n"),
            "backup_name": "TOOLS.md.bak-20260115-103106",
        }),
    );
    let deliveries = collect_write_acks(&roots);
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].frame["status"], "error");
    assert_eq!(deliveries[0].frame["id"], id);
    assert!(!deliveries[0].info_refresh);
    assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
}

#[test]
fn accuse_ok_sans_backup_erreur_synthetique() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "nouveau\n", &base);
    let id = request.id.clone();
    deposit_pending(&roots, &request);
    write_ack(
        &roots,
        &id,
        &serde_json::json!({
            "schema": 1, "type": "eve_file_write_result", "id": id,
            "status": "ok",
            "new_sha256": sha256_hex(b"nouveau\n"),
            "backup_name": "  ",
        }),
    );
    let deliveries = collect_write_acks(&roots);
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].frame["status"], "error");
    assert!(!deliveries[0].info_refresh);
}

#[test]
fn accuse_conflict_relecture_canonique() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "version app\n", &base);
    let id = request.id.clone();
    deposit_pending(&roots, &request);
    // La cible change entre dépôt et application ; l'accusé
    // conflit porte des champs périmés que le bridge ignore.
    fs::write(&tools_path, "modifié entre-temps\n").unwrap();
    write_ack(
        &roots,
        &id,
        &serde_json::json!({
            "schema": 1, "type": "eve_file_write_result", "id": id,
            "status": "conflict",
            "current_content": "périmé",
            "current_sha256": sha256_hex("périmé".as_bytes()),
        }),
    );
    let deliveries = collect_write_acks(&roots);
    assert_eq!(deliveries.len(), 1);
    let frame = &deliveries[0].frame;
    assert_eq!(frame["status"], "conflict");
    assert_eq!(frame["current_content"], "modifié entre-temps\n");
    assert_eq!(
        frame["current_sha256"],
        sha256_hex("modifié entre-temps\n".as_bytes())
    );
    assert!(!deliveries[0].info_refresh);
    assert_eq!(
        fs::read_to_string(&tools_path).unwrap(),
        "modifié entre-temps\n"
    );
}

#[test]
fn accuse_error_message_borne() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "nouveau\n", &base);
    let id = request.id.clone();
    deposit_pending(&roots, &request);
    write_ack(
        &roots,
        &id,
        &serde_json::json!({
            "schema": 1, "type": "eve_file_write_result", "id": id,
            "status": "error",
            "error": "é".repeat(2000),
        }),
    );
    let deliveries = collect_write_acks(&roots);
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].frame["status"], "error");
    let message = deliveries[0].frame["error"].as_str().unwrap();
    assert!(message.chars().count() <= 500, "message non borné");
    assert!(!message.is_empty());
    assert!(!deliveries[0].info_refresh);
}

#[test]
fn accuse_malforme_erreur_synthetique_sans_boucle() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "nouveau\n", &base);
    let id = request.id.clone();
    deposit_pending(&roots, &request);
    write_raw_ack(&roots, &format!("{id}.json"), "pas du json {");
    let deliveries = collect_write_acks(&roots);
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].frame["status"], "error");
    assert_eq!(deliveries[0].frame["id"], id);
    let message = deliveries[0].frame["error"].as_str().unwrap();
    assert!(message.chars().count() <= 500);
    // Nettoyage après envoi : pas de boucle de renvoi.
    cleanup_ack_files(&deliveries[0].cleanup_paths);
    assert!(collect_write_acks(&roots).is_empty());
    assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
}

#[test]
fn accuse_id_incoherent_erreur_synthetique() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "nouveau\n", &base);
    let id = request.id.clone();
    deposit_pending(&roots, &request);
    write_ack(
        &roots,
        &id,
        &serde_json::json!({
            "schema": 1, "type": "eve_file_write_result",
            "id": uuid::Uuid::new_v4().to_string(),
            "status": "error", "error": "x",
        }),
    );
    let deliveries = collect_write_acks(&roots);
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].frame["status"], "error");
    assert_eq!(deliveries[0].frame["id"], id);
}

#[test]
fn accuse_sans_demande_mis_en_quarantaine() {
    let (_dir, roots) = temp_roots();
    let id = uuid::Uuid::new_v4().to_string();
    write_ack(
        &roots,
        &id,
        &serde_json::json!({
            "schema": 1, "type": "eve_file_write_result", "id": id,
            "status": "ok",
            "new_sha256": sha256_hex(b"x\n"),
            "backup_name": "TOOLS.md.bak-20260115-103106",
        }),
    );
    let mut collector = AckCollector::new();
    assert!(collector.collect(&roots, fixed_now()).is_empty());
    // Quarantaine dès la première constatation : déplacé, pas relayé.
    assert!(!roots
        .write_queue_dir
        .join("results")
        .join(format!("{id}.json"))
        .exists());
    assert!(roots
        .write_queue_dir
        .join("results-quarantine")
        .join(format!("{id}.json"))
        .exists());
    // Tick suivant : rien à re-signaler.
    assert!(collector.collect(&roots, fixed_now()).is_empty());
    assert!(collect_write_acks(&roots).is_empty());
}

#[test]
fn accuse_nom_non_uuid_mis_en_quarantaine() {
    let (_dir, roots) = temp_roots();
    write_raw_ack(&roots, "pas-un-uuid.json", "{}");
    assert!(collect_write_acks(&roots).is_empty());
    assert!(!roots
        .write_queue_dir
        .join("results")
        .join("pas-un-uuid.json")
        .exists());
    assert!(roots
        .write_queue_dir
        .join("results-quarantine")
        .join("pas-un-uuid.json")
        .exists());
    assert!(collect_write_acks(&roots).is_empty());
}

#[test]
fn collecte_accuses_bornee_128() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    for _ in 0..130 {
        let request = req("tools", "nouveau\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "error", "error": "échec simulé",
            }),
        );
    }
    let first = collect_write_acks(&roots);
    assert_eq!(first.len(), 128);
    for d in &first {
        cleanup_ack_files(&d.cleanup_paths);
    }
    let second = collect_write_acks(&roots);
    assert_eq!(second.len(), 2);
}

#[test]
fn collecte_orphelins_n_affament_pas_les_valides() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    // 130 accusés orphelins triés avant la demande valide.
    for i in 0..130u32 {
        let orphan = format!("00000000-0000-4000-8000-{i:012}");
        write_ack(
            &roots,
            &orphan,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": orphan,
                "status": "error", "error": "orphelin",
            }),
        );
    }
    let mut request = req("tools", "nouveau\n", &base);
    request.id = "ffffffff-ffff-4fff-bfff-ffffffffffff".to_string();
    let id = request.id.clone();
    deposit_pending(&roots, &request);
    write_ack(
        &roots,
        &id,
        &serde_json::json!({
            "schema": 1, "type": "eve_file_write_result", "id": id,
            "status": "error", "error": "échec simulé",
        }),
    );
    let deliveries = collect_write_acks(&roots);
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].frame["id"], id);
    assert_eq!(deliveries[0].frame["status"], "error");
    // Les orphelins ont été mis en quarantaine, pas seulement ignorés.
    let quarantined = fs::read_dir(roots.write_queue_dir.join("results-quarantine"))
        .unwrap()
        .count();
    assert_eq!(quarantined, 130);
}

#[test]
fn accuse_trop_gros_64kio_erreur_synthetique() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "nouveau\n", &base);
    let id = request.id.clone();
    deposit_pending(&roots, &request);
    // Accusé JSON valide mais > 64 Kio : malformé pour le bridge.
    write_ack(
        &roots,
        &id,
        &serde_json::json!({
            "schema": 1, "type": "eve_file_write_result", "id": id,
            "status": "error", "error": "x".repeat(100 * 1024),
        }),
    );
    let deliveries = collect_write_acks(&roots);
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].frame["status"], "error");
    assert_eq!(deliveries[0].frame["id"], id);
    let message = deliveries[0].frame["error"].as_str().unwrap();
    assert!(message.chars().count() <= 500, "erreur non bornée");
    assert!(message.contains("invalide"), "message={message}");
}

#[test]
fn content_altere_ou_longueur_differente_erreur_synthetique() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    for tamper in ["sha", "longueur"] {
        let request = req("tools", "nouveau\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        let content_path = roots.write_queue_dir.join(format!("{id}.content"));
        if tamper == "sha" {
            fs::write(&content_path, "modifie\n").unwrap(); // même longueur (8 octets), autre sha
        } else {
            fs::write(&content_path, "nouveau\nX").unwrap(); // longueur ≠ meta.bytes
        }
        fs::write(&tools_path, "nouveau\n").unwrap();
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "ok",
                "new_sha256": sha256_hex(b"nouveau\n"),
                "backup_name": "TOOLS.md.bak-20260115-103106",
            }),
        );
        let deliveries = collect_write_acks(&roots);
        assert_eq!(deliveries.len(), 1, "tamper={tamper}");
        assert_eq!(
            deliveries[0].frame["status"], "error",
            "tamper={tamper} ne doit pas relayer ok"
        );
        assert!(!deliveries[0].info_refresh);
        cleanup_ack_files(&deliveries[0].cleanup_paths);
        fs::write(&tools_path, "initial\n").unwrap();
    }
}

#[test]
fn meta_base_sha_invalide_erreur_synthetique() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "nouveau\n", &base);
    let id = request.id.clone();
    deposit_pending(&roots, &request);
    let meta_path = roots.write_queue_dir.join(format!("{id}.json"));
    let mut meta = queue_meta(&roots, &id);
    meta["base_sha256"] = serde_json::json!("pas-du-hexa");
    fs::write(&meta_path, meta.to_string()).unwrap();
    fs::write(&tools_path, "nouveau\n").unwrap();
    write_ack(
        &roots,
        &id,
        &serde_json::json!({
            "schema": 1, "type": "eve_file_write_result", "id": id,
            "status": "ok",
            "new_sha256": sha256_hex(b"nouveau\n"),
            "backup_name": "TOOLS.md.bak-20260115-103106",
        }),
    );
    let deliveries = collect_write_acks(&roots);
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].frame["status"], "error");
    assert!(!deliveries[0].info_refresh);
}

#[test]
fn ok_cible_restee_au_base_erreur_application_non_constatee() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "nouveau\n", &base);
    let id = request.id.clone();
    deposit_pending(&roots, &request);
    // Accusé ok mais la cible n'a pas bougé (application non constatée).
    write_ack(
        &roots,
        &id,
        &serde_json::json!({
            "schema": 1, "type": "eve_file_write_result", "id": id,
            "status": "ok",
            "new_sha256": sha256_hex(b"nouveau\n"),
            "backup_name": "TOOLS.md.bak-20260115-103106",
        }),
    );
    let deliveries = collect_write_acks(&roots);
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].frame["status"], "error");
    assert!(
        deliveries[0].frame["error"]
            .as_str()
            .unwrap()
            .contains("application non constatée"),
        "error={}",
        deliveries[0].frame["error"]
    );
    assert!(!deliveries[0].info_refresh);
}

#[test]
fn ok_cible_troisieme_valeur_relai_ok() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "nouveau\n", &base);
    let id = request.id.clone();
    deposit_pending(&roots, &request);
    // L'agent a appliqué, puis le fichier a encore avancé avant le tick.
    fs::write(&tools_path, "avancé après application\n").unwrap();
    write_ack(
        &roots,
        &id,
        &serde_json::json!({
            "schema": 1, "type": "eve_file_write_result", "id": id,
            "status": "ok",
            "new_sha256": sha256_hex(b"nouveau\n"),
            "backup_name": "TOOLS.md.bak-20260115-103106",
        }),
    );
    let deliveries = collect_write_acks(&roots);
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].frame["status"], "ok");
    assert!(deliveries[0].info_refresh);
}

#[test]
fn accuse_malforme_non_supprimable_signale_une_fois() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "nouveau\n", &base);
    let id = request.id.clone();
    deposit_pending(&roots, &request);
    // <uuid>.json est un répertoire : malformé et remove_file échoue.
    let ack_dir = roots
        .write_queue_dir
        .join("results")
        .join(format!("{id}.json"));
    fs::create_dir_all(&ack_dir).unwrap();
    let mut collector = AckCollector::new();
    let deliveries = collector.collect(&roots, fixed_now());
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].frame["status"], "error");
    // Envoi simulé réussi + nettoyage tenté : le répertoire survit.
    collector.cleanup(&deliveries[0].cleanup_paths);
    assert!(ack_dir.is_dir());
    // Pas de re-signalement chaque seconde tant qu'il ne change pas.
    assert!(collector.collect(&roots, fixed_now()).is_empty());
    assert!(collector.collect(&roots, fixed_now()).is_empty());
    // S'il change (remplacé par un vrai accusé), re-signalé.
    fs::remove_dir(&ack_dir).unwrap();
    write_ack(
        &roots,
        &id,
        &serde_json::json!({
            "schema": 1, "type": "eve_file_write_result", "id": id,
            "status": "error", "error": "échec réel",
        }),
    );
    // La demande a été nettoyée au premier cleanup (meta/content
    // supprimés) : le nouvel accusé est orphelin → quarantaine,
    // donc toujours aucune livraison, mais pas de boucle non plus.
    assert!(collector.collect(&roots, fixed_now()).is_empty());
    assert!(roots
        .write_queue_dir
        .join("results-quarantine")
        .join(format!("{id}.json"))
        .exists());
}
