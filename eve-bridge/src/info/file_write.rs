use super::*;

#[derive(Debug, serde::Deserialize)]
pub struct EveFileWriteReq {
    pub id: String,
    pub path_key: String,
    pub content: String,
    pub base_sha256: String,
}

pub(super) fn result_error(id: &str, message: &str) -> serde_json::Value {
    serde_json::json!({
        "type": "eve_file_write_result",
        "id": id,
        "status": "error",
        "error": message,
    })
}

/// Ouvre le journal en append (crée le dossier et le fichier au besoin).
/// Toute erreur est propagée : un journal impossible refuse l'écriture.
pub(super) fn open_journal(roots: &Roots) -> std::io::Result<std::fs::File> {
    if let Some(parent) = roots.journal_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&roots.journal_path)
}

/// Valide le journal AVANT le dépôt en file : si le journal est
/// impossible, l'écriture est refusée, cible inchangée, aucun dépôt.
/// L'append d'application est fait par l'agent, pas par le bridge.
pub(super) fn validate_journal(roots: &Roots) -> std::io::Result<()> {
    open_journal(roots).map(|_| ())
}

/// Crée un fichier neuf en `create_new` (refuse symlink pré-planté
/// et course d'écriture), mode 600 à la création (unix).
pub(super) fn create_new_synced(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

/// Écrit un fichier neuf complet et synchronisé (`create_new`).
pub(super) fn write_new_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = create_new_synced(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Ouvre un fichier/répertoire sans suivre de symlink et sans
/// bloquer sur un FIFO (unix : O_NOFOLLOW|O_NONBLOCK), puis fstat
/// sur le fd par l'appelant. Non-unix : ouverture simple.
pub(super) fn open_no_follow(path: &Path, write: bool) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    if write {
        options.write(true);
    } else {
        options.read(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    options.open(path)
}

/// Crée un dossier privé (0700 atomique unix) au besoin. Refuse un
/// chemin symlink ou non-répertoire ; un dossier préexistant est
/// resserré à 0700 via fchmod sur fd ouvert en O_NOFOLLOW après
/// fstat (aucun chmod ne suit un lien).
pub(super) fn ensure_private_dir(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(md) if md.file_type().is_symlink() => Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "dossier refusé (symlink)",
        )),
        Ok(md) if md.is_dir() => {
            let dir = open_no_follow(path, false)?;
            let fd_md = dir.metadata()?;
            if !fd_md.is_dir() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "dossier refusé (pas un répertoire)",
                ));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                dir.set_permissions(std::fs::Permissions::from_mode(0o700))?;
            }
            Ok(())
        }
        Ok(_) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "dossier refusé (pas un répertoire)",
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt as _;
                builder.mode(0o700);
            }
            match builder.create(path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    // Course de création : re-vérifier sans suivre de lien.
                    let md = std::fs::symlink_metadata(path)?;
                    if md.is_dir() && !md.file_type().is_symlink() {
                        Ok(())
                    } else {
                        Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "dossier refusé (symlink)",
                        ))
                    }
                }
                Err(e) => Err(e),
            }
        }
        Err(e) => Err(e),
    }
}

/// Dossier de file privé (0700, symlink refusé).
pub(super) fn ensure_write_queue_dir(roots: &Roots) -> std::io::Result<()> {
    ensure_private_dir(&roots.write_queue_dir)
}

/// Append d'une ligne wake : ouverture
/// O_APPEND|O_CREAT|O_NOFOLLOW|O_NONBLOCK (symlink/FIFO refusés
/// sans blocage), fstat fichier régulier, fchmod 0600 via fd, un
/// seul `write_all` du buffer complet, sync_data puis sync_dir.
pub(super) fn append_wake_line(
    roots: &Roots,
    canonical_id: &str,
    key: ConfigKey,
    now: DateTime<Local>,
) -> std::io::Result<()> {
    let wake_entry = serde_json::json!({
        "type": "eve_write_request",
        "id": canonical_id,
        "path_key": key.path_key(),
        "ts": rfc3339_secs(now),
    });
    let line = format!("{wake_entry}\n");
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut wake = options.open(roots.write_queue_dir.join("wake.jsonl"))?;
    let fd_md = wake.metadata()?;
    if !fd_md.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "wake refusé (pas un fichier régulier)",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        wake.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    wake.write_all(line.as_bytes())?;
    wake.sync_data()?;
    sync_dir(&roots.write_queue_dir)
}

