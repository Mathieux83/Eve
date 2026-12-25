use super::*;
use std::fs;

#[test]
fn sha256_vecteur_connu() {
    // Vecteur FIPS 180-4 : sha256("abc").
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn allowlist_path_key_refuse_inconnu() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "contenu initial\n");
    let base = sha256_hex(b"contenu initial\n");
    for bad in ["token", "../TOOLS.md", "tools2", "", "TOOLS"] {
        let (resp, wrote) =
            handle_eve_file_write(&roots, &req(bad, "nouveau\n", &base), fixed_now());
        assert_eq!(resp["status"], "error", "path_key={bad:?}");
        assert!(!wrote);
        assert_eq!(
            fs::read_to_string(&tools_path).unwrap(),
            "contenu initial\n"
        );
    }
    // id non-UUID refusé aussi, sans écriture.
    let mut bad_id = req("tools", "nouveau\n", &base);
    bad_id.id = "pas-un-uuid".to_string();
    let (resp, wrote) = handle_eve_file_write(&roots, &bad_id, fixed_now());
    assert_eq!(resp["status"], "error");
    assert!(!wrote);
    assert_eq!(
        fs::read_to_string(&tools_path).unwrap(),
        "contenu initial\n"
    );
}

#[test]
fn ecriture_conflit_sha() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "version VM\n");
    let stale_base = sha256_hex(b"ancienne version\n");
    let (resp, wrote) = handle_eve_file_write(
        &roots,
        &req("tools", "version app\n", &stale_base),
        fixed_now(),
    );
    assert_eq!(resp["status"], "conflict");
    assert_eq!(resp["current_content"], "version VM\n");
    assert_eq!(resp["current_sha256"], sha256_hex(b"version VM\n"));
    assert!(!wrote);
    assert_no_queue(&roots);
    assert_eq!(fs::read_to_string(&tools_path).unwrap(), "version VM\n");
    // Aucun backup créé lors d'un conflit.
    let baks: Vec<_> = fs::read_dir(roots.home.clone())
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".bak-")
        })
        .collect();
    assert!(baks.is_empty());
}

#[test]
fn ecriture_refus_vide_et_trop_gros() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let (resp, wrote) =
        handle_eve_file_write(&roots, &req("tools", "  \n\t\n", &base), fixed_now());
    assert_eq!(resp["status"], "error");
    assert!(!wrote);
    let gros = "a".repeat(MAX_CONTENT_BYTES + 1);
    let (resp, wrote) = handle_eve_file_write(&roots, &req("tools", &gros, &base), fixed_now());
    assert_eq!(resp["status"], "error");
    assert!(!wrote);
    assert_no_queue(&roots);
    assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
}

#[test]
fn journal_casse_avant_depot_creation_refusee() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    assert!(!tools_path.exists());
    // Création d'un fichier absent, journal cassé entre la
    // lecture initiale et le dépôt : refus, aucun dépôt en file.
    let journal_path = roots.journal_path.clone();
    let hook = move || {
        let _ = fs::remove_file(&journal_path);
        fs::create_dir_all(&journal_path).unwrap();
    };
    let (resp, wrote) = handle_eve_file_write_with_hook(
        &roots,
        &req("tools", "créé\n", &sha256_hex(b"")),
        fixed_now(),
        &hook,
    );
    assert_eq!(resp["status"], "error");
    assert!(!wrote);
    assert!(!tools_path.exists(), "aucune création côté bridge");
    assert!(backup_names(&roots).is_empty(), "aucun backup côté bridge");
    assert_no_queue(&roots);
}

