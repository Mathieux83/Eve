use super::*;

/// Plafond d'accusés collectés par passe (borne le scan du daemon).
pub const MAX_ACKS_PER_COLLECT: usize = 128;

/// Plafond des messages d'erreur relayés depuis un accusé.
pub(super) const MAX_ACK_ERROR_CHARS: usize = 500;

/// Plafond de lecture d'un accusé ou d'une demande (métadonnées).
pub(super) const MAX_ACK_META_BYTES: usize = 64 * 1024;

/// Trame finale prête à envoyer + nettoyage à faire APRÈS envoi WS
/// réussi seulement (si l'envoi échoue, les fichiers restent et
/// l'accusé repartira après reconnexion).
#[derive(Debug, Clone)]
pub struct AckDelivery {
    pub frame: serde_json::Value,
    pub cleanup_paths: Vec<PathBuf>,
    pub info_refresh: bool,
}

/// Supprime les fichiers d'une demande livrée (accusé, métadonnées,
/// contenu), puis synchronise les répertoires touchés. `NotFound`
/// toléré ; autres erreurs journalisées stderr.
pub fn cleanup_ack_files(paths: &[PathBuf]) {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for path in paths {
        match std::fs::remove_file(path) {
            Ok(()) => {
                if let Some(parent) = path.parent() {
                    let parent = parent.to_path_buf();
                    if !dirs.contains(&parent) {
                        dirs.push(parent);
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => eprintln!("eve-bridge: nettoyage file impossible ({path:?}): {e}"),
        }
    }
    for dir in dirs {
        let _ = sync_dir(&dir);
    }
}

pub(super) fn ack_synthetic_error(
    id: &str,
    reason: &str,
    cleanup_paths: Vec<PathBuf>,
) -> AckDelivery {
    AckDelivery {
        frame: result_error(
            id,
            &truncate_chars(
                &format!("accusé d'application invalide: {reason}"),
                MAX_ACK_ERROR_CHARS,
            ),
        ),
        cleanup_paths,
        info_refresh: false,
    }
}

pub(super) fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// Lecture plafonnée d'une métadonnée/accusé : ouverture
/// O_NOFOLLOW|O_NONBLOCK puis fstat sur le fd (fichier régulier
/// exigé : symlink/FIFO refusés sans blocage, pas de TOCTOU
/// chemin→ouverture), `take(64 Kio+1)` sans hash du fichier
/// entier ; > 64 Kio = illisible.
pub(super) fn read_meta_json(path: &Path) -> Option<serde_json::Value> {
    let file = open_no_follow(path, false).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    file.take((MAX_ACK_META_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() > MAX_ACK_META_BYTES {
        return None;
    }
    serde_json::from_slice(&buf).ok()
}

/// Nom de backup strict : fichier simple contenant « .bak- », sans
/// séparateur, sans « .. », sans caractère de contrôle, ≤ 240 car.
/// (rejet explicite, jamais de troncature silencieuse).
pub(super) fn valid_backup_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= 240
        && name.contains(".bak-")
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && !name.chars().any(|c| c.is_control())
        && name.trim() == name
}

/// mtime d'accusé : accepté seulement s'il parse en RFC3339,
/// sinon repli sur le mtime réel du fichier cible.
pub(super) fn ack_mtime(ack: &serde_json::Value, target: &Path) -> Option<String> {
    ack.get("mtime")
        .and_then(|v| v.as_str())
        .filter(|s| s.chars().count() <= 64 && chrono::DateTime::parse_from_rfc3339(s).is_ok())
        .map(|s| s.to_string())
        .or_else(|| mtime_rfc3339(target))
}

pub(super) struct QueuedRequest {
    pub(super) key: ConfigKey,
    pub(super) base_sha256: String,
    pub(super) content_sha256: String,
    pub(super) request_id: String,
}

/// Valide la demande en file d'un accusé, intégrité du contenu
/// comprise (longueur == `bytes`, sha256 == `content_sha256`,
/// `base_sha256` 64 hex). `file_id` nomme les fichiers (canonique,
/// ou stem d'origine pour un dépôt legacy) ; `canonical_id` est
/// l'UUID canonique attendu dans les ids. `None` si incohérente.
/// Le contenu est lu via fd O_NOFOLLOW|O_NONBLOCK + fstat, hash
/// borné à `bytes+1` octets.
pub(super) fn load_queued_request(
    roots: &Roots,
    file_id: &str,
    canonical_id: &str,
) -> Option<QueuedRequest> {
    let meta = read_meta_json(&roots.write_queue_dir.join(format!("{file_id}.json")))?;
    if meta.get("schema").and_then(|v| v.as_u64()) != Some(1) {
        return None;
    }
    let meta_id_ok = meta
        .get("id")
        .and_then(|v| v.as_str())
        .and_then(|s| uuid::Uuid::parse_str(s).ok())
        .map(|u| u.to_string() == canonical_id)
        .unwrap_or(false);
    if !meta_id_ok {
        return None;
    }
    let request_id = meta
        .get("request_id")
        .and_then(|v| v.as_str())
        .filter(|s| {
            uuid::Uuid::parse_str(s)
                .map(|u| u.to_string() == canonical_id)
                .unwrap_or(false)
        })
        .unwrap_or(file_id)
        .to_string();
    let key = ConfigKey::from_path_key(meta.get("path_key")?.as_str()?)?;
    let base_sha256 = meta.get("base_sha256")?.as_str()?;
    if !is_sha256_hex(base_sha256) {
        return None;
    }
    let content_sha256 = meta.get("content_sha256")?.as_str()?;
    if !is_sha256_hex(content_sha256) {
        return None;
    }
    if meta.get("content_file").and_then(|v| v.as_str())
        != Some(format!("{file_id}.content").as_str())
    {
        return None;
    }
    let bytes = meta.get("bytes")?.as_u64()?;
    if bytes > MAX_CONTENT_BYTES as u64 {
        return None;
    }
    let content_path = roots.write_queue_dir.join(format!("{file_id}.content"));
    let content_file = open_no_follow(&content_path, false).ok()?;
    let fd_md = content_file.metadata().ok()?;
    if !fd_md.is_file() || fd_md.len() != bytes {
        return None;
    }
    let mut content = Vec::new();
    content_file
        .take(bytes + 1)
        .read_to_end(&mut content)
        .ok()?;
    if content.len() as u64 != bytes || sha256_hex(&content) != content_sha256.to_lowercase() {
        return None;
    }
    Some(QueuedRequest {
        key,
        base_sha256: base_sha256.to_lowercase(),
        content_sha256: content_sha256.to_lowercase(),
        request_id,
    })
}

/// Construit la livraison d'un accusé dont la demande existe.
/// Toute incohérence → erreur synthétique bornée (nettoyée après
/// envoi, donc sans boucle de renvoi). Les trames portent
/// `request_id` (id tel qu'envoyé par l'app, corrélation serveur).
pub(super) fn build_ack_delivery(
    roots: &Roots,
    canonical_id: &str,
    file_id: &str,
    result_path: &Path,
    cleanup_paths: Vec<PathBuf>,
) -> AckDelivery {
    let Some(request) = load_queued_request(roots, file_id, canonical_id) else {
        return ack_synthetic_error(canonical_id, "demande en file incohérente", cleanup_paths);
    };
    let id = request.request_id.as_str();
    let Some(ack) = read_meta_json(result_path) else {
        return ack_synthetic_error(id, "accusé illisible", cleanup_paths);
    };
    if ack.get("schema").and_then(|v| v.as_u64()) != Some(1) {
        return ack_synthetic_error(id, "schema différent de 1", cleanup_paths);
    }
    if ack.get("type").and_then(|v| v.as_str()) != Some("eve_file_write_result") {
        return ack_synthetic_error(id, "type inattendu", cleanup_paths);
    }
    let ack_id_ok = ack
        .get("id")
        .and_then(|v| v.as_str())
        .and_then(|s| uuid::Uuid::parse_str(s).ok())
        .map(|u| u.to_string() == canonical_id)
        .unwrap_or(false);
    if !ack_id_ok {
        return ack_synthetic_error(id, "id incohérent", cleanup_paths);
    }
    match ack.get("status").and_then(|v| v.as_str()) {
        Some("ok") => {
            let new_sha256 = ack
                .get("new_sha256")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_lowercase();
            if new_sha256 != request.content_sha256 {
                return ack_synthetic_error(
                    id,
                    "new_sha256 différent du contenu demandé",
                    cleanup_paths,
                );
            }
            let backup_name = ack.get("backup_name").and_then(|v| v.as_str());
            let Some(backup_name) = backup_name.filter(|s| valid_backup_name(s)) else {
                return ack_synthetic_error(id, "backup_name invalide", cleanup_paths);
            };
            // Contrôle cible : application non constatée si la cible
            // est restée au base_sha alors que le contenu diffère.
            // Sha actuel == new_sha256, ou troisième valeur (fichier
            // avancé après application) → relayer ok.
            let target = roots.config_path(request.key);
            match read_current(&target) {
                Ok((current, _)) => {
                    if new_sha256 != request.base_sha256 && current.sha256 == request.base_sha256 {
                        return ack_synthetic_error(
                            id,
                            "application non constatée (cible restée au sha de base)",
                            cleanup_paths,
                        );
                    }
                }
                Err(e) => {
                    return ack_synthetic_error(
                        id,
                        &format!("relecture de la cible impossible: {e}"),
                        cleanup_paths,
                    );
                }
            }
            AckDelivery {
                frame: serde_json::json!({
                    "type": "eve_file_write_result",
                    "id": id,
                    "status": "ok",
                    "new_sha256": new_sha256,
                    "mtime": ack_mtime(&ack, &target),
                    "backup_name": backup_name,
                }),
                cleanup_paths,
                info_refresh: true,
            }
        }
        Some("conflict") => {
            // Réponse canonique reconstruite par le bridge depuis la
            // cible relue (les champs de l'accusé sont ignorés).
            match read_current(&roots.config_path(request.key)) {
                Ok((current, _)) => AckDelivery {
                    frame: conflict_response(id, &current),
                    cleanup_paths,
                    info_refresh: false,
                },
                Err(e) => ack_synthetic_error(
                    id,
                    &format!("relecture de la cible impossible: {e}"),
                    cleanup_paths,
                ),
            }
        }
        Some("error") => {
            let message = ack
                .get("error")
                .and_then(|v| v.as_str())
                .map(|s| truncate_chars(s.trim(), MAX_ACK_ERROR_CHARS))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "erreur d'application par l'agent".to_string());
            AckDelivery {
                frame: result_error(id, &message),
                cleanup_paths,
                info_refresh: false,
            }
        }
        _ => ack_synthetic_error(id, "status inconnu", cleanup_paths),
    }
}

/// Plafond d'entrées SCANNÉES par passe dans `results/` : le
/// compteur s'incrémente à chaque entrée du `read_dir` (fichiers
/// non-.json compris), break à 1024. Les livraisons restent
/// bornées à [`MAX_ACKS_PER_COLLECT`]. Les fichiers non-.json
/// (temporaires d'un dépôt d'accusé de l'agent en cours) ne sont
/// quarantinés qu'après 60 s.
pub(super) const MAX_ACK_NAMES_SCANNED: usize = 1024;

/// Âge minimal avant réparation/quarantaine d'un fichier jeune
/// (dépôt incomplet, temporaire d'accusé en cours).
pub(super) const REPAIR_AGE_SECS: i64 = 60;

/// Bornes des ensembles mémoire du collecteur.
pub(super) const MAX_STUCK_ACKS: usize = 512;
pub(super) const MAX_WAKE_REEMITTED: usize = 1024;
pub(super) const MAX_WAKE_FAILURES: usize = 512;

/// Plafond de fichiers en quarantaine (purge des plus anciens).
pub(super) const MAX_QUARANTINE_FILES: usize = 256;

/// Empreinte d'un accusé non supprimable (déjà signalé, nettoyage
/// tenté et échoué) : re-signalé seulement si elle change. Le nom
/// reste en `OsString` (noms non-UTF8 gérés tels quels).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct AckFingerprint {
    pub(super) name: std::ffi::OsString,
    pub(super) mtime_nanos: u128,
    pub(super) size: u64,
    pub(super) is_dir: bool,
}

pub(super) fn ack_fingerprint(name: &std::ffi::OsStr, path: &Path) -> Option<AckFingerprint> {
    let md = std::fs::symlink_metadata(path).ok()?;
    let mtime_nanos = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some(AckFingerprint {
        name: name.to_os_string(),
        mtime_nanos,
        size: md.len(),
        is_dir: md.is_dir(),
    })
}

/// Âge d'un fichier (mtime) supérieur au seuil de réparation ?
pub(super) fn file_aged(path: &Path, now_secs: i64) -> bool {
    std::fs::symlink_metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| now_secs - d.as_secs() as i64 > REPAIR_AGE_SECS)
        .unwrap_or(false)
}

/// Collecteur d'accusés avec mémoire de processus : accusés
/// non supprimables déjà signalés, wakes ré-émis, échecs de
/// ré-émission wake (backoff par empreinte meta). Vit dans le
/// daemon (tâche bloquante dédiée) ; `collect_write_acks` en est
/// la forme sans mémoire pour les appels ponctuels.
#[derive(Debug, Default)]
pub struct AckCollector {
    pub(super) stuck: std::collections::HashSet<AckFingerprint>,
    pub(super) stuck_order: std::collections::VecDeque<AckFingerprint>,
    pub(super) wake_reemitted: std::collections::HashSet<String>,
    pub(super) wake_reemitted_order: std::collections::VecDeque<String>,
    pub(super) wake_failures: std::collections::HashMap<String, (u128, u64)>,
    pub(super) wake_failures_order: std::collections::VecDeque<String>,
}

impl AckCollector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Mémorise une empreinte non supprimable, éviction FIFO du
    /// plus ancien au-delà du plafond (jamais de clear global).
    pub(super) fn note_stuck(&mut self, fingerprint: AckFingerprint) {
        if self.stuck.insert(fingerprint.clone()) {
            self.stuck_order.push_back(fingerprint);
            while self.stuck_order.len() > MAX_STUCK_ACKS {
                if let Some(old) = self.stuck_order.pop_front() {
                    self.stuck.remove(&old);
                }
            }
        }
    }

    pub(super) fn mark_wake_reemitted(&mut self, canonical_id: &str) {
        if self.wake_reemitted.insert(canonical_id.to_string()) {
            self.wake_reemitted_order
                .push_back(canonical_id.to_string());
            while self.wake_reemitted_order.len() > MAX_WAKE_REEMITTED {
                if let Some(old) = self.wake_reemitted_order.pop_front() {
                    self.wake_reemitted.remove(&old);
                }
            }
        }
    }

    /// Mémorise un échec de ré-émission wake (empreinte meta
    /// mtime+taille) : pas de retry ni de log tant que la meta ne
    /// change pas ; éviction FIFO au-delà du plafond.
    pub(super) fn note_wake_failure(&mut self, canonical_id: &str, fingerprint: (u128, u64)) {
        if self
            .wake_failures
            .insert(canonical_id.to_string(), fingerprint)
            .is_none()
        {
            self.wake_failures_order.push_back(canonical_id.to_string());
            while self.wake_failures_order.len() > MAX_WAKE_FAILURES {
                if let Some(old) = self.wake_failures_order.pop_front() {
                    self.wake_failures.remove(&old);
                }
            }
        }
    }

    /// Nettoyage post-envoi + mémoire : tout accusé encore présent
    /// après le nettoyage est mémorisé comme non supprimable (il
    /// ne sera re-signalé que s'il change).
    pub fn cleanup(&mut self, paths: &[PathBuf]) {
        cleanup_ack_files(paths);
        for path in paths {
            if path
                .parent()
                .and_then(|p| p.file_name())
                .map(|n| n == "results")
                .unwrap_or(false)
            {
                if let Some(name) = path.file_name() {
                    if let Some(fp) = ack_fingerprint(name, path) {
                        eprintln!(
                            "eve-bridge: accusé non supprimable mémorisé (signalé une fois): {:?}",
                            name.to_string_lossy()
                        );
                        self.note_stuck(fp);
                    }
                }
            }
        }
    }

    /// Purge la quarantaine au-delà du plafond (plus anciens par
    /// mtime d'abord, nom en départage).
    pub(super) fn enforce_quarantine_cap(&self, quarantine_dir: &Path) {
        let Ok(entries) = std::fs::read_dir(quarantine_dir) else {
            return;
        };
        let mut files: Vec<(u128, std::ffi::OsString)> = Vec::new();
        let mut scanned = 0usize;
        for entry in entries.flatten() {
            scanned += 1;
            if scanned > 8192 {
                break;
            }
            let name = entry.file_name();
            let mtime_nanos = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            files.push((mtime_nanos, name));
        }
        if files.len() <= MAX_QUARANTINE_FILES {
            return;
        }
        files.sort();
        let excess = files.len() - MAX_QUARANTINE_FILES;
        let mut purged = 0usize;
        for (_, name) in files.iter().take(excess) {
            if std::fs::remove_file(quarantine_dir.join(name)).is_ok() {
                purged += 1;
            }
        }
        if purged > 0 {
            eprintln!(
                "eve-bridge: quarantaine purgée de {purged} fichier(s) (plafond {MAX_QUARANTINE_FILES})"
            );
            let _ = sync_dir(quarantine_dir);
        }
    }

    /// Quarantaine d'un accusé orphelin dès la première
    /// constatation : déplacement vers `results-quarantine/`
    /// (0700, plafond appliqué), suppression si le déplacement
    /// est impossible, log unique ; échec total = empreinte
    /// mémorisée (pas de retry silencieux chaque tick). Travaille
    /// en `OsString` (noms non-UTF8 déplacés tels quels).
    pub(super) fn quarantine_orphan(
        &mut self,
        roots: &Roots,
        name: &std::ffi::OsStr,
        reason: &str,
    ) {
        let src = roots.write_queue_dir.join("results").join(name);
        if let Some(fp) = ack_fingerprint(name, &src) {
            if self.stuck.contains(&fp) {
                return;
            }
        }
        let quarantine_dir = roots.write_queue_dir.join("results-quarantine");
        let moved = ensure_private_dir(&quarantine_dir).and_then(|_| {
            for attempt in 0..100u32 {
                let dest_name = if attempt == 0 {
                    name.to_os_string()
                } else {
                    let mut dest = name.to_os_string();
                    dest.push(format!("-{attempt}"));
                    dest
                };
                let dest = quarantine_dir.join(&dest_name);
                if std::fs::symlink_metadata(&dest).is_ok() {
                    continue;
                }
                return std::fs::rename(&src, &dest);
            }
            Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "trop de collisions en quarantaine",
            ))
        });
        match moved {
            Ok(()) => {
                eprintln!(
                    "eve-bridge: accusé orphelin mis en quarantaine ({reason}): {:?}",
                    name.to_string_lossy()
                );
                let _ = sync_dir(&roots.write_queue_dir.join("results"));
                let _ = sync_dir(&quarantine_dir);
                self.enforce_quarantine_cap(&quarantine_dir);
            }
            Err(_) => match std::fs::remove_file(&src) {
                Ok(()) => {
                    eprintln!(
                        "eve-bridge: accusé orphelin supprimé (quarantaine impossible, {reason}): {:?}",
                        name.to_string_lossy()
                    );
                    let _ = sync_dir(&roots.write_queue_dir.join("results"));
                }
                Err(_) => {
                    if let Some(fp) = ack_fingerprint(name, &src) {
                        eprintln!(
                            "eve-bridge: accusé orphelin non déplaçable mémorisé ({reason}): {:?}",
                            name.to_string_lossy()
                        );
                        self.note_stuck(fp);
                    }
                }
            },
        }
    }

    /// Réparation des dépôts incomplets : meta sans accusé âgée de
    /// plus de 60 s → wake ré-émis (une fois par id et par
    /// processus ; échec mémorisé par empreinte meta, log unique) ;
    /// `.content` sans `.json` âgé → suppression. Seuls les
    /// candidats `.content`/`.json` comptent au plafond de scan
    /// et sont triés (pas de famine par ordre de `read_dir`).
    pub(super) fn repair_incomplete_deposits(&mut self, roots: &Roots, now: DateTime<Local>) {
        let Ok(md) = std::fs::symlink_metadata(&roots.write_queue_dir) else {
            return;
        };
        if md.file_type().is_symlink() || !md.is_dir() {
            return;
        }
        let Ok(entries) = std::fs::read_dir(&roots.write_queue_dir) else {
            return;
        };
        let now_secs = now.timestamp();
        let mut candidates: Vec<String> = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !(name.ends_with(".content") || name.ends_with(".json")) {
                continue;
            }
            candidates.push(name);
            if candidates.len() >= MAX_ACK_NAMES_SCANNED {
                break;
            }
        }
        candidates.sort();
        let mut deleted_any = false;
        for name in &candidates {
            if let Some(stem) = name.strip_suffix(".content") {
                let Ok(parsed) = uuid::Uuid::parse_str(stem) else {
                    continue;
                };
                let canonical = parsed.to_string();
                let meta_path = roots.write_queue_dir.join(format!("{canonical}.json"));
                let legacy_meta_path = roots.write_queue_dir.join(format!("{stem}.json"));
                let content_path = roots.write_queue_dir.join(name);
                if std::fs::symlink_metadata(&meta_path).is_err()
                    && std::fs::symlink_metadata(&legacy_meta_path).is_err()
                    && file_aged(&content_path, now_secs)
                    && std::fs::remove_file(&content_path).is_ok()
                {
                    eprintln!("eve-bridge: content orphelin âgé supprimé (réparation): {name}");
                    deleted_any = true;
                }
            } else if let Some(stem) = name.strip_suffix(".json") {
                let Ok(parsed) = uuid::Uuid::parse_str(stem) else {
                    continue;
                };
                let canonical = parsed.to_string();
                if self.wake_reemitted.contains(&canonical) {
                    continue;
                }
                let meta_path = roots.write_queue_dir.join(name);
                let ack_path = roots
                    .write_queue_dir
                    .join("results")
                    .join(format!("{canonical}.json"));
                let legacy_ack_path = roots
                    .write_queue_dir
                    .join("results")
                    .join(format!("{stem}.json"));
                if std::fs::symlink_metadata(&ack_path).is_ok()
                    || std::fs::symlink_metadata(&legacy_ack_path).is_ok()
                {
                    continue;
                }
                if !file_aged(&meta_path, now_secs) {
                    continue;
                }
                let meta_fingerprint = ack_fingerprint(std::ffi::OsStr::new(name), &meta_path)
                    .map(|fp| (fp.mtime_nanos, fp.size));
                if let Some(fp) = meta_fingerprint {
                    if self.wake_failures.get(&canonical) == Some(&fp) {
                        continue; // échec déjà mémorisé, meta inchangée
                    }
                }
                let Some(meta) = read_meta_json(&meta_path) else {
                    continue;
                };
                let Some(key) = meta
                    .get("path_key")
                    .and_then(|v| v.as_str())
                    .and_then(ConfigKey::from_path_key)
                else {
                    continue;
                };
                match append_wake_line(roots, &canonical, key, now) {
                    Ok(()) => {
                        eprintln!(
                            "eve-bridge: wake ré-émis pour dépôt sans accusé (réparation): {canonical}"
                        );
                        self.mark_wake_reemitted(&canonical);
                    }
                    Err(e) => {
                        eprintln!(
                            "eve-bridge: ré-émission wake impossible, backoff mémorisé ({canonical}): {e}"
                        );
                        if let Some(fp) = meta_fingerprint {
                            self.note_wake_failure(&canonical, fp);
                        }
                    }
                }
            }
        }
        if deleted_any {
            let _ = sync_dir(&roots.write_queue_dir);
        }
    }

    /// Collecte les accusés `write-queue/results/` : réparation
    /// des dépôts incomplets, scan borné en entrées scannées
    /// (non-.json âgés quarantinés, jeunes intacts), quarantaine
    /// des orphelins, livraisons bornées à
    /// [`MAX_ACKS_PER_COLLECT`]. Repli legacy : si la meta
    /// canonique est absente, la meta au stem d'origine est
    /// cherchée (robustesse, pas une migration). Produit les
    /// trames finales et les nettoyages à appliquer après envoi
    /// WS réussi (via [`AckCollector::cleanup`]).
    pub fn collect(&mut self, roots: &Roots, now: DateTime<Local>) -> Vec<AckDelivery> {
        // Dossier de file symlink ou absent : rien à collecter
        // (même refus qu'au dépôt, jamais au travers d'un lien).
        match std::fs::symlink_metadata(&roots.write_queue_dir) {
            Ok(md) if md.is_dir() && !md.file_type().is_symlink() => {}
            _ => return Vec::new(),
        }
        self.repair_incomplete_deposits(roots, now);
        let results_dir = roots.write_queue_dir.join("results");
        let Ok(entries) = std::fs::read_dir(&results_dir) else {
            return Vec::new();
        };
        let now_secs = now.timestamp();
        let mut names: Vec<std::ffi::OsString> = Vec::new();
        let mut scanned = 0usize;
        for entry in entries {
            scanned += 1;
            if scanned > MAX_ACK_NAMES_SCANNED {
                break;
            }
            let Ok(entry) = entry else {
                continue;
            };
            names.push(entry.file_name());
        }
        names.sort();
        // Élagage des empreintes dont l'accusé a disparu.
        self.stuck
            .retain(|fp| ack_fingerprint(&fp.name, &results_dir.join(&fp.name)).is_some());
        self.stuck_order.retain(|fp| self.stuck.contains(fp));
        let mut deliveries = Vec::new();
        for name in names {
            if deliveries.len() >= MAX_ACKS_PER_COLLECT {
                break;
            }
            let result_path = results_dir.join(&name);
            let Some(name_str) = name.to_str() else {
                // Nom non-UTF8 : orphelin, quarantaine en OsString.
                if file_aged(&result_path, now_secs) || name.to_string_lossy().ends_with(".json") {
                    self.quarantine_orphan(roots, &name, "nom non-UTF8");
                }
                continue;
            };
            let Some(stem) = name_str.strip_suffix(".json") else {
                // Fichier non-.json : temporaire de l'agent possible —
                // quarantaine seulement s'il est âgé (> 60 s).
                if file_aged(&result_path, now_secs) {
                    self.quarantine_orphan(roots, &name, "fichier non-json âgé");
                }
                continue;
            };
            let parsed = match uuid::Uuid::parse_str(stem) {
                Ok(parsed) => parsed,
                Err(_) => {
                    self.quarantine_orphan(roots, &name, "nom non-UUID");
                    continue;
                }
            };
            let canonical_id = parsed.to_string();
            if let Some(fp) = ack_fingerprint(&name, &result_path) {
                if self.stuck.contains(&fp) {
                    continue;
                }
            }
            // Meta canonique, repli legacy sur le stem d'origine.
            let canonical_meta = roots.write_queue_dir.join(format!("{canonical_id}.json"));
            let file_id: String = if std::fs::symlink_metadata(&canonical_meta).is_ok() {
                canonical_id.clone()
            } else if stem != canonical_id
                && std::fs::symlink_metadata(roots.write_queue_dir.join(format!("{stem}.json")))
                    .is_ok()
            {
                stem.to_string()
            } else {
                self.quarantine_orphan(roots, &name, "sans demande");
                continue;
            };
            let cleanup_paths = vec![
                result_path.clone(),
                roots.write_queue_dir.join(format!("{file_id}.json")),
                roots.write_queue_dir.join(format!("{file_id}.content")),
            ];
            deliveries.push(build_ack_delivery(
                roots,
                &canonical_id,
                &file_id,
                &result_path,
                cleanup_paths,
            ));
        }
        deliveries
    }
}

/// Collecte sans mémoire (appel ponctuel) : voir [`AckCollector`].
/// Le daemon utilise le collecteur à mémoire ; cette forme sert
/// aux appels ponctuels et aux tests.
#[allow(dead_code)]
pub fn collect_write_acks(roots: &Roots) -> Vec<AckDelivery> {
    AckCollector::new().collect(roots, chrono::Local::now())
}