/// Dépôt en file d'une demande validée (contrat figé, spec A) :
/// `<id>.content` puis `<id>.json` en `create_new` synchronisés,
/// puis append synchronisé dans `wake.jsonl`. Noms et `id` de la
/// demande en UUID canonique ; `request_id` conserve l'id tel
/// qu'envoyé pour la corrélation serveur. Échec à une étape :
/// nettoyage des seuls fichiers créés par cet appel (+ sync_dir),
/// un id déjà en file donne `AlreadyExists` et n'est jamais
/// écrasé ni nettoyé.
pub(super) fn enqueue_write(
    roots: &Roots,
    req: &EveFileWriteReq,
    canonical_id: &str,
    key: ConfigKey,
    base_sha256: &str,
    now: DateTime<Local>,
) -> Result<serde_json::Value, String> {
    ensure_write_queue_dir(roots).map_err(|e| format!("file d'écriture impossible: {e}"))?;
    let content_name = format!("{canonical_id}.content");
    let content_path = roots.write_queue_dir.join(&content_name);
    let meta_path = roots.write_queue_dir.join(format!("{canonical_id}.json"));
    let mut created: Vec<PathBuf> = Vec::new();
    let cleanup = |created: &[PathBuf]| {
        for path in created {
            let _ = std::fs::remove_file(path);
        }
        if !created.is_empty() {
            let _ = sync_dir(&roots.write_queue_dir);
        }
    };
    let duplicate =
        |e: &std::io::Error| format!("id déjà en file (demande en attente d'application): {e}");
    match write_new_synced(&content_path, req.content.as_bytes()) {
        Ok(()) => created.push(content_path.clone()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(duplicate(&e));
        }
        Err(e) => return Err(format!("dépôt du contenu impossible: {e}")),
    }
    let meta = serde_json::json!({
        "schema": 1,
        "id": canonical_id,
        "request_id": req.id,
        "path_key": key.path_key(),
        "base_sha256": base_sha256,
        "content_sha256": sha256_hex(req.content.as_bytes()),
        "content_file": content_name,
        "bytes": req.content.len(),
        "requested_at": rfc3339_secs(now),
    });
    let meta_text = format!("{meta}\n");
    match write_new_synced(&meta_path, meta_text.as_bytes()) {
        Ok(()) => created.push(meta_path.clone()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            cleanup(&created);
            return Err(duplicate(&e));
        }
        Err(e) => {
            cleanup(&created);
            return Err(format!("dépôt des métadonnées impossible: {e}"));
        }
    }
    if let Err(e) = sync_dir(&roots.write_queue_dir) {
        cleanup(&created);
        return Err(format!("synchronisation de la file impossible: {e}"));
    }
    if let Err(e) = append_wake_line(roots, canonical_id, key, now) {
        cleanup(&created);
        return Err(format!("réveil (wake) impossible: {e}"));
    }
    Ok(serde_json::json!({
        "type": "eve_file_write_result",
        "id": req.id,
        "status": "pending",
        "queued_at": rfc3339_secs(now),
    }))
}

/// Réponse conflict : contenu courant borné à 512 Ko, champ additif
/// rétrocompatible `current_truncated:true` si le fichier externe dépasse.
pub(super) fn conflict_response(id: &str, current: &BoundedRead) -> serde_json::Value {
    let mut conflict = serde_json::json!({
        "type": "eve_file_write_result",
        "id": id,
        "status": "conflict",
        "current_content": bounded_content_string(&current.head),
        "current_sha256": current.sha256,
    });
    if current.truncated {
        conflict["current_truncated"] = serde_json::json!(true);
    }
    conflict
}

