use super::*;
use std::fs;

#[test]
fn dossier_file_symlink_depot_refuse() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let victim = roots.home.join("victime-dir");
    fs::create_dir_all(&victim).unwrap();
    std::os::unix::fs::symlink(&victim, &roots.write_queue_dir).unwrap();
    let base = sha256_hex(b"initial\n");
    let (resp, wrote) =
        handle_eve_file_write(&roots, &req("tools", "nouveau\n", &base), fixed_now());
    assert_eq!(resp["status"], "error");
    assert!(!wrote);
    assert!(
        fs::read_dir(&victim).unwrap().next().is_none(),
        "dépôt au travers du symlink interdit"
    );
    assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
    // La collecte refuse aussi de travailler au travers du lien.
    let orphan_id = uuid::Uuid::new_v4().to_string();
    let victim_results = victim.join("results");
    fs::create_dir_all(&victim_results).unwrap();
    fs::write(victim_results.join(format!("{orphan_id}.json")), "{}").unwrap();
    assert!(collect_write_acks(&roots).is_empty());
    assert!(
        victim_results.join(format!("{orphan_id}.json")).exists(),
        "collecte au travers du symlink interdite"
    );
}

#[test]
fn depot_incomplet_age_wake_reemis_une_fois() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "nouveau\n", &base);
    deposit_pending(&roots, &request);
    let wake_path = roots.write_queue_dir.join("wake.jsonl");
    let wake_lines = |roots: &Roots| {
        fs::read_to_string(roots.write_queue_dir.join("wake.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .count()
    };
    assert_eq!(wake_lines(&roots), 1);
    let mut collector = AckCollector::new();
    let now = chrono::Local::now();
    // Meta jeune (< 60 s) : pas de ré-émission.
    assert!(collector.collect(&roots, now).is_empty());
    assert_eq!(wake_lines(&roots), 1);
    // Meta âgée > 60 s sans accusé : wake ré-émis une fois.
    let aged = now + chrono::Duration::seconds(120);
    assert!(collector.collect(&roots, aged).is_empty());
    assert_eq!(wake_lines(&roots), 2);
    let _ = wake_path;
    // Une fois par id et par processus.
    let later = now + chrono::Duration::seconds(600);
    assert!(collector.collect(&roots, later).is_empty());
    assert_eq!(wake_lines(&roots), 2);
}

#[test]
fn meta_avec_accuse_pas_de_reemission_wake() {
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
            "status": "error", "error": "échec simulé",
        }),
    );
    let mut collector = AckCollector::new();
    let aged = chrono::Local::now() + chrono::Duration::seconds(120);
    let deliveries = collector.collect(&roots, aged);
    assert_eq!(deliveries.len(), 1);
    let wake = fs::read_to_string(roots.write_queue_dir.join("wake.jsonl")).unwrap();
    assert_eq!(
        wake.lines().filter(|l| !l.trim().is_empty()).count(),
        1,
        "pas de ré-émission quand un accusé attend"
    );
}

#[test]
fn content_orphelin_age_supprime_jeune_conserve() {
    let (_dir, roots) = temp_roots();
    fs::create_dir_all(&roots.write_queue_dir).unwrap();
    let orphan = roots
        .write_queue_dir
        .join(format!("{}.content", uuid::Uuid::new_v4()));
    fs::write(&orphan, "orphelin\n").unwrap();
    let mut collector = AckCollector::new();
    let now = chrono::Local::now();
    assert!(collector.collect(&roots, now).is_empty());
    assert!(orphan.exists(), "content jeune conservé");
    let aged = now + chrono::Duration::seconds(120);
    assert!(collector.collect(&roots, aged).is_empty());
    assert!(!orphan.exists(), "content orphelin âgé supprimé");
}

