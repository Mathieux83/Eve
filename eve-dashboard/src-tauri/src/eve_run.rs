//! Eve Run réel côté prototype (point 1.4) : enqueue uniquement.
//! Le prototype écrit une ligne dans la file-queue existante
//! `commands.jsonl` (dossier historique, canal non migrant) avec la lane
//! `eve-dashboard`, et lit `results/<id>.txt/.exit/.meta`. Il ne crée
//! AUCUN executor : seul l'executor de la v5 claim et exécute (claim
//! atomique `results/<id>.claim`, anti-doublon `executor.lock`), donc
//! aucun double claim possible pendant la coexistence.

use serde::Serialize;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::{eve_dir, now_rfc3339_utc, unique_id};

/// Lane d'affinité des commandes du prototype (visible dans la v5).
pub const LANE: &str = "eve-dashboard";
const MAX_CMD_CHARS: usize = 8000;
const MAX_OUTPUT_BYTES: usize = 65_536;
const HISTORY_TAIL_BYTES: u64 = 512 * 1024;

/// Id sûr pour nommer des fichiers résultats (même règle que l'executor).
pub fn valid_command_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Ligne `commands.jsonl` du prototype : champs du contrat executor
/// (`id`, `ts`, `cmd`, `lane` additif 15a), rien d'autre.
pub fn build_command_line(id: &str, ts: &str, cmd: &str) -> Result<String, String> {
    if !valid_command_id(id) {
        return Err(format!("id de commande refusé : {id:?}"));
    }
    let cmd = cmd.trim();
    if cmd.is_empty() {
        return Err("commande vide refusée".into());
    }
    if cmd.chars().count() > MAX_CMD_CHARS {
        return Err(format!(
            "commande trop longue ({MAX_CMD_CHARS} caractères max)"
        ));
    }
    Ok(serde_json::json!({ "id": id, "ts": ts, "cmd": cmd, "lane": LANE }).to_string())
}

/// Append une ligne à `commands.jsonl`, avec retry sur violation de
/// partage Windows (même robustesse que send-command.sh).
pub fn append_command(path: &Path, line: &str) -> Result<(), String> {
    let mut last_err = String::new();
    for attempt in 0..5 {
        match std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            Ok(mut file) => match writeln!(file, "{line}") {
                Ok(()) => return Ok(()),
                Err(e) => last_err = e.to_string(),
            },
            Err(e) => last_err = e.to_string(),
        }
        if attempt < 4 {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    Err(format!("append {} impossible : {last_err}", path.display()))
}

#[derive(Clone, Serialize)]
pub struct Enqueued {
    pub id: String,
    pub ts: String,
    pub cmd: String,
    pub lane: &'static str,
}

#[derive(Clone, Serialize)]
pub struct CommandResult {
    pub id: String,
    pub state: &'static str, // "pending" | "done"
    pub exit_code: Option<i32>,
    pub output: String,
    pub output_truncated: bool,
    pub meta: Option<serde_json::Value>,
    /// Pickup mesuré par l'executor : `start_ts - enqueue_ts` du `.meta`.
    pub pickup_ms: Option<i64>,
}

#[derive(Clone, Serialize)]
pub struct HistoryEntry {
    pub id: String,
    pub ts: Option<String>,
    pub cmd: String,
    pub state: &'static str,
    pub exit_code: Option<i32>,
    pub output: String,
    pub pickup_ms: Option<i64>,
}

fn commands_path() -> PathBuf {
    eve_dir().join("commands.jsonl")
}

fn results_dir() -> PathBuf {
    eve_dir().join("results")
}

/// Enqueue une commande PowerShell réelle dans la file de l'executor v5.
#[tauri::command]
pub fn eve_run_enqueue(cmd: String) -> Result<Enqueued, String> {
    let id = unique_id("dash-run");
    let ts = now_rfc3339_utc();
    let line = build_command_line(&id, &ts, &cmd)?;
    append_command(&commands_path(), &line)?;
    Ok(Enqueued {
        id,
        ts,
        cmd: cmd.trim().to_string(),
        lane: LANE,
    })
}

/// Parse un timestamp RFC3339 UTC millisecondes du `.meta` en epoch ms.
/// Format executor : `2026-12-24T15:00:00.123Z` (chrono SecondsFormat::Millis).
pub fn rfc3339_utc_ms(ts: &str) -> Option<i64> {
    let bytes = ts.as_bytes();
    if bytes.len() < 20 || !ts.ends_with('Z') {
        return None;
    }
    let num = |from: usize, len: usize| ts.get(from..from + len)?.parse::<i64>().ok();
    let (year, month, day) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    let (hour, min, sec) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    let millis = if ts.as_bytes().get(19) == Some(&b'.') {
        let frac: String = ts[20..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if frac.is_empty() {
            return None;
        }
        format!("{frac:0<3}").get(..3)?.parse::<i64>().ok()?
    } else {
        0
    };
    // Jours depuis l'epoch (algorithme civil de H. Hinnant).
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 24 + hour) * 3600 + min * 60 + sec) * 1000 + millis)
}