#[test]
fn depot_file_pending_wake_sans_backup_ni_journal_application() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "ancien contenu\n");
    let base = sha256_hex(b"ancien contenu\n");
    let request = req("tools", "nouveau contenu\n", &base);
    let id = request.id.clone();
    let (resp, info_refresh) = handle_eve_file_write(&roots, &request, fixed_now());
    assert_eq!(resp["status"], "pending");
    assert!(!info_refresh);
    assert!(
        resp["queued_at"]
            .as_str()
            .unwrap()
            .starts_with("2026-01-15T10:31:05"),
        "queued_at={}",
        resp["queued_at"]
    );
    // Cible inchangée, aucun backup ni temporaire côté bridge.
    assert_eq!(fs::read_to_string(&tools_path).unwrap(), "ancien contenu\n");
    assert!(backup_names(&roots).is_empty());
    for e in fs::read_dir(roots.home.clone()).unwrap() {
        let name = e.unwrap().file_name().to_string_lossy().into_owned();
        assert!(!name.contains(".tmp-"), "résidu temporaire: {name}");
    }
    // Dépôt en file : contenu exact + métadonnées du contrat.
    let content_path = roots.write_queue_dir.join(format!("{id}.content"));
    assert_eq!(
        fs::read_to_string(&content_path).unwrap(),
        "nouveau contenu\n"
    );
    let meta = queue_meta(&roots, &id);
    assert_eq!(meta["schema"], 1);
    assert_eq!(meta["id"], id);
    assert_eq!(meta["path_key"], "tools");
    assert_eq!(meta["base_sha256"], base);
    assert_eq!(meta["content_sha256"], sha256_hex(b"nouveau contenu\n"));
    assert_eq!(meta["content_file"], format!("{id}.content"));
    assert_eq!(meta["bytes"], "nouveau contenu\n".len());
    assert!(meta["requested_at"]
        .as_str()
        .unwrap()
        .starts_with("2026-01-15T10:31:05"));
    // Wake : une ligne eve_write_request.
    let wake = fs::read_to_string(roots.write_queue_dir.join("wake.jsonl")).unwrap();
    let wake_lines: Vec<&str> = wake.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(wake_lines.len(), 1);
    let wake_entry: serde_json::Value = serde_json::from_str(wake_lines[0]).unwrap();
    assert_eq!(wake_entry["type"], "eve_write_request");
    assert_eq!(wake_entry["id"], id);
    assert_eq!(wake_entry["path_key"], "tools");
    assert!(wake_entry["ts"].as_str().is_some());
    // Journal : ouvrable (validé) mais aucune ligne d'application.
    let journal = fs::read_to_string(&roots.journal_path).unwrap_or_default();
    assert!(journal.trim().is_empty(), "journal={journal:?}");
}