#[test]
fn backup_name_strict_et_mtime_illisible_repli() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    for bad in [
        "../TOOLS.md.bak-20260115-103106",
        "TOOLS.md-sans-bak",
        "TOOLS.md.bak-20260115-103106\u{7}",
        "dossier/TOOLS.md.bak-20260115-103106",
    ] {
        let request = req("tools", "nouveau\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        fs::write(&tools_path, "nouveau\n").unwrap();
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "ok",
                "new_sha256": sha256_hex(b"nouveau\n"),
                "backup_name": bad,
            }),
        );
        let deliveries = collect_write_acks(&roots);
        assert_eq!(deliveries.len(), 1, "bad={bad:?}");
        assert_eq!(
            deliveries[0].frame["status"], "error",
            "bad={bad:?} doit être rejeté, pas tronqué"
        );
        cleanup_ack_files(&deliveries[0].cleanup_paths);
        fs::write(&tools_path, "initial\n").unwrap();
    }
    // mtime illisible : repli sur le mtime réel de la cible.
    let request = req("tools", "nouveau\n", &base);
    let id = request.id.clone();
    deposit_pending(&roots, &request);
    fs::write(&tools_path, "nouveau\n").unwrap();
    write_ack(
        &roots,
        &id,
        &serde_json::json!({
            "schema": 1, "type": "eve_file_write_result", "id": id,
            "status": "ok",
            "new_sha256": sha256_hex(b"nouveau\n"),
            "mtime": "pas une date",
            "backup_name": "TOOLS.md.bak-20260115-103106",
        }),
    );
    let deliveries = collect_write_acks(&roots);
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].frame["status"], "ok");
    let mtime = deliveries[0].frame["mtime"].as_str().unwrap();
    assert_ne!(mtime, "pas une date");
    assert!(
        chrono::DateTime::parse_from_rfc3339(mtime).is_ok(),
        "mtime={mtime}"
    );
}

#[test]
fn uuid_canonique_noms_et_id_final_original() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let mut request = req("tools", "nouveau\n", &base);
    let canonical = uuid::Uuid::new_v4().to_string();
    request.id = canonical.to_uppercase();
    let (resp, _) = handle_eve_file_write(&roots, &request, fixed_now());
    assert_eq!(resp["status"], "pending");
    // La réponse pending garde l'id tel qu'envoyé (corrélation serveur).
    assert_eq!(resp["id"], canonical.to_uppercase());
    // Noms de fichiers canoniques (minuscules).
    assert!(roots
        .write_queue_dir
        .join(format!("{canonical}.content"))
        .exists());
    assert!(roots
        .write_queue_dir
        .join(format!("{canonical}.json"))
        .exists());
    let meta = queue_meta(&roots, &canonical);
    assert_eq!(meta["id"], canonical);
    assert_eq!(meta["request_id"], canonical.to_uppercase());
    // Accusé canonique → trame finale avec l'id d'origine.
    fs::write(&tools_path, "nouveau\n").unwrap();
    write_ack(
        &roots,
        &canonical,
        &serde_json::json!({
            "schema": 1, "type": "eve_file_write_result", "id": canonical,
            "status": "ok",
            "new_sha256": sha256_hex(b"nouveau\n"),
            "backup_name": "TOOLS.md.bak-20260115-103106",
        }),
    );
    let deliveries = collect_write_acks(&roots);
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].frame["status"], "ok");
    assert_eq!(deliveries[0].frame["id"], canonical.to_uppercase());
}

#[test]
fn scan_1024_entrees_non_json_borne_et_valide_livre() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "nouveau\n", &base);
    let id = request.id.clone();
    deposit_pending(&roots, &request);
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
    // 1100 fichiers non-json âgés dans results/ : le scan compte
    // les entrées scannées (plafond 1024), met les non-json âgés
    // en quarantaine, et l'accusé valide finit livré.
    let results = roots.write_queue_dir.join("results");
    for i in 0..1100 {
        fs::write(results.join(format!("temp-{i:04}.tmp")), "x").unwrap();
    }
    let mut collector = AckCollector::new();
    let aged = chrono::Local::now() + chrono::Duration::seconds(120);
    let count_tmp = || {
        fs::read_dir(&results)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".tmp")
            })
            .count()
    };
    // La borne de 1024 entrées scannées par passe rend le nombre
    // de passes dépendant de l'ordre de `read_dir` (propre au
    // filesystem) : si l'accusé valide est dans la première
    // fenêtre, il est livré dès la première passe alors que
    // 1100 - 1023 = 77 fichiers .tmp restent hors fenêtre.
    // Comme le daemon, on nettoie après livraison et on
    // continue les passes jusqu'à drainage complet, au lieu de
    // s'arrêter à la livraison.
    let mut delivered = Vec::new();
    for _pass in 0..5 {
        let batch = collector.collect(&roots, aged);
        for delivery in &batch {
            collector.cleanup(&delivery.cleanup_paths);
        }
        delivered.extend(batch);
        if !delivered.is_empty() && count_tmp() == 0 {
            break;
        }
    }
    assert_eq!(delivered.len(), 1, "accusé valide jamais livré");
    assert_eq!(delivered[0].frame["status"], "ok");
    // Tous les non-json âgés ont été quarantinés (plafond 256
    // appliqué : les plus anciens purgés au fil de l'eau).
    assert_eq!(count_tmp(), 0);
    let quarantined = fs::read_dir(roots.write_queue_dir.join("results-quarantine"))
        .unwrap()
        .count();
    assert!(quarantined <= 256, "quarantaine non bornée: {quarantined}");
}

