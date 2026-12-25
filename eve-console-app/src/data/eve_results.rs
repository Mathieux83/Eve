use super::*;

/// Statut d'un résultat `eve_file_write_result` (bridge -> app).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EveWriteStatus {
    /// Demande en file côté bridge, application par Eve en attente.
    Pending,
    Ok,
    Conflict,
    Error,
}

/// Résultat d'une écriture de fichier de configuration (T12 F3a).
/// `conflict` porte le contenu actuel de la VM (aucune écriture
/// n'a eu lieu) ; `ok` porte le nouveau sha et le nom du backup.
#[derive(Debug, Clone, PartialEq)]
pub struct EveFileWriteResult {
    pub id: String,
    pub status: EveWriteStatus,
    pub new_sha256: Option<String>,
    pub mtime: Option<String>,
    pub backup_name: Option<String>,
    pub current_content: Option<String>,
    pub current_sha256: Option<String>,
    pub current_truncated: bool,
    pub error: Option<String>,
}

// ---------------------------------------------------------------------------
// Classification des chemins surveillés (watcher temps réel)
// ---------------------------------------------------------------------------

/// Plafonds de sortie d'une commande VM (spec F3b, memes valeurs
/// que le bridge) : l'app re-plafonne en defense en profondeur.
pub const EVE_COMMAND_STDOUT_MAX_BYTES: usize = 16 * 1024;
pub const EVE_COMMAND_STDERR_MAX_BYTES: usize = 4 * 1024;
/// Historique conserve cote app (le serveur garde deja 20 lignes).
pub const EVE_COMMANDS_HISTORY_MAX: usize = 20;

/// Resultat d'une commande VM (`eve_command_result`).
/// `exit` est null quand le processus n'a pas produit de code
/// (arrêtée par l'utilisateur, spawn impossible, signal) : `error`
/// porte alors la raison du bridge.
#[derive(Debug, Clone, PartialEq)]
pub struct EveCommandResult {
    pub id: String,
    pub exit: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
    pub truncated: bool,
    pub error: Option<String>,
}

/// Ligne d'historique persistee par le serveur dans
/// `eve-commands.jsonl` : `{id, ts, cmd, exit, duration_ms,
/// truncated, stdout, stderr, error}` (`error` additif, null
/// ou message ; anciennes lignes sans le champ lisibles).
#[derive(Debug, Clone, PartialEq)]
pub struct EveCommandHistoryEntry {
    pub id: String,
    pub ts: Option<DateTime<FixedOffset>>,
    pub cmd: String,
    pub exit: Option<i32>,
    pub duration_ms: u64,
    pub truncated: bool,
    pub stdout: String,
    pub stderr: String,
    pub error: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct RawEveCommandResult {
    #[serde(rename = "type")]
    pub(super) kind: String,
    pub(super) id: Option<String>,
    #[serde(default)]
    pub(super) exit: Option<i32>,
    #[serde(default)]
    pub(super) stdout: String,
    #[serde(default)]
    pub(super) stderr: String,
    #[serde(default)]
    pub(super) duration_ms: u64,
    #[serde(default)]
    pub(super) truncated: bool,
    #[serde(default)]
    pub(super) error: Option<String>,
}

/// Parse une enveloppe `eve_command_result`. Tolerant sur les
/// champs optionnels (defauts du protocole common), strict sur
/// l'id (non vide) et les types ; sorties re-plafonnees aux
/// bornes F3b, le plafond app compte comme tronque.
pub fn parse_eve_command_result(json: &str) -> Result<EveCommandResult, String> {
    let raw: RawEveCommandResult =
        serde_json::from_str(json).map_err(|e| format!("eve_command_result illisible : {e}"))?;
    if raw.kind != "eve_command_result" {
        return Err("enveloppe eve_command_result incomplete : type".to_string());
    }
    let id = raw
        .id
        .filter(|i| !i.is_empty())
        .ok_or_else(|| "enveloppe eve_command_result incomplete : id".to_string())?;
    let (stdout, out_capped) = cap_content_bytes(raw.stdout, EVE_COMMAND_STDOUT_MAX_BYTES);
    let (stderr, err_capped) = cap_content_bytes(raw.stderr, EVE_COMMAND_STDERR_MAX_BYTES);
    Ok(EveCommandResult {
        id: cap_chars(id, 128),
        exit: raw.exit,
        stdout,
        stderr,
        duration_ms: raw.duration_ms,
        truncated: raw.truncated || out_capped || err_capped,
        error: raw.error.map(|s| cap_chars(s, 512)),
    })
}

#[derive(Deserialize)]
pub(super) struct RawEveCommandHistory {
    pub(super) id: Option<String>,
    #[serde(default)]
    pub(super) ts: Option<String>,
    pub(super) cmd: Option<String>,
    #[serde(default)]
    pub(super) exit: Option<i32>,
    #[serde(default)]
    pub(super) duration_ms: u64,
    #[serde(default)]
    pub(super) truncated: bool,
    #[serde(default)]
    pub(super) stdout: String,
    #[serde(default)]
    pub(super) stderr: String,
    #[serde(default)]
    pub(super) error: Option<String>,
}

/// Parse l'historique `eve-commands.jsonl` : lignes invalides
/// ignorees, ordre du fichier conserve (chronologique), 20
/// plus recentes gardees. Une ligne sans id ou sans cmd est
/// invalide ; `ts` illisible devient None.
pub fn parse_eve_commands(jsonl: &str) -> Vec<EveCommandHistoryEntry> {
    let mut entries: Vec<EveCommandHistoryEntry> = Vec::new();
    for line in jsonl.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(raw) = serde_json::from_str::<RawEveCommandHistory>(line) else {
            continue;
        };
        let (Some(id), Some(cmd)) = (
            raw.id.filter(|i| !i.is_empty()),
            raw.cmd.filter(|c| !c.is_empty()),
        ) else {
            continue;
        };
        let (stdout, out_capped) = cap_content_bytes(raw.stdout, EVE_COMMAND_STDOUT_MAX_BYTES);
        let (stderr, err_capped) = cap_content_bytes(raw.stderr, EVE_COMMAND_STDERR_MAX_BYTES);
        entries.push(EveCommandHistoryEntry {
            id: cap_chars(id, 128),
            ts: raw.ts.as_deref().and_then(parse_ts),
            cmd: cap_chars(cmd, 4096),
            exit: raw.exit,
            duration_ms: raw.duration_ms,
            truncated: raw.truncated || out_capped || err_capped,
            stdout,
            stderr,
            error: raw.error.map(|s| cap_chars(s, 512)),
        });
    }
    let excess = entries.len().saturating_sub(EVE_COMMANDS_HISTORY_MAX);
    if excess > 0 {
        entries.drain(..excess);
    }
    entries
}