#[test]
fn eve_info_schema_complet() {
    let (_dir, mut roots) = temp_roots();
    roots.os_release_path = roots.home.join("os-release");
    roots.hostname_path = roots.home.join("hostname");
    roots.timezone_path = roots.home.join("timezone");
    write_file(
        &roots.os_release_path,
        "PRETTY_NAME=\"TestOS 1.0\"\nNAME=\"TestOS\"\n",
    );
    write_file(&roots.hostname_path, "vm-test\n");
    write_file(&roots.timezone_path, "Europe/Berlin\n");
    write_file(
        &roots.config_path(ConfigKey::Identity),
        "# IDENTITY\n\n- **Name:** Nova\n",
    );
    write_file(&roots.config_path(ConfigKey::Agents), "abc");
    for key in ConfigKey::all() {
        let p = roots.config_path(key);
        if !p.exists() {
            write_file(&p, &format!("contenu {}\n", key.file_name()));
        }
    }
    write_file(
        &roots.settings_path,
        r#"{"model":"Example Model 1.0","timezone":"Europe/Berlin","proactivity":"Réponses courtes."}"#,
    );
    write_file(
        &roots.skills_dir.join("skill-exemple").join("SKILL.md"),
        "---\nname: skill-exemple\ndescription: 'Exemple de skill.'\n---\n# Skill exemple\n",
    );
    let tools = vec![ToolInfo {
        name: "rustc".to_string(),
        version: "rustc 1.85.0".to_string(),
    }];
    let info = generate_eve_info(&roots, &tools, fixed_now());
    assert_eq!(info["schema"], 1);
    assert!(info["generated_at"]
        .as_str()
        .unwrap()
        .starts_with("2026-01-15T10:31:05"));
    assert_eq!(info["settings"]["agent_name"], "Nova");
    assert_eq!(info["settings"]["model"], "Example Model 1.0");
    assert_eq!(info["settings"]["timezone"], "Europe/Berlin");
    assert_eq!(info["settings"]["proactivity"], "Réponses courtes.");
    assert_eq!(info["settings"]["hostname"], "vm-test");
    assert_eq!(info["settings"]["os"], "TestOS 1.0");
    let files = info["config_files"].as_array().unwrap();
    assert_eq!(files.len(), 7);
    let agents = files.iter().find(|f| f["key"] == "agents").unwrap();
    assert_eq!(agents["name"], "AGENTS.md");
    assert_eq!(agents["path"], "~/AGENTS.md");
    assert_eq!(agents["size_bytes"], 3);
    // sha256("abc"), vecteur indépendant.
    assert_eq!(
        agents["sha256"],
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(agents["content"], "abc");
    assert!(agents["mtime"].as_str().is_some());
    assert_eq!(info["skills"][0]["name"], "skill-exemple");
    assert_eq!(info["skills"][0]["description"], "Exemple de skill.");
    assert_eq!(info["skills"][0]["dir"], "skill-exemple");
    assert_eq!(info["tools"][0]["name"], "rustc");
    assert_eq!(info["tools"][0]["version"], "rustc 1.85.0");

    // Replis sans eve-settings.json : model null, timezone fichier,
    // proactivity depuis PROACTIVE_PREFERENCES.md.
    fs::remove_file(&roots.settings_path).unwrap();
    write_file(
        &roots.config_path(ConfigKey::Proactive),
        "# Préférences\n\nMessages légers.\nPoints aux échéances.\n",
    );
    let info2 = generate_eve_info(&roots, &[], fixed_now());
    assert!(info2["settings"]["model"].is_null());
    assert_eq!(info2["settings"]["timezone"], "Europe/Berlin");
    let pro = info2["settings"]["proactivity"].as_str().unwrap();
    assert!(pro.contains("Messages légers."));
    assert!(pro.chars().count() <= 280);
}

#[test]
fn parse_frontmatter_skill() {
    let (name, desc) = parse_skill_frontmatter(
        "---\nname: autre-skill\ndescription: \"Autre exemple.\"\nlicense: MIT\n---\n# x\n",
        "dossier",
    );
    assert_eq!(name, "autre-skill");
    assert_eq!(desc, "Autre exemple.");
    // Sans frontmatter : repli dossier, description vide.
    let (name, desc) = parse_skill_frontmatter("# Titre\ntexte\n", "mon-skill");
    assert_eq!(name, "mon-skill");
    assert_eq!(desc, "");
    // Frontmatter sans description.
    let (name, desc) = parse_skill_frontmatter("---\nname: solo\n---\n", "dossier");
    assert_eq!(name, "solo");
    assert_eq!(desc, "");
    // Description longue tronquée à 240 caractères.
    let long = format!("---\nname: x\ndescription: {}\n---\n", "d".repeat(400));
    let (_n, desc) = parse_skill_frontmatter(&long, "dossier");
    assert_eq!(desc.chars().count(), 240);
}

#[test]
fn probe_outils_version() {
    assert_eq!(
        first_version_line("rustc 1.85.0 (abc)\nextra\n"),
        Some("rustc 1.85.0 (abc)".to_string())
    );
    assert_eq!(first_version_line("\n\n"), None);
    assert_eq!(first_version_line(""), None);
    let probe = |cmd: &str| -> Option<String> {
        match cmd {
            "rustc" => Some("rustc 1.85.0".to_string()),
            "git" => Some("git version 2.55.0".to_string()),
            _ => None,
        }
    };
    let tools = probe_tools_with(&probe);
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0].name, "rustc");
    assert_eq!(tools[1].name, "git");
    assert_eq!(tools[1].version, "git version 2.55.0");
    // Cache : second appel sans re-sonde.
    let mut cache = ToolCache::new();
    let first = cache.get_or_probe(&probe);
    assert_eq!(first.len(), 2);
    let boom = |_cmd: &str| -> Option<String> { panic!("re-sonde interdite") };
    let second = cache.get_or_probe(&boom);
    assert_eq!(second.len(), 2);
}

