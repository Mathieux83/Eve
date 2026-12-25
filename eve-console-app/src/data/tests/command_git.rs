use super::*;

#[test]
fn parse_lane_tags_additifs() {
    let c = parse_command_line(
        r#"{"id":"a1","cmd":"git status","cwd":"C:\\repo","lane":"Worker X","tags":["git:ytap","heavy"]}"#,
    )
    .unwrap();
    assert_eq!(c.lane.as_deref(), Some("Worker X"));
    assert_eq!(c.tags, vec!["git:ytap".to_string(), "heavy".to_string()]);
    assert_eq!(git_repo_tag(&c), Some("ytap"));
    assert!(is_heavy(&c));
    assert!(!is_net(&c));
    // Ligne ancienne sans lane/tags : défauts, inchangée.
    let old = parse_command_line(r#"{"id":"a2","cmd":"Write-Output 1"}"#).unwrap();
    assert_eq!(old.lane, None);
    assert!(old.tags.is_empty());
    assert_eq!(git_repo_tag(&old), None);
    assert!(!is_heavy(&old));
}

#[test]
fn parse_tags_invalides_refuses() {
    // git: sans repo = ligne invalide (jamais exécutée sans mutex).
    assert!(parse_command_line(r#"{"id":"b1","cmd":"git status","tags":["git:"]}"#).is_err());
    assert!(parse_command_line(r#"{"id":"b2","cmd":"git status","tags":["git:  "]}"#).is_err());
    // Tag > 64 caractères.
    let long = "x".repeat(65);
    let line = format!(r#"{{"id":"b3","cmd":"echo","tags":["{long}"]}}"#);
    assert!(parse_command_line(&line).is_err());
    // Plus de 8 tags.
    let many = (0..9)
        .map(|i| format!("\"t{i}\""))
        .collect::<Vec<_>>()
        .join(",");
    let line = format!(r#"{{"id":"b4","cmd":"echo","tags":[{many}]}}"#);
    assert!(parse_command_line(&line).is_err());
    // Lane avec caractère de contrôle.
    assert!(parse_command_line("{\"id\":\"b5\",\"cmd\":\"echo\",\"lane\":\"W\\u0001X\"}").is_err());
    // Lane > 64 caractères.
    let long_lane = "w".repeat(65);
    let line = format!(r#"{{"id":"b6","cmd":"echo","lane":"{long_lane}"}}"#);
    assert!(parse_command_line(&line).is_err());
    // Tag vide / lane vide refusés.
    assert!(parse_command_line(r#"{"id":"b7","cmd":"echo","tags":[""]}"#).is_err());
    assert!(parse_command_line(r#"{"id":"b8","cmd":"echo","lane":""}"#).is_err());
    // Bornes exactes acceptées : 8 tags de 64, lane de 64.
    let ok_tags = (0..8)
        .map(|_| format!("\"{}\"", "y".repeat(64)))
        .collect::<Vec<_>>()
        .join(",");
    let line = format!(
        r#"{{"id":"b9","cmd":"echo","lane":"{}","tags":[{ok_tags}]}}"#,
        "w".repeat(64)
    );
    assert!(parse_command_line(&line).is_ok());
}

#[test]
fn parse_champs_inconnus_ignores() {
    let c = parse_command_line(
        r#"{"id":"c1","cmd":"echo","lane":"W1","tags":["net"],"futur":{"x":1},"autre":42}"#,
    )
    .unwrap();
    assert_eq!(c.lane.as_deref(), Some("W1"));
    assert!(is_net(&c));
}

#[test]
fn detection_git_gh_robuste() {
    let mk = |cmd: &str| CommandLine {
        id: "d1".to_string(),
        ts: None,
        cmd: cmd.to_string(),
        cwd: Some(r"C:\Users\Alice Exemple\Documents\DEV\Ytap".to_string()),
        lane: None,
        tags: Vec::new(),
    };
    assert!(is_git(&mk("git status")));
    assert!(is_git(&mk("git -C C:\\repo push")));
    assert!(is_git(&mk("cd C:\\repo; git merge main")));
    assert!(is_git(&mk(
        "& 'C:\\Program Files\\Git\\bin\\git.exe' status"
    )));
    assert!(is_gh(&mk("& 'C:\\Users\\Public\\gh\\bin\\gh.exe' pr list")));
    assert!(is_gh(&mk("gh pr merge 3")));
    assert!(is_gh(&mk("git push; gh release create v1")));
    // Faux positifs évidents évités : mentions dans des chaînes/arguments.
    assert!(!is_git(&mk("Write-Output 'git status'")));
    assert!(!is_gh(&mk("Write-Output \"gh pr list\"")));
    assert!(!is_git(&mk("echo github")));
    assert!(!is_gh(&mk("Get-Content gh-notes.txt")));
    assert!(!is_git(&mk("cargo test")));
    // Ensemble de clés mutex : tag normalisé + racine cwd (croisé).
    let mut tagged = mk("git status");
    tagged.tags = vec!["git:Eve".to_string()];
    assert!(git_mutex_keys(&tagged).contains(&"repo:eve".to_string()));
    let untagged = mk("git status");
    let keys = git_mutex_keys(&untagged);
    assert!(keys.contains(&"repo:ytap".to_string()), "{keys:?}");
    assert!(
        keys.contains(&r"path:c:\users\alice exemple\documents\dev\ytap".to_string()),
        "{keys:?}"
    );
    assert!(git_mutex_keys(&mk("cargo test")).is_empty());
    assert_eq!(
        repo_key_from_cwd(Some(r"C:\Repo\Sub\\")).as_deref(),
        Some(r"c:\repo\sub")
    );
    assert_eq!(repo_key_from_cwd(None), None);
    assert_eq!(repo_key_from_cwd(Some("  ")), None);
}

#[test]
fn tags_casse_insensible_et_git_multiple() {
    // Reconnaissance insensible à la casse (documentée) : GIT:/Heavy/NET.
    let c =
        parse_command_line(r#"{"id":"t1","cmd":"git status","tags":["GIT:Eve","Heavy","NET"]}"#)
            .unwrap();
    assert_eq!(git_repo_tag(&c), Some("Eve"));
    assert!(is_heavy(&c));
    assert!(is_net(&c));
    assert!(git_mutex_keys(&c).contains(&"repo:eve".to_string()));
    // Plus d'un tag git: = ligne invalide, quelle que soit la casse.
    assert!(
        parse_command_line(r#"{"id":"t2","cmd":"git status","tags":["git:A","git:B"]}"#).is_err()
    );
    assert!(
        parse_command_line(r#"{"id":"t3","cmd":"git status","tags":["git:A","GIT:B"]}"#).is_err()
    );
    assert!(parse_command_line(r#"{"id":"t4","cmd":"git status","tags":["GIT:"]}"#).is_err());
}

#[test]
fn detection_git_cible_cd_et_sous_invocation() {
    let mk = |cmd: &str, cwd: Option<&str>| CommandLine {
        id: "d2".to_string(),
        ts: None,
        cmd: cmd.to_string(),
        cwd: cwd.map(|c| c.to_string()),
        lane: None,
        tags: Vec::new(),
    };
    let eve = Some(r"C:\DEV\Eve");
    let has = |cmd: &str, cwd: Option<&str>, key: &str| {
        git_mutex_keys(&mk(cmd, cwd)).contains(&key.to_string())
    };
    // git -C <repo> : sérialisé sur le repo cible, pas seulement le cwd.
    assert!(has(r"git -C C:\DEV\Ytap status", eve, "repo:ytap"));
    assert!(has(r"git -C'C:\DEV\Ytap' status", eve, "repo:ytap"));
    // cd / Set-Location avant git dans la même commande.
    assert!(has(r"cd C:\DEV\Ytap; git status", eve, "repo:ytap"));
    assert!(has(
        r"Set-Location -LiteralPath 'C:\DEV\Ytap'; git status",
        eve,
        "repo:ytap"
    ));
    // Sous-invocations cmd /c et powershell -Command, affectation $x =.
    assert!(has(r"cmd /c git -C C:\DEV\Ytap status", eve, "repo:ytap"));
    assert!(has(
        r#"powershell -Command "git -C C:\DEV\Ytap status""#,
        eve,
        "repo:ytap"
    ));
    assert!(has(r"$x = git -C C:\DEV\Ytap status", eve, "repo:ytap"));
    assert!(is_gh(&mk(r"$x = gh pr list", eve)));
    assert!(is_git(&mk(r"cmd /c git status", eve)));
    assert!(is_gh(&mk(r#"powershell -Command "gh pr list""#, eve)));
    // Git sans cible exploitable : mutex global prudent.
    assert!(has("git status", None, "global"));
    assert!(has(r"git -C ..\Ytap status", None, "global"));
    // .. lexical sur chemin inexistant normalisé.
    assert_eq!(
        repo_key_from_cwd(Some(r"C:\ZZZ-inexistant\Eve\sub\..\autre")).as_deref(),
        Some(r"c:\zzz-inexistant\eve\autre")
    );
}

#[test]
fn resolution_relative_chainee_cd_git_c_push_pop() {
    // Fixture réelle : <tmp>/DEV/Eve/.git + Eve/eve-console-app,
    // cwd = <tmp>/DEV (cas revue ronde 2 : cd Eve; cd eve-console-app).
    let dev = std::env::temp_dir().join(format!("eve-chaine-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dev);
    std::fs::create_dir_all(dev.join("Eve").join(".git")).unwrap();
    std::fs::create_dir_all(dev.join("Eve").join("eve-console-app")).unwrap();
    std::fs::create_dir_all(dev.join("Ytap").join(".git")).unwrap();
    let mk = |cmd: &str| CommandLine {
        id: "r2".to_string(),
        ts: None,
        cmd: cmd.to_string(),
        cwd: Some(dev.to_string_lossy().to_string()),
        lane: None,
        tags: Vec::new(),
    };
    let has = |cmd: &str, key: &str| git_mutex_keys(&mk(cmd)).contains(&key.to_string());
    // cd successifs relatifs au répertoire courant suivi, pas au cwd.
    assert!(has("cd Eve; cd eve-console-app; git status", "repo:eve"));
    assert!(!has(
        "cd Eve; cd eve-console-app; git status",
        "repo:eve-console-app"
    ));
    assert!(has(
        "Set-Location Eve; Set-Location eve-console-app; git status",
        "repo:eve"
    ));
    // git -C relatif résolu contre le cd précédent.
    assert!(has("cd Eve; git -C eve-console-app status", "repo:eve"));
    // cd .. remonte d'un cran depuis le courant suivi.
    assert!(has(
        "cd Eve\\eve-console-app; cd ..; git status",
        "repo:eve"
    ));
    assert!(has("cd Eve; cd ..; cd Ytap; git status", "repo:ytap"));
    // Push-Location/Pop-Location : pile restaurée.
    assert!(has("Push-Location Eve; git status", "repo:eve"));
    assert!(has(
        "Push-Location Eve; Pop-Location; cd Ytap; git status",
        "repo:ytap"
    ));
    assert!(has("pushd Eve; popd; cd Ytap; git status", "repo:ytap"));
    // Pop sans push : courant inconnu, mutex global prudent.
    assert!(has("Pop-Location; git status", "global"));
    // Tag .git insensible à la casse : même clé que repo:eve.
    for tag in ["git:Eve.git", "git:Eve.GIT", "git:Eve.Git"] {
        let mut c = mk("git status");
        c.tags = vec![tag.to_string()];
        assert!(
            git_mutex_keys(&c).contains(&"repo:eve".to_string()),
            "{tag}: {:?}",
            git_mutex_keys(&c)
        );
    }
    let _ = std::fs::remove_dir_all(&dev);
}

#[test]
fn tag_et_dossier_unicode_sans_panic_suffixe_git() {
    // Ronde 3 must 1 : `€abc` (6 octets) faisait paniquer le slice
    // `base[len-4..]` en plein caractère multi-octet.
    let mk = |cwd: Option<&str>, tags: Vec<String>| CommandLine {
        id: "u1".to_string(),
        ts: None,
        cmd: "git status".to_string(),
        cwd: cwd.map(|c| c.to_string()),
        lane: None,
        tags,
    };
    let tagged = mk(None, vec!["git:€abc".to_string()]);
    assert!(
        git_mutex_keys(&tagged).contains(&"repo:€abc".to_string()),
        "{:?}",
        git_mutex_keys(&tagged)
    );
    let tagged_git = mk(None, vec!["git:€abc.GIT".to_string()]);
    assert!(git_mutex_keys(&tagged_git).contains(&"repo:€abc".to_string()));
    let folder = mk(Some(r"C:\DEV\€abc"), Vec::new());
    assert!(
        git_mutex_keys(&folder).contains(&"repo:€abc".to_string()),
        "{:?}",
        git_mutex_keys(&folder)
    );
    assert_eq!(strip_dot_git_suffix("€abc"), "€abc");
    assert_eq!(strip_dot_git_suffix("€abc.git"), "€abc");
}

#[test]
fn git_c_repete_chaine_git_dir_work_tree_stackname() {
    // Ronde 3 must 2 : chaque `-C` est relatif au précédent.
    let dev = std::env::temp_dir().join(format!("eve-chaine3-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dev);
    std::fs::create_dir_all(dev.join("eve").join("repos").join("Eve").join(".git")).unwrap();
    std::fs::create_dir_all(dev.join("Ytap").join(".git")).unwrap();
    let mk = |cmd: &str| CommandLine {
        id: "r3".to_string(),
        ts: None,
        cmd: cmd.to_string(),
        cwd: Some(dev.to_string_lossy().to_string()),
        lane: None,
        tags: Vec::new(),
    };
    let has = |cmd: &str, key: &str| git_mutex_keys(&mk(cmd)).contains(&key.to_string());
    // Cas prouvé en re-revue : cwd=DEV.
    let chained = r"git -C eve\repos\Eve -C ..\..\..\Ytap status";
    assert!(
        has(chained, "repo:ytap"),
        "{:?}",
        git_mutex_keys(&mk(chained))
    );
    assert!(
        !has(chained, "repo:eve"),
        "{:?}",
        git_mutex_keys(&mk(chained))
    );
    // Forme attachée chaînée.
    assert!(has(
        r"git -Ceve\repos\Eve -C..\..\..\Ytap status",
        "repo:ytap"
    ));
    // `--git-dir` relatif : interprété après la chaîne `-C`, même
    // placé avant elle dans la ligne (sémantique git).
    assert!(has(
        r"git --git-dir=.git -C eve\repos\Eve status",
        "repo:eve"
    ));
    // `--work-tree` + `--git-dir` combinés : les deux cibles sont
    // sérialisées (work-tree Ytap, git-dir Eve).
    let combined = r"git -C eve\repos\Eve --work-tree=..\..\..\Ytap --git-dir=.git status";
    assert!(
        has(combined, "repo:ytap"),
        "{:?}",
        git_mutex_keys(&mk(combined))
    );
    assert!(
        has(combined, "repo:eve"),
        "{:?}",
        git_mutex_keys(&mk(combined))
    );
    // `-StackName` : pile nommée inconnue de nous = global prudent.
    assert!(has(
        "Push-Location -StackName foo eve; git status",
        "global"
    ));
    assert!(has(
        "Push-Location eve; Pop-Location -StackName foo; git status",
        "global"
    ));
    let _ = std::fs::remove_dir_all(&dev);
}

#[test]
fn cible_effective_ajoutee_si_un_seul_drapeau_git() {
    // Ronde 3 must : un seul de --git-dir/--work-tree laisse git
    // découvrir l'autre moitié depuis le répertoire effectif
    // (-C chaîné ou cd suivi) : cette cible doit être sérialisée,
    // sinon aucune intersection avec un git plain du même repo.
    let dev = std::env::temp_dir().join(format!("eve-cible-eff-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dev);
    std::fs::create_dir_all(dev.join("Eve").join(".git")).unwrap();
    std::fs::create_dir_all(dev.join("Ytap").join(".git")).unwrap();
    let mk = |cmd: &str, cwd: &std::path::Path| CommandLine {
        id: "r3b".to_string(),
        ts: None,
        cmd: cmd.to_string(),
        cwd: Some(cwd.to_string_lossy().to_string()),
        lane: None,
        tags: Vec::new(),
    };
    let has = |cmd: &str, key: &str| git_mutex_keys(&mk(cmd, &dev)).contains(&key.to_string());
    // -C + --work-tree seul : l'index découvert est Eve/.git.
    let a = mk(r"git -C Eve --work-tree=..\Ytap status", &dev);
    assert!(has(r"git -C Eve --work-tree=..\Ytap status", "repo:ytap"));
    assert!(
        git_mutex_keys(&a).contains(&"repo:eve".to_string()),
        "{:?}",
        git_mutex_keys(&a)
    );
    let plain = mk("git status", &dev.join("Eve"));
    assert!(git_keys_conflict(
        &git_mutex_keys(&a),
        &git_mutex_keys(&plain)
    ));
    // cd + --git-dir seul : le work-tree par défaut est Eve.
    assert!(has(
        r"cd Eve; git --git-dir=..\Ytap\.git status",
        "repo:ytap"
    ));
    assert!(
        has(r"cd Eve; git --git-dir=..\Ytap\.git status", "repo:eve"),
        "{:?}",
        git_mutex_keys(&mk(r"cd Eve; git --git-dir=..\Ytap\.git status", &dev))
    );
    // Combiné : les deux moitiés sont explicites, le répertoire
    // effectif (Eve) n'est pas ajouté.
    let combined = r"git -C Eve --work-tree=..\Ytap --git-dir=..\Ytap\.git status";
    assert!(
        has(combined, "repo:ytap"),
        "{:?}",
        git_mutex_keys(&mk(combined, &dev))
    );
    assert!(
        !has(combined, "repo:eve"),
        "{:?}",
        git_mutex_keys(&mk(combined, &dev))
    );
    // Aucun drapeau : inchangé (-C seul, cd + plain).
    assert!(has("git -C Eve status", "repo:eve"));
    assert!(!has("git -C Eve status", "repo:ytap"));
    assert!(has("cd Eve; git status", "repo:eve"));
    assert!(!has("cd Eve; git status", "repo:ytap"));
    let _ = std::fs::remove_dir_all(&dev);
}
#[test]
fn repo_key_canonicalise_chemin_existant() {
    // Racine .git réelle : sous-dossier via .. remonte à la racine
    // canonicalisée (jonction/symlink/.. résolus par canonicalize).
    let root = std::env::temp_dir().join(format!("eve-repo-key-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::create_dir_all(root.join("autre")).unwrap();
    let via = root.join("sub").join("..").join("autre");
    let key = repo_key_from_cwd(Some(&via.to_string_lossy())).unwrap();
    let canon = std::fs::canonicalize(&root).unwrap();
    let canon = canon
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_lowercase();
    assert_eq!(key, canon);
    let _ = std::fs::remove_dir_all(&root);
}
#[test]
fn config_generique_noms_et_hotes() {
    assert_eq!(parse_sender_name(None, DEFAULT_USER_NAME), "user");
    assert_eq!(
        parse_sender_name(Some(" alice "), DEFAULT_AGENT_NAME),
        "alice"
    );
    assert_eq!(parse_sender_name(Some("a b"), DEFAULT_USER_NAME), "user");
    assert_eq!(resolve_host(None, 8766), "127.0.0.1:8766");
    assert_eq!(resolve_host(Some("192.0.2.10"), 8765), "192.0.2.10:8765");
    assert_eq!(resolve_host(Some("invalide:0"), 8765), "127.0.0.1:8765");
    assert!(is_agent_sender("ancien-agent", "user"));
    assert!(!is_agent_sender("user", "user"));
}

#[test]
fn historique_ancien_nom_agent_relu_tel_quel() {
    let json = r#"{"type":"msg","id":"h1","ts":"2026-12-20T21:00:00+01:00","from":"ancien-agent","text":"yo"}"#;
    match parse_ws_envelope(json).unwrap() {
        WsEvent::Msg(m) => assert!(m.from_eve),
        _ => panic!("variante Msg attendue"),
    }
    let chat = "{\"type\":\"msg\",\"id\":\"h2\",\"from\":\"ancien-agent\",\"ts\":\"2026-12-20T21:00:00+01:00\",\"text\":\"yo\"}\n";
    assert!(parse_chat(chat, 10)[0].from_eve);
}