#[test]
fn fichier_non_json_jeune_non_touche_age_quarantaine() {
    let (_dir, roots) = temp_roots();
    let results = roots.write_queue_dir.join("results");
    fs::create_dir_all(&results).unwrap();
    // Fichier temporaire d'un dépôt d'accusé de l'agent en cours.
    let tmp = results.join(".ack-en-cours.tmp");
    fs::write(&tmp, "partiel").unwrap();
    let mut collector = AckCollector::new();
    let now = chrono::Local::now();
    assert!(collector.collect(&roots, now).is_empty());
    assert!(tmp.exists(), "fichier jeune touché par la collecte");
    let aged = now + chrono::Duration::seconds(120);
    assert!(collector.collect(&roots, aged).is_empty());
    assert!(!tmp.exists(), "fichier âgé non quarantiné");
    assert!(roots
        .write_queue_dir
        .join("results-quarantine")
        .join(".ack-en-cours.tmp")
        .exists());
}

#[test]
fn quarantaine_plafond_256_purge_plus_anciens() {
    let (_dir, roots) = temp_roots();
    let quarantine = roots.write_queue_dir.join("results-quarantine");
    fs::create_dir_all(&quarantine).unwrap();
    for i in 0..260 {
        fs::write(quarantine.join(format!("q{i:03}.json")), "x").unwrap();
    }
    // Un orphelin de plus déclenche la purge des plus anciens.
    let id = uuid::Uuid::new_v4().to_string();
    write_ack(
        &roots,
        &id,
        &serde_json::json!({
            "schema": 1, "type": "eve_file_write_result", "id": id,
            "status": "error", "error": "orphelin",
        }),
    );
    assert!(collect_write_acks(&roots).is_empty());
    let names: Vec<String> = fs::read_dir(&quarantine)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 256, "plafond quarantaine non appliqué");
    assert!(
        !names.contains(&"q000.json".to_string()),
        "plus ancien non purgé"
    );
    assert!(
        names.contains(&format!("{id}.json")),
        "nouvel orphelin absent"
    );
}

#[test]
fn quarantaine_collision_suffixe() {
    let (_dir, roots) = temp_roots();
    let id = uuid::Uuid::new_v4().to_string();
    let quarantine = roots.write_queue_dir.join("results-quarantine");
    fs::create_dir_all(&quarantine).unwrap();
    fs::write(quarantine.join(format!("{id}.json")), "ancien").unwrap();
    write_ack(
        &roots,
        &id,
        &serde_json::json!({
            "schema": 1, "type": "eve_file_write_result", "id": id,
            "status": "error", "error": "orphelin",
        }),
    );
    assert!(collect_write_acks(&roots).is_empty());
    assert_eq!(
        fs::read_to_string(quarantine.join(format!("{id}.json"))).unwrap(),
        "ancien",
        "collision écrasée"
    );
    assert!(quarantine.join(format!("{id}.json-1")).exists());
}

#[test]
fn nom_non_utf8_quarantaine() {
    use std::os::unix::ffi::OsStrExt as _;
    let (_dir, roots) = temp_roots();
    let results = roots.write_queue_dir.join("results");
    fs::create_dir_all(&results).unwrap();
    let name = std::ffi::OsStr::from_bytes(b"bad-\xff.json");
    fs::write(results.join(name), "{}").unwrap();
    assert!(collect_write_acks(&roots).is_empty());
    assert!(!results.join(name).exists());
    assert!(roots
        .write_queue_dir
        .join("results-quarantine")
        .join(name)
        .exists());
    assert!(collect_write_acks(&roots).is_empty());
}