/// Lecture bornée de l'état courant : fichier absent = état vide
/// (sha du vide), toute autre erreur est propagée.
pub(super) fn read_current(path: &Path) -> std::io::Result<(BoundedRead, bool)> {
    match read_bounded_file(path, MAX_CONTENT_BYTES) {
        Ok(bounded) => Ok((bounded, true)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((BoundedRead::empty(), false)),
        Err(e) => Err(e),
    }
}

/// Traite une requête `eve_file_write` → (réponse JSON, info refresh requis).
/// Étapes spec A : validation UUID + allowlist, refus vide/>512 Ko,
/// conflit sha256 immédiat, re-vérification sha, journal ouvrable,
/// puis dépôt en file et réponse `pending`. Le booléen vaut
/// « envoyer un eve_info frais » : toujours `false` ici (pending,
/// conflict et error ne changent pas la cible ; seul un accusé `ok`
/// collecté plus tard le déclenche).
pub fn handle_eve_file_write(
    roots: &Roots,
    req: &EveFileWriteReq,
    now: DateTime<Local>,
) -> (serde_json::Value, bool) {
    handle_eve_file_write_with_hook(roots, req, now, &|| {})
}

/// Variante avec crochet de test : `hook` est invoqué après la
/// lecture initiale, juste avant la re-vérification du sha (simule
/// une modification externe entre la lecture et le dépôt).
pub fn handle_eve_file_write_with_hook(
    roots: &Roots,
    req: &EveFileWriteReq,
    now: DateTime<Local>,
    hook: &dyn Fn(),
) -> (serde_json::Value, bool) {
    if let Err(message) = roots.validate() {
        return (result_error(&req.id, &message), false);
    }
    let canonical_id = match uuid::Uuid::parse_str(&req.id) {
        Ok(parsed) => parsed.to_string(),
        Err(_) => {
            return (result_error(&req.id, "id invalide (UUID attendu)"), false);
        }
    };
    let Some(key) = ConfigKey::from_path_key(&req.path_key) else {
        return (result_error(&req.id, "path_key hors allowlist"), false);
    };
    if req.content.trim().is_empty() {
        return (result_error(&req.id, "contenu vide refusé"), false);
    }
    if req.content.len() > MAX_CONTENT_BYTES {
        return (
            result_error(&req.id, "contenu trop volumineux (> 512 Ko)"),
            false,
        );
    }
    let base_sha256 = req.base_sha256.trim().to_lowercase();
    let path = roots.config_path(key);
    let (current, _existed) = match read_current(&path) {
        Ok(state) => state,
        Err(e) => {
            return (
                result_error(&req.id, &format!("fichier illisible: {e}")),
                false,
            );
        }
    };
    // Fichier absent : création uniquement si base == sha du vide
    // (cohérent avec l'entrée dégradée de génération), sinon conflict.
    if current.sha256 != base_sha256 {
        return (conflict_response(&req.id, &current), false);
    }
    hook();
    // Re-lecture et re-vérification du sha juste avant le dépôt :
    // évite de mettre en file une demande déjà périmée. La vraie
    // garde contre l'écrasement est la re-vérification de l'agent au
    // moment de l'application (base_sha256 relu avant écriture) ;
    // la fenêtre résiduelle dépôt→application est couverte par
    // cette double validation, pas par un verrou.
    // Changé entre-temps → conflict immédiat, aucun dépôt.
    let (rechecked, _still_exists) = match read_current(&path) {
        Ok(state) => state,
        Err(e) => {
            return (
                result_error(&req.id, &format!("relecture impossible: {e}")),
                false,
            );
        }
    };
    if rechecked.sha256 != base_sha256 {
        return (conflict_response(&req.id, &rechecked), false);
    }
    // Journal validé juste avant le dépôt : impossible → refus,
    // aucun dépôt. L'append d'application revient à l'agent.
    if let Err(e) = validate_journal(roots) {
        return (
            result_error(&req.id, &format!("journal impossible: {e}")),
            false,
        );
    }
    match enqueue_write(roots, req, &canonical_id, key, &base_sha256, now) {
        Ok(pending) => (pending, false),
        Err(message) => (result_error(&req.id, &message), false),
    }
}
