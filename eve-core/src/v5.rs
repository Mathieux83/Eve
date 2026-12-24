//! V5Adapter (§4, point 1.2) : lecture seule de status.json / chat.jsonl /
//! commands.jsonl. N'écrit jamais en production, ne lit aucun token.
//! Résolution de chemins identique au dashboard v5 (migration T16).
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const EVE_DIR: &str = r"C:\Users\Public\eve-chat";
const PROGRAM_DATA_DIR: &str = r"C:\ProgramData\Eve\data";

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct RawAgent {
    pub name: String,
    #[serde(default)]
    pub task: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub progress: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub worktree: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub duration_s: Option<u64>,
    #[serde(default)]
    pub ssh_id: Option<String>,
    #[serde(default)]
    pub machine: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawSnapshot {
    #[serde(default)]
    generated_at: Option<String>,
    #[serde(default)]
    agents: Vec<RawAgent>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Counters {
    pub agents_total: usize,
    pub running: usize,
    pub done: usize,
    pub failed: usize,
    pub blocked: usize,
    pub other_status: usize,
    pub ssh_sessions: usize,
    pub chat_messages: usize,
    pub commands_total: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ShadowSnapshot {
    pub source: &'static str, // "v5-shadow" (§6.1)
    pub generated_at: Option<String>,
    pub status_path: String,
    pub counters: Counters,
    pub agents: Vec<RawAgent>,
}

#[derive(Debug, Clone)]
pub struct V5Paths {
    pub status: PathBuf,
    pub chat: PathBuf,
    pub commands: PathBuf,
}

fn env_dir(key: &str) -> Option<PathBuf> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Fichier migrant T16 : EVE_DATA_DIR, sinon ProgramData si présent, sinon historique.
fn data_path(name: &str) -> PathBuf {
    if let Some(dir) = env_dir("EVE_DATA_DIR") {
        return dir.join(name);
    }
    let migrated = Path::new(PROGRAM_DATA_DIR).join(name);
    if migrated.exists() {
        return migrated;
    }
    env_dir("EVE_CHAT_DIR")
        .unwrap_or_else(|| PathBuf::from(EVE_DIR))
        .join(name)
}

impl V5Paths {
    pub fn resolve(
        status_override: Option<PathBuf>,
        chat_override: Option<PathBuf>,
        commands_override: Option<PathBuf>,
    ) -> Self {
        Self {
            status: status_override.unwrap_or_else(|| data_path("status.json")),
            chat: chat_override.unwrap_or_else(|| data_path("chat.jsonl")),
            // commands.jsonl : canal executor non migrant, dossier historique.
            commands: commands_override.unwrap_or_else(|| {
                env_dir("EVE_CHAT_DIR")
                    .unwrap_or_else(|| PathBuf::from(EVE_DIR))
                    .join("commands.jsonl")
            }),
        }
    }
}

fn count_lines(path: &Path) -> usize {
    // Compteur seul : aucun contenu chat/commande n'est exposé en étape 1.
    match std::fs::read_to_string(path) {
        Ok(text) => text.lines().filter(|l| !l.trim().is_empty()).count(),
        Err(_) => 0,
    }
}

pub fn read_shadow(paths: &V5Paths) -> Result<ShadowSnapshot, String> {
    let text = std::fs::read_to_string(&paths.status)
        .map_err(|e| format!("status.json illisible ({}): {e}", paths.status.display()))?;
    let raw: RawSnapshot =
        serde_json::from_str(&text).map_err(|e| format!("status.json invalide: {e}"))?;
    let count = |status: &str| raw.agents.iter().filter(|a| a.status == status).count();
    let known = count("running") + count("done") + count("failed") + count("blocked");
    Ok(ShadowSnapshot {
        source: "v5-shadow",
        generated_at: raw.generated_at,
        status_path: paths.status.display().to_string(),
        counters: Counters {
            agents_total: raw.agents.len(),
            running: count("running"),
            done: count("done"),
            failed: count("failed"),
            blocked: count("blocked"),
            other_status: raw.agents.len().saturating_sub(known),
            ssh_sessions: raw.agents.iter().filter(|a| a.kind == "ssh").count(),
            chat_messages: count_lines(&paths.chat),
            commands_total: count_lines(&paths.commands),
        },
        agents: raw.agents,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lecture_compteurs_fixture() {
        let dir = std::env::temp_dir().join(format!("eve-core-v5-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("status.json"),
            r#"{"generated_at":"2026-12-24T22:00:00+01:00","agents":[
            {"name":"Bob","task":"Supervision","status":"running","progress":"40 %","kind":"agent"},
            {"name":"Session SSH","task":"","status":"done","kind":"ssh","ssh_id":"ssh-1"},
            {"name":"Kevin","task":"X","status":"blocked","kind":"agent"},
            {"name":"Bizarre","task":"Y","status":"weird","kind":"agent"}]}"#,
        )
        .unwrap();
        std::fs::write(dir.join("chat.jsonl"), "{}\n{}\n\n").unwrap();
        std::fs::write(dir.join("commands.jsonl"), "{}\n").unwrap();
        let paths = V5Paths {
            status: dir.join("status.json"),
            chat: dir.join("chat.jsonl"),
            commands: dir.join("commands.jsonl"),
        };
        let snap = read_shadow(&paths).unwrap();
        assert_eq!(snap.source, "v5-shadow");
        assert_eq!(snap.counters.agents_total, 4);
        assert_eq!(snap.counters.running, 1);
        assert_eq!(snap.counters.ssh_sessions, 1);
        assert_eq!(snap.counters.other_status, 1);
        assert_eq!(snap.counters.chat_messages, 2);
        assert_eq!(snap.counters.commands_total, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn status_absent_erreur_explicite() {
        let paths = V5Paths {
            status: PathBuf::from(r"C:\nexiste-pas\status.json"),
            chat: PathBuf::from("x"),
            commands: PathBuf::from("y"),
        };
        assert!(read_shadow(&paths).is_err());
    }
}