fn backup_names(roots: &Roots) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(roots.home.clone())
        .unwrap()
        .filter_map(|e| {
            let name = e.ok()?.file_name().to_string_lossy().into_owned();
            name.contains(".bak-").then_some(name)
        })
        .collect();
    names.sort();
    names
}

#[test]
fn journal_impossible_refuse_avant_depot() {
    let (_dir, mut roots) = temp_roots();
    // Journal impossible : le chemin du journal est un dossier.
    roots.journal_path = roots.home.join("journal-dir");
    fs::create_dir_all(&roots.journal_path).unwrap();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let (resp, wrote) =
        handle_eve_file_write(&roots, &req("tools", "nouveau\n", &base), fixed_now());
    assert_eq!(resp["status"], "error");
    assert!(!wrote);
    assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
    assert!(backup_names(&roots).is_empty(), "aucun backup orphelin");
    assert_no_queue(&roots);
}

#[test]
fn lecture_config_plus_512ko_tronquee_sha_correct() {
    let (_dir, roots) = temp_roots();
    let mut full = vec![b'a'; MAX_CONTENT_BYTES + 100_000];
    full.extend_from_slice(b"QUEUE-MARQUEUR");
    fs::write(roots.config_path(ConfigKey::Tools), &full).unwrap();
    let info = generate_eve_info(&roots, &[], fixed_now());
    let tools = info["config_files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["key"] == "tools")
        .unwrap()
        .clone();
    assert_eq!(tools["truncated"], true);
    assert_eq!(tools["size_bytes"], full.len());
    assert_eq!(tools["sha256"], sha256_hex(&full));
    let content = tools["content"].as_str().unwrap();
    assert!(content.len() <= MAX_CONTENT_BYTES);
    assert!(!content.contains("QUEUE-MARQUEUR"));
}

#[test]
fn skill_md_geant_lecture_bornee_64ko() {
    let (_dir, roots) = temp_roots();
    // Frontmatter dont le nom n'apparaît qu'après 64 Ko : la lecture
    // bornée ne doit pas le voir (repli sur le nom du dossier).
    let mut content = String::from("---\nx: ");
    content.push_str(&"a".repeat(70 * 1024));
    content.push_str("\nname: nom-trop-loin\ndescription: tardive\n---\n# x\n");
    write_file(
        &roots.skills_dir.join("skill-borne").join("SKILL.md"),
        &content,
    );
    let info = generate_eve_info(&roots, &[], fixed_now());
    assert_eq!(info["skills"][0]["name"], "skill-borne");
    assert_eq!(info["skills"][0]["description"], "");
}

#[test]
fn queue_symlink_content_non_traverse_id_refuse() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    // Symlink pendant pré-planté sur <id>.content : create_new
    // doit refuser sans écrire au travers ni supprimer le lien.
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "nouveau\n", &base);
    fs::create_dir_all(&roots.write_queue_dir).unwrap();
    let victim = roots.home.join("victime.txt");
    let link = roots
        .write_queue_dir
        .join(format!("{}.content", request.id));
    std::os::unix::fs::symlink(&victim, &link).unwrap();
    let (resp, wrote) = handle_eve_file_write(&roots, &request, fixed_now());
    assert_eq!(resp["status"], "error");
    assert!(!wrote);
    assert!(!victim.exists(), "écriture au travers du symlink interdite");
    assert!(
        fs::symlink_metadata(&link).is_ok(),
        "le fichier préexistant ne doit pas être nettoyé"
    );
    assert!(!roots
        .write_queue_dir
        .join(format!("{}.json", request.id))
        .exists());
    assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
}

