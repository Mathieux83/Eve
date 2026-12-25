//! Persistance locale : historique chat, snapshots JSON atomiques, logs.

use super::*;

pub(crate) fn load_history() -> Vec<Msg> {
    let path = chat_log_path();
    let mut msgs = Vec::new();
    if let Ok(content) = std::fs::read_to_string(&path) {
        for line in content.lines() {
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(m) = serde_json::from_str::<Msg>(line) {
                msgs.push(m);
            }
        }
    }
    if msgs.len() > HISTORY_KEEP {
        msgs.drain(..msgs.len() - HISTORY_KEEP);
    }
    msgs
}

pub(crate) fn append_to_log(msg: &Msg) {
    let path = chat_log_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        Ok(mut f) => {
            if let Ok(line) = serde_json::to_string(msg) {
                let _ = writeln!(f, "{line}");
            }
        }
        Err(e) => eprintln!("[eve-chat-server] écriture chat.jsonl impossible : {e}"),
    }
}

/// Persiste un JSON de facon atomique (tmp + rename) : les lecteurs
/// (Eve Console) ne voient jamais un fichier partiel.
pub(crate) static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Nom de tmp unique par appel (pid + compteur atomique) : deux
/// connexions bridge simultanees ne se marchent jamais dessus.
pub(crate) fn tmp_path_for(path: &std::path::Path) -> std::path::PathBuf {
    let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "persist".to_string());
    path.with_file_name(format!("{name}.{pid}-{n}.tmp"))
}

pub(crate) fn persist_json(
    path: &std::path::Path,
    value: &serde_json::Value,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = tmp_path_for(path);
    let text = serde_json::to_string(value)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(&tmp, text)?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Persiste le snapshot Eve Console (status.json) via persist_json.
pub(crate) fn persist_status(snapshot: &serde_json::Value) {
    if let Err(e) = persist_json(&status_path(), snapshot) {
        eprintln!("[eve-chat-server] persistance status.json impossible : {e}");
    }
}

pub(crate) const EVE_SYSTEM_MAX_BYTES: usize = 64 * 1024;

/// Garde du snapshot systeme VM : objet JSON, schema == 1, taille
/// serialisee <= 64 Kio. Tout le reste est ignore (log a l'appelant).
pub(crate) fn eve_system_valide(system: &serde_json::Value) -> bool {
    if !system.is_object() {
        return false;
    }
    if system.get("schema").and_then(|s| s.as_u64()) != Some(1) {
        return false;
    }
    match serde_json::to_string(system) {
        Ok(text) => text.len() <= EVE_SYSTEM_MAX_BYTES,
        Err(_) => false,
    }
}

/// Persiste le snapshot systeme VM (eve-system.json) via persist_json.
pub(crate) fn persist_eve_system(system: &serde_json::Value) {
    if let Err(e) = persist_json(&eve_system_path(), system) {
        eprintln!("[eve-chat-server] persistance eve-system.json impossible : {e}");
    }
}

/// Persiste le snapshot infos Eve (eve-info.json) via persist_json.
pub(crate) fn persist_eve_info(info: &serde_json::Value) {
    if let Err(e) = persist_json(&eve_info_path(), info) {
        eprintln!("[eve-chat-server] persistance eve-info.json impossible : {e}");
    }
}

/// Ligne d'historique F3b ({id, ts, cmd, exit, duration_ms,
/// truncated, stdout, stderr, error}) : exit null si le bridge n'a
/// pas produit de code (commande arretee ou refus), error porte
/// alors le message (null sinon). Champ additif : les anciennes
/// lignes sans error restent lisibles.
#[allow(clippy::too_many_arguments)]
pub(crate) fn eve_command_history_line(
    id: &str,
    ts: &str,
    cmd: &str,
    exit: Option<i32>,
    duration_ms: u64,
    truncated: bool,
    stdout: &str,
    stderr: &str,
    error: Option<&str>,
) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "ts": ts,
        "cmd": cmd,
        "exit": exit,
        "duration_ms": duration_ms,
        "truncated": truncated,
        "stdout": stdout,
        "stderr": stderr,
        "error": error,
    })
}

/// Ajoute une ligne a l'historique des commandes et reecrit le
/// fichier atomiquement (tmp + rename) en gardant les
/// EVE_COMMANDS_HISTORY_KEEP dernieres lignes valides. Les lignes
/// preexistantes illisibles sont abandonnees a la reecriture.
pub(crate) fn append_eve_command_history(
    path: &std::path::Path,
    line: &serde_json::Value,
) -> std::io::Result<()> {
    let mut lines: Vec<String> = Vec::new();
    if let Ok(content) = std::fs::read_to_string(path) {
        for existing in content.lines() {
            let existing = existing.trim();
            if existing.is_empty() {
                continue;
            }
            if serde_json::from_str::<serde_json::Value>(existing).is_ok() {
                lines.push(existing.to_string());
            }
        }
    }
    let serialized = serde_json::to_string(line)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    lines.push(serialized);
    let excess = lines.len().saturating_sub(EVE_COMMANDS_HISTORY_KEEP);
    if excess > 0 {
        lines.drain(..excess);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = tmp_path_for(path);
    let mut text = lines.join("\n");
    text.push('\n');
    std::fs::write(&tmp, text)?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Persiste une ligne d'historique F3b (erreur journalisee sans
/// contenu : ni cmd ni sorties dans les logs serveur).
pub(crate) fn persist_eve_command_history(line: &serde_json::Value) {
    if let Err(e) = append_eve_command_history(&eve_commands_path(), line) {
        eprintln!("[eve-chat-server] persistance eve-commands.jsonl impossible : {e}");
    }
}

/// Ajoute une ligne de démarrage/bind à server.log (EVE_LOG_DIR,
/// sinon logs frère de EVE_DATA_DIR) seulement si la configuration
/// service est explicite - sans elle, aucun nouveau fichier (zéro
/// régression, stdout/stderr historiques inchangés à l'appelant).
/// Écriture best-effort : un échec ne bloque jamais le serveur.
/// Ligne server.log horodatée (RFC3339 local à la seconde).
pub(crate) fn server_log_line(timestamp: &str, msg: &str) -> String {
    format!("{timestamp} {msg}")
}

pub(crate) fn append_server_log(msg: &str) {
    if log_file_configured() {
        let path = server_log_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            let ts = chrono::Local::now()
                .format("%Y-%m-%dT%H:%M:%S%:z")
                .to_string();
            let _ = writeln!(f, "{}", server_log_line(&ts, msg));
        }
    }
}