/// Pickup = start - enqueue du `.meta`, si les deux timestamps sont sains.
pub fn pickup_ms(meta: &serde_json::Value) -> Option<i64> {
    let enqueue = rfc3339_utc_ms(meta.get("enqueue_ts")?.as_str()?)?;
    let start = rfc3339_utc_ms(meta.get("start_ts")?.as_str()?)?;
    let delta = start - enqueue;
    if delta >= 0 {
        Some(delta)
    } else {
        None
    }
}

fn read_result(results: &Path, id: &str) -> CommandResult {
    let exit_code = std::fs::read_to_string(results.join(format!("{id}.exit")))
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok());
    let raw_output = std::fs::read(results.join(format!("{id}.txt"))).unwrap_or_default();
    let truncated = raw_output.len() > MAX_OUTPUT_BYTES;
    let slice = if truncated {
        &raw_output[raw_output.len() - MAX_OUTPUT_BYTES..]
    } else {
        &raw_output[..]
    };
    let output = String::from_utf8_lossy(slice).to_string();
    let meta = std::fs::read_to_string(results.join(format!("{id}.meta")))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());
    let pickup = meta.as_ref().and_then(pickup_ms);
    CommandResult {
        id: id.to_string(),
        state: if exit_code.is_some() {
            "done"
        } else {
            "pending"
        },
        exit_code,
        output,
        output_truncated: truncated,
        meta,
        pickup_ms: pickup,
    }
}

/// Résultat d'une commande enqueue par le prototype (poll côté UI).
/// L'id est validé avant tout accès fichier (aucun path traversal).
#[tauri::command]
pub fn eve_run_result(id: String) -> Result<CommandResult, String> {
    if !valid_command_id(&id) {
        return Err(format!("id de commande refusé : {id:?}"));
    }
    Ok(read_result(&results_dir(), &id))
}

/// Historique réel des commandes du prototype : queue de `commands.jsonl`
/// filtrée sur la lane `eve-dashboard`, jointe aux résultats. Lecture
/// bornée (derniers 512 Kio) : la file complète fait plus d'1 Mio.
pub fn parse_history_tail(text: &str, limit: usize) -> Vec<(String, Option<String>, String)> {
    let mut entries: Vec<(String, Option<String>, String)> = Vec::new();
    for line in text.lines() {
        let Ok(raw) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
            continue;
        };
        if raw.get("lane").and_then(|v| v.as_str()) != Some(LANE) {
            continue;
        }
        let (Some(id), Some(cmd)) = (
            raw.get("id").and_then(|v| v.as_str()),
            raw.get("cmd").and_then(|v| v.as_str()),
        ) else {
            continue;
        };
        if !valid_command_id(id) {
            continue;
        }
        entries.push((
            id.to_string(),
            raw.get("ts").and_then(|v| v.as_str()).map(str::to_string),
            cmd.to_string(),
        ));
    }
    let excess = entries.len().saturating_sub(limit);
    entries.drain(..excess);
    entries.reverse(); // plus récentes d'abord, comme l'UI
    entries
}