#[test]
fn creation_fichier_absent_sha_vide_uniquement() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    // base != sha du vide → conflict, aucune création.
    let (resp, wrote) = handle_eve_file_write(
        &roots,
        &req("tools", "créé\n", &sha256_hex(b"autre\n")),
        fixed_now(),
    );
    assert_eq!(resp["status"], "conflict");
    assert!(!wrote);
    assert!(!tools_path.exists());
    assert_no_queue(&roots);
    // base == sha du vide → dépôt autorisé, création par l'agent ensuite.
    let request = req("tools", "créé\n", &sha256_hex(b""));
    let id = request.id.clone();
    let (resp, wrote) = handle_eve_file_write(&roots, &request, fixed_now());
    assert_eq!(resp["status"], "pending");
    assert!(!wrote);
    assert!(!tools_path.exists(), "le bridge ne crée pas la cible");
    assert_eq!(
        fs::read_to_string(roots.write_queue_dir.join(format!("{id}.content"))).unwrap(),
        "créé\n"
    );
}

#[test]
fn home_invalide_refuse_ecriture_et_generation() {
    let (_dir, mut roots) = temp_roots();
    roots.home = PathBuf::from("home-relatif");
    let (resp, wrote) = handle_eve_file_write(
        &roots,
        &req("tools", "nouveau\n", &sha256_hex(b"")),
        fixed_now(),
    );
    assert_eq!(resp["status"], "error");
    assert!(!wrote);
    assert_no_queue(&roots);
    // Génération dégradée : aucun contenu lu depuis un home relatif.
    let info = generate_eve_info(&roots, &[], fixed_now());
    for f in info["config_files"].as_array().unwrap() {
        assert_eq!(f["content"], "");
        assert_eq!(f["size_bytes"], 0);
    }
    assert!(info["skills"].as_array().unwrap().is_empty());
}

#[test]
fn conflit_contenu_borne_512ko() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    let external = "b".repeat(MAX_CONTENT_BYTES + 50_000);
    fs::write(&tools_path, &external).unwrap();
    let (resp, wrote) = handle_eve_file_write(
        &roots,
        &req(
            "tools",
            "version app\n",
            &sha256_hex("base périmée\n".as_bytes()),
        ),
        fixed_now(),
    );
    assert_eq!(resp["status"], "conflict");
    assert!(!wrote);
    assert_eq!(resp["current_truncated"], true);
    assert!(resp["current_content"].as_str().unwrap().len() <= MAX_CONTENT_BYTES);
    assert_eq!(resp["current_sha256"], sha256_hex(external.as_bytes()));
    assert_eq!(fs::read_to_string(&tools_path).unwrap(), external);
    assert_no_queue(&roots);
}

#[test]
fn permissions_cible_inchangees_file_restrictive() {
    use std::os::unix::fs::PermissionsExt as _;
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    fs::set_permissions(&tools_path, fs::Permissions::from_mode(0o660)).unwrap();
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "nouveau\n", &base);
    let id = request.id.clone();
    let (resp, wrote) = handle_eve_file_write(&roots, &request, fixed_now());
    assert_eq!(resp["status"], "pending");
    assert!(!wrote);
    let mode = fs::metadata(&tools_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o660, "permissions de la cible touchées");
    assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
    let dmode = fs::metadata(&roots.write_queue_dir)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(dmode, 0o700, "dossier write-queue non restrictif");
    for name in [
        format!("{id}.content"),
        format!("{id}.json"),
        "wake.jsonl".to_string(),
    ] {
        let fmode = fs::metadata(roots.write_queue_dir.join(&name))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(fmode, 0o600, "{name} non restrictif");
    }
}

#[test]
fn cache_outils_vide_non_cache() {
    let mut cache = ToolCache::new();
    let empty_probe = |_cmd: &str| -> Option<String> { None };
    assert!(cache.get_or_probe(&empty_probe).is_empty());
    // Un échec/une liste vide ne doit pas être cachée 10 min :
    // l'appel suivant re-sonde.
    let ok_probe =
        |cmd: &str| -> Option<String> { (cmd == "rustc").then(|| "rustc 1.85.0".to_string()) };
    let tools = cache.get_or_probe(&ok_probe);
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "rustc");
}