#[test]
fn quarantaine_impossible_memoiree_sans_boucle() {
    use std::os::unix::ffi::OsStrExt as _;
    let (_dir, roots) = temp_roots();
    // Quarantaine impossible : le chemin est un fichier régulier.
    fs::create_dir_all(&roots.write_queue_dir).unwrap();
    fs::write(
        roots.write_queue_dir.join("results-quarantine"),
        "pas un dossier",
    )
    .unwrap();
    // Orphelin non supprimable par remove_file : un répertoire.
    let results = roots.write_queue_dir.join("results");
    fs::create_dir_all(&results).unwrap();
    let name = std::ffi::OsStr::from_bytes(b"orphelin-\xff.json");
    fs::create_dir_all(results.join(name)).unwrap();
    let mut collector = AckCollector::new();
    assert!(collector.collect(&roots, fixed_now()).is_empty());
    assert!(results.join(name).is_dir(), "orphelin déplacé à tort");
    // Échec mémorisé : passes suivantes silencieuses, sans boucle.
    assert!(collector.collect(&roots, fixed_now()).is_empty());
    assert!(collector.collect(&roots, fixed_now()).is_empty());
    assert!(results.join(name).is_dir());
}

#[test]
fn accuse_symlink_refuse_sans_traverser() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "nouveau\n", &base);
    let id = request.id.clone();
    deposit_pending(&roots, &request);
    let victim = roots.home.join("victime-ack.json");
    fs::write(
        &victim,
        serde_json::json!({
            "schema": 1, "type": "eve_file_write_result", "id": id,
            "status": "ok",
            "new_sha256": sha256_hex(b"nouveau\n"),
            "backup_name": "TOOLS.md.bak-20260115-103106",
        })
        .to_string(),
    )
    .unwrap();
    fs::write(&tools_path, "nouveau\n").unwrap();
    let results = roots.write_queue_dir.join("results");
    fs::create_dir_all(&results).unwrap();
    std::os::unix::fs::symlink(&victim, results.join(format!("{id}.json"))).unwrap();
    let deliveries = collect_write_acks(&roots);
    assert_eq!(deliveries.len(), 1);
    assert_eq!(
        deliveries[0].frame["status"], "error",
        "accusé symlink relayé à tort"
    );
    assert!(!deliveries[0].info_refresh);
}

#[test]
fn accuse_fifo_refuse_sans_blocage() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "nouveau\n", &base);
    let id = request.id.clone();
    deposit_pending(&roots, &request);
    let results = roots.write_queue_dir.join("results");
    fs::create_dir_all(&results).unwrap();
    let fifo = results.join(format!("{id}.json"));
    let c_path = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: c_path NUL-terminé, vivant pendant l'appel ; retour vérifié.
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
    // Si la lecture bloquait sur le FIFO, ce test ne terminerait pas.
    let deliveries = collect_write_acks(&roots);
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].frame["status"], "error");
    cleanup_ack_files(&deliveries[0].cleanup_paths);
    assert!(!fifo.exists());
}

#[test]
fn content_symlink_refuse() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "nouveau\n", &base);
    let id = request.id.clone();
    deposit_pending(&roots, &request);
    let content_path = roots.write_queue_dir.join(format!("{id}.content"));
    let victim = roots.home.join("victime-content");
    fs::write(&victim, "nouveau\n").unwrap();
    fs::remove_file(&content_path).unwrap();
    std::os::unix::fs::symlink(&victim, &content_path).unwrap();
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
fn wake_fifo_depot_refuse_sans_blocage() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    fs::create_dir_all(&roots.write_queue_dir).unwrap();
    let fifo = roots.write_queue_dir.join("wake.jsonl");
    let c_path = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: c_path NUL-terminé, vivant pendant l'appel ; retour vérifié.
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "nouveau\n", &base);
    let (resp, wrote) = handle_eve_file_write(&roots, &request, fixed_now());
    assert_eq!(resp["status"], "error");
    assert!(!wrote);
    assert!(!roots
        .write_queue_dir
        .join(format!("{}.content", request.id))
        .exists());
    assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
}