#[tauri::command]
pub fn eve_run_history(limit: Option<usize>) -> Result<Vec<HistoryEntry>, String> {
    let limit = limit.unwrap_or(8).clamp(1, 20);
    let path = commands_path();
    let mut file = std::fs::File::open(&path)
        .map_err(|e| format!("{} absent ou illisible ({e})", path.display()))?;
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(HISTORY_TAIL_BYTES);
    file.seek(SeekFrom::Start(start))
        .map_err(|e| format!("lecture {} impossible ({e})", path.display()))?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)
        .map_err(|e| format!("lecture {} impossible ({e})", path.display()))?;
    let text = String::from_utf8_lossy(&buf);
    // Première ligne possiblement tronquée par le seek : parse_history_tail
    // ignore les lignes JSON invalides, donc aucun faux historique.
    let results = results_dir();
    Ok(parse_history_tail(&text, limit)
        .into_iter()
        .map(|(id, ts, cmd)| {
            let result = read_result(&results, &id);
            HistoryEntry {
                id,
                ts,
                cmd,
                state: result.state,
                exit_code: result.exit_code,
                output: result.output,
                pickup_ms: result.pickup_ms,
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ligne_commande_contrat_executor() {
        let line = build_command_line("dash-run-1", "2026-12-24T15:00:00.000Z", "  hostname  ")
            .expect("ligne valide");
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["id"], "dash-run-1");
        assert_eq!(v["cmd"], "hostname");
        assert_eq!(v["lane"], "eve-dashboard");
        assert!(build_command_line("../evil", "ts", "hostname").is_err());
        assert!(build_command_line("dash-run-1", "ts", "   ").is_err());
        assert!(build_command_line("dash-run-1", "ts", &"x".repeat(8001)).is_err());
    }

    #[test]
    fn ids_valides_sans_traversal() {
        assert!(valid_command_id("dash-run-123_abc"));
        assert!(!valid_command_id(""));
        assert!(!valid_command_id("../secret"));
        assert!(!valid_command_id("a/b"));
        assert!(!valid_command_id(&"a".repeat(65)));
    }

    #[test]
    fn pickup_depuis_meta() {
        assert_eq!(rfc3339_utc_ms("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(
            rfc3339_utc_ms("2026-12-24T15:00:01.500Z").unwrap()
                - rfc3339_utc_ms("2026-12-24T15:00:00.000Z").unwrap(),
            1500
        );
        assert_eq!(rfc3339_utc_ms("pas un ts"), None);
        let meta = serde_json::json!({
            "enqueue_ts": "2026-12-24T15:00:00.000Z",
            "start_ts": "2026-12-24T15:00:00.250Z",
            "end_ts": "2026-12-24T15:00:01.000Z",
            "queue_depth": 0
        });
        assert_eq!(pickup_ms(&meta), Some(250));
    }

    #[test]
    fn historique_filtre_lane_prototype() {
        let jsonl = concat!(
            "{\"id\":\"a1\",\"ts\":\"2026-12-24T15:00:00.000Z\",\"cmd\":\"hostname\",\"lane\":\"eve-dashboard\"}\n",
            "{\"id\":\"b2\",\"cmd\":\"git status\",\"lane\":\"autre-worker\"}\n",
            "{\"id\":\"c3\",\"cmd\":\"whoami\"}\n",
            "ligne invalide\n",
            "{\"id\":\"d4\",\"ts\":\"2026-12-24T15:01:00.000Z\",\"cmd\":\"echo café\",\"lane\":\"eve-dashboard\"}\n",
        );
        let entries = parse_history_tail(jsonl, 8);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].0, "d4"); // plus récente d'abord
        assert_eq!(entries[1].2, "hostname");
        assert_eq!(parse_history_tail(jsonl, 1).len(), 1);
    }
}