#[test]
fn noms_skills_et_agent_bornes_120() {
    let (_dir, roots) = temp_roots();
    write_file(
        &roots.config_path(ConfigKey::Identity),
        &format!("- **Name:** {}\n", "N".repeat(200)),
    );
    write_file(
        &roots.skills_dir.join("long").join("SKILL.md"),
        &format!("---\nname: {}\ndescription: d\n---\n", "s".repeat(200)),
    );
    let info = generate_eve_info(&roots, &[], fixed_now());
    assert_eq!(
        info["settings"]["agent_name"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        120
    );
    assert_eq!(
        info["skills"][0]["name"].as_str().unwrap().chars().count(),
        120
    );
}

#[test]
fn toctou_modification_entre_lecture_et_depot_conflit() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    // Modification externe simulée entre lecture initiale et dépôt.
    let hook_path = tools_path.clone();
    let hook = move || {
        fs::write(&hook_path, "modifié entre-temps\n").unwrap();
    };
    let (resp, wrote) = handle_eve_file_write_with_hook(
        &roots,
        &req("tools", "version app\n", &base),
        fixed_now(),
        &hook,
    );
    assert_eq!(resp["status"], "conflict");
    assert_eq!(resp["current_content"], "modifié entre-temps\n");
    assert!(!wrote);
    // Aucun écrasement : la modification externe survit.
    assert_eq!(
        fs::read_to_string(&tools_path).unwrap(),
        "modifié entre-temps\n"
    );
    assert!(backup_names(&roots).is_empty(), "aucun backup");
    assert_no_queue(&roots);
    // Aucune trace journal pour une écriture refusée.
    let journal = fs::read_to_string(&roots.journal_path).unwrap_or_default();
    assert!(journal.trim().is_empty());
}

#[test]
fn journal_casse_entre_lecture_et_depot_refuse() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    // Le journal devient impossible entre lecture et dépôt :
    // refus avant dépôt, cible inchangée, aucun fichier en file.
    let journal_path = roots.journal_path.clone();
    let hook = move || {
        let _ = fs::remove_file(&journal_path);
        fs::create_dir_all(&journal_path).unwrap();
    };
    let (resp, wrote) = handle_eve_file_write_with_hook(
        &roots,
        &req("tools", "nouveau\n", &base),
        fixed_now(),
        &hook,
    );
    assert_eq!(resp["status"], "error");
    assert!(!wrote);
    assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
    assert_no_queue(&roots);
}

#[test]
fn sonde_lente_ne_bloque_pas_snapshot() {
    let cache = SharedToolCache::new();
    let started = Instant::now();
    let first = cache.snapshot_or_refresh(|| {
        std::thread::sleep(Duration::from_millis(1500));
        vec![ToolInfo {
            name: "rustc".to_string(),
            version: "rustc 1.85.0".to_string(),
        }]
    });
    let elapsed = started.elapsed();
    assert!(
        first.is_empty(),
        "snapshot initial vide servi tout de suite"
    );
    assert!(
        elapsed < Duration::from_millis(300),
        "snapshot bloqué {elapsed:?} sur la sonde lente"
    );
    // Le fond finit par publier ; le snapshot suit sans blocage.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let tools = cache.snapshot();
        if tools.len() == 1 {
            assert_eq!(tools[0].name, "rustc");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "rafraîchissement fond jamais publié"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    // Cache frais : pas de re-sonde.
    let tools = cache.snapshot_or_refresh(|| panic!("re-sonde interdite"));
    assert_eq!(tools.len(), 1);
}

#[test]
fn sonde_en_echec_reessaie_au_tick_suivant() {
    let cache = SharedToolCache::new();
    let _ = cache.snapshot_or_refresh(|| panic!("sonde en panne"));
    // Laisser l'échec se terminer, puis réessayer : doit re-sonder.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let tools = cache.snapshot_or_refresh(|| {
            vec![ToolInfo {
                name: "git".to_string(),
                version: "git version 2.55.0".to_string(),
            }]
        });
        if tools.len() == 1 {
            break;
        }
        assert!(Instant::now() < deadline, "aucun réessai après échec");
        std::thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(cache.snapshot()[0].name, "git");
}