#[test]
fn dossier_preexistant_resserre_0700() {
    use std::os::unix::fs::PermissionsExt as _;
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    fs::create_dir_all(&roots.write_queue_dir).unwrap();
    fs::set_permissions(&roots.write_queue_dir, fs::Permissions::from_mode(0o755)).unwrap();
    let base = sha256_hex(b"initial\n");
    deposit_pending(&roots, &req("tools", "nouveau\n", &base));
    let mode = fs::metadata(&roots.write_queue_dir)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o700, "dossier préexistant non resserré");
}

#[test]
fn wake_reemission_echec_backoff_empreinte() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "nouveau\n", &base);
    let id = request.id.clone();
    deposit_pending(&roots, &request);
    // Wake devient impossible : wake.jsonl remplacé par un dossier.
    let wake_path = roots.write_queue_dir.join("wake.jsonl");
    fs::remove_file(&wake_path).unwrap();
    fs::create_dir_all(&wake_path).unwrap();
    let mut collector = AckCollector::new();
    let aged = chrono::Local::now() + chrono::Duration::seconds(120);
    assert!(collector.collect(&roots, aged).is_empty());
    // Wake réparé, mais empreinte meta inchangée : pas de retry.
    fs::remove_dir(&wake_path).unwrap();
    assert!(collector.collect(&roots, aged).is_empty());
    assert!(!wake_path.exists(), "ré-émission malgré le backoff");
    // Meta modifiée (mtime/taille) : retry autorisé, wake ré-émis.
    let meta_path = roots.write_queue_dir.join(format!("{id}.json"));
    let meta_text = fs::read_to_string(&meta_path).unwrap();
    fs::write(&meta_path, format!("{meta_text}\n")).unwrap();
    assert!(collector.collect(&roots, aged).is_empty());
    let wake = fs::read_to_string(&wake_path).unwrap();
    assert_eq!(wake.lines().filter(|l| !l.trim().is_empty()).count(), 1);
}

#[test]
fn repair_candidats_non_affames_par_non_candidats() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    deposit_pending(&roots, &req("tools", "nouveau\n", &base));
    for i in 0..1100 {
        fs::write(
            roots.write_queue_dir.join(format!("divers-{i:04}.txt")),
            "x",
        )
        .unwrap();
    }
    let mut collector = AckCollector::new();
    let aged = chrono::Local::now() + chrono::Duration::seconds(120);
    assert!(collector.collect(&roots, aged).is_empty());
    let wake = fs::read_to_string(roots.write_queue_dir.join("wake.jsonl")).unwrap();
    assert_eq!(
        wake.lines().filter(|l| !l.trim().is_empty()).count(),
        2,
        "meta affamée par les non-candidats"
    );
}

#[test]
fn depot_legacy_id_non_canonique_repli() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    // Dépôt legacy (ancien code) : noms et id en majuscules.
    let canonical = uuid::Uuid::new_v4().to_string();
    let legacy = canonical.to_uppercase();
    fs::create_dir_all(&roots.write_queue_dir).unwrap();
    fs::write(
        roots.write_queue_dir.join(format!("{legacy}.content")),
        "nouveau\n",
    )
    .unwrap();
    fs::write(
        roots.write_queue_dir.join(format!("{legacy}.json")),
        serde_json::json!({
            "schema": 1,
            "id": legacy,
            "path_key": "tools",
            "base_sha256": base,
            "content_sha256": sha256_hex(b"nouveau\n"),
            "content_file": format!("{legacy}.content"),
            "bytes": "nouveau\n".len(),
            "requested_at": "2026-01-15T10:31:05+01:00",
        })
        .to_string(),
    )
    .unwrap();
    fs::write(&tools_path, "nouveau\n").unwrap();
    write_ack(
        &roots,
        &legacy,
        &serde_json::json!({
            "schema": 1, "type": "eve_file_write_result", "id": legacy,
            "status": "ok",
            "new_sha256": sha256_hex(b"nouveau\n"),
            "backup_name": "TOOLS.md.bak-20260115-103106",
        }),
    );
    let deliveries = collect_write_acks(&roots);
    assert_eq!(deliveries.len(), 1, "dépôt legacy non retrouvé");
    assert_eq!(deliveries[0].frame["status"], "ok");
    assert_eq!(deliveries[0].frame["id"], legacy);
    cleanup_ack_files(&deliveries[0].cleanup_paths);
    assert!(!roots
        .write_queue_dir
        .join(format!("{legacy}.json"))
        .exists());
}
