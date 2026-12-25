use super::*;

#[test]
fn t16_token_existant_dans_un_candidat_pas_de_creation() {
    // Token existant dans un candidat != dossier de données
    // (migration : EVE_DATA_DIR posé avant copie, ou env oubliée
    // après migration) : on le relit, aucun nouveau token créé
    // en silence (sinon tous les clients sont rejetés).
    let base = std::env::temp_dir().join(format!("eve-t16-token-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let data = base.join("data");
    let legacy = base.join("legacy");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::write(legacy.join("token.txt"), "ancien-token\n").unwrap();
    let candidates = vec![data.join("token.txt"), legacy.join("token.txt")];
    let (token, source, created) =
        load_or_create_token_from(&candidates, &data.join("token.txt")).unwrap();
    assert_eq!(token, "ancien-token");
    assert_eq!(source, legacy.join("token.txt"));
    assert!(!created);
    assert!(
        !data.join("token.txt").exists(),
        "aucun token ne doit être créé"
    );

    // Aucun candidat : création dans le dossier de données.
    std::fs::remove_file(legacy.join("token.txt")).unwrap();
    let (token, source, created) =
        load_or_create_token_from(&candidates, &data.join("token.txt")).unwrap();
    assert!(created);
    assert_eq!(source, data.join("token.txt"));
    assert_eq!(token.len(), 32);
    assert_eq!(
        std::fs::read_to_string(data.join("token.txt")).unwrap(),
        token
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn attribution_expediteurs_par_role() {
    assert_eq!(Role::Client.sender_name("user", "agent"), "user");
    assert_eq!(Role::Bridge.sender_name("user", "agent"), "agent");
    assert_eq!(Role::Client.sender_name("alice", "bob"), "alice");
    assert_eq!(Role::Bridge.sender_name("alice", "bob"), "bob");
}

#[test]
fn token_env_prioritaire_sans_creation() {
    let base = std::env::temp_dir().join(format!("eve-token-env-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let file = base.join("token.txt");
    std::fs::write(&file, "token-fichier\n").unwrap();
    let candidates = vec![file.clone()];
    // Env pose : il gagne, aucun fichier cree ni relu comme source.
    let (token, source, created) =
        resolve_token(Some(" token-env "), &candidates, &base.join("nouveau.txt")).unwrap();
    assert_eq!(token, "token-env");
    assert_eq!(source, TokenSource::Env);
    assert!(!created);
    assert!(!base.join("nouveau.txt").exists());
    // Env absent/vide : comportement fichier historique.
    let (token, source, _) = resolve_token(Some("  "), &candidates, &file).unwrap();
    assert_eq!(token, "token-fichier");
    assert_eq!(source, TokenSource::File(file));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn t16_server_log_horodate() {
    assert_eq!(
        server_log_line("2026-12-22T04:41:27+01:00", "[eve-chat-server] écoute"),
        "2026-12-22T04:41:27+01:00 [eve-chat-server] écoute"
    );
}