#[test]
fn trame_ws_trop_grosse_refusee_sans_deserialiser() {
    let id = uuid::Uuid::new_v4().to_string();
    let big = serde_json::json!({
        "type": "eve_file_write",
        "id": id,
        "path_key": "tools",
        "content": "x".repeat(MAX_WS_FRAME_BYTES),
        "base_sha256": sha256_hex(b""),
    })
    .to_string();
    assert!(big.len() > MAX_WS_FRAME_BYTES);
    let err = oversized_eve_file_write_error(&big).expect("refus attendu");
    assert_eq!(err["status"], "error");
    assert_eq!(err["id"], id);
    // Trame normale : pas de refus.
    let small = serde_json::json!({"type": "eve_file_write", "id": id}).to_string();
    assert!(oversized_eve_file_write_error(&small).is_none());
    // Grosse trame d'un autre type : hors périmètre de la borne.
    let chat =
        serde_json::json!({"type": "msg", "text": "x".repeat(MAX_WS_FRAME_BYTES)}).to_string();
    assert!(oversized_eve_file_write_error(&chat).is_none());
}

#[test]
fn trame_pire_cas_512kio_controles_acceptee_et_traitee() {
    // Pire cas légal (spec F3a) : contenu de 512 Kio composé de
    // caractères de contrôle, échappés \uXXXX (6 octets chacun)
    // par serde_json → trame ≈ 3 145 868 octets, au-delà de
    // l'ancienne borne de 1 Mio mais sous la borne serveur 4 Mio.
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "contenu initial\n");
    let base = sha256_hex(b"contenu initial\n");
    let content = "\u{1}".repeat(MAX_CONTENT_BYTES);
    assert_eq!(content.len(), MAX_CONTENT_BYTES);
    let id = uuid::Uuid::new_v4().to_string();
    let frame = serde_json::json!({
        "type": "eve_file_write",
        "id": id,
        "path_key": "tools",
        "content": content,
        "base_sha256": base,
    })
    .to_string();
    assert!(frame.len() > 1024 * 1024, "trame={}", frame.len());
    assert!(frame.len() < 4 * 1024 * 1024, "trame={}", frame.len());
    // La borne de trame laisse passer le pire cas légal…
    assert!(oversized_eve_file_write_error(&frame).is_none());
    // …et le traitement bout-en-bout dépose le contenu tel quel.
    let req: EveFileWriteReq = serde_json::from_str(&frame).unwrap();
    let (resp, wrote) = handle_eve_file_write(&roots, &req, fixed_now());
    assert_eq!(resp["status"], "pending", "resp={resp}");
    assert!(!wrote);
    assert_eq!(fs::read(&tools_path).unwrap(), b"contenu initial\n");
    assert_eq!(
        fs::read(roots.write_queue_dir.join(format!("{id}.content"))).unwrap(),
        content.as_bytes()
    );
}

#[test]
fn trame_au_dela_4mio_refusee_message_explicite() {
    assert_eq!(MAX_WS_FRAME_BYTES, 4 * 1024 * 1024);
    let id = uuid::Uuid::new_v4().to_string();
    let envelope = |content: &str| {
        serde_json::json!({
            "type": "eve_file_write",
            "id": id,
            "path_key": "tools",
            "content": content,
            "base_sha256": sha256_hex(b""),
        })
        .to_string()
    };
    // À la borne exacte (4 Mio) : acceptée par le garde de trame
    // (le refus éventuel vient ensuite du plafond de contenu).
    let base_len = envelope("").len();
    let at_bound = envelope(&"x".repeat(MAX_WS_FRAME_BYTES - base_len));
    assert_eq!(at_bound.len(), MAX_WS_FRAME_BYTES);
    assert!(oversized_eve_file_write_error(&at_bound).is_none());
    // Un octet au-delà : refus explicite, message à jour.
    let over = envelope(&"x".repeat(MAX_WS_FRAME_BYTES - base_len + 1));
    assert_eq!(over.len(), MAX_WS_FRAME_BYTES + 1);
    let err = oversized_eve_file_write_error(&over).expect("refus attendu");
    assert_eq!(err["status"], "error");
    assert_eq!(err["id"], id);
    assert!(
        err["error"].as_str().unwrap().contains("4 Mio"),
        "error={}",
        err["error"]
    );
    // Trame chat > 4 Mio : hors périmètre, comportement inchangé.
    let chat =
        serde_json::json!({"type": "msg", "text": "x".repeat(MAX_WS_FRAME_BYTES + 1)}).to_string();
    assert!(oversized_eve_file_write_error(&chat).is_none());
}

#[test]
fn timeouts_sondes_et_sync_dir() {
    assert_eq!(probe_timeout("semgrep"), Duration::from_secs(6));
    assert_eq!(probe_timeout("rustc"), Duration::from_secs(2));
    assert_eq!(probe_timeout("git"), Duration::from_secs(2));
    let dir = tempfile::tempdir().unwrap();
    sync_dir(dir.path()).unwrap();
    // HOME vide refusé explicitement.
    let roots = Roots::from_home(PathBuf::new());
    assert!(roots.validate().is_err());
}

#[test]
fn lecture_bornee_streaming_sha_et_tete() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gros.bin");
    let mut full = vec![b'z'; 300_000];
    full.extend_from_slice(b"FIN");
    fs::write(&path, &full).unwrap();
    let bounded = read_bounded_file(&path, 1000).unwrap();
    assert_eq!(bounded.total, full.len() as u64);
    assert_eq!(bounded.head.len(), 1000);
    assert!(bounded.truncated);
    assert_eq!(bounded.sha256, sha256_hex(&full));
    let exact = read_bounded_file(&path, full.len()).unwrap();
    assert!(!exact.truncated);
    assert_eq!(exact.head, full);
}

#[test]
fn depot_id_duplique_error_sans_ecraser_file() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "premier\n", &base);
    deposit_pending(&roots, &request);
    // Même id, contenu différent : error explicite, file intacte.
    let mut dup = req("tools", "second\n", &base);
    dup.id = request.id.clone();
    let (resp, wrote) = handle_eve_file_write(&roots, &dup, fixed_now());
    assert_eq!(resp["status"], "error");
    assert!(!wrote);
    assert!(
        resp["error"].as_str().unwrap().contains("déjà en file"),
        "error={}",
        resp["error"]
    );
    assert_eq!(
        fs::read_to_string(
            roots
                .write_queue_dir
                .join(format!("{}.content", request.id))
        )
        .unwrap(),
        "premier\n"
    );
    let wake = fs::read_to_string(roots.write_queue_dir.join("wake.jsonl")).unwrap();
    assert_eq!(wake.lines().filter(|l| !l.trim().is_empty()).count(), 1);
    assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
}

#[test]
fn depot_echec_wake_nettoie_fichiers_crees() {
    let (_dir, roots) = temp_roots();
    let tools_path = roots.config_path(ConfigKey::Tools);
    write_file(&tools_path, "initial\n");
    // wake.jsonl est un dossier : l'append échoue après création
    // de .content/.json, qui doivent être nettoyés.
    fs::create_dir_all(roots.write_queue_dir.join("wake.jsonl")).unwrap();
    let base = sha256_hex(b"initial\n");
    let request = req("tools", "nouveau\n", &base);
    let (resp, wrote) = handle_eve_file_write(&roots, &request, fixed_now());
    assert_eq!(resp["status"], "error");
    assert!(!wrote);
    assert!(!roots
        .write_queue_dir
        .join(format!("{}.content", request.id))
        .exists());
    assert!(!roots
        .write_queue_dir
        .join(format!("{}.json", request.id))
        .exists());
    assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
}
