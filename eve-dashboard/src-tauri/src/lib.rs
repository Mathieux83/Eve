//! Eve Dashboard (prototype Tauri, étape 1.1 + 1.2 du plan de transposition).
//! Backend minimal : une seule commande, `get_agents`, qui lit le snapshot de
//! statut réel consommé par Eve Console v5 (`status.json`, fichier migrant
//! T16) en lecture seule. Aucune écriture, aucun token, aucun réseau ici :
//! PTY / Eve Run / chat arrivent aux points 1.3 et 1.4 derrière le même seam.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Dossier historique Eve Chat (même constante que la v5, main.rs EVE_DIR).
const EVE_DIR: &str = r"C:\Users\Public\eve-chat";
/// Dossier de données après migration T16 (même constante que la v5).
const PROGRAM_DATA_DIR: &str = r"C:\ProgramData\Eve\data";

/// Agent brut du snapshot, miroir du schéma v5 (`data.rs` RawAgent).
/// Sérialisé tel quel vers le frontend : le mapping vers le type Agent du
/// template Mix vit dans `src/lib/eve-client.ts` (testé côté TS).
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
    pub command: Option<String>,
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

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct RawSnapshot {
    #[serde(default)]
    generated_at: Option<String>,
    #[serde(default)]
    agents: Vec<RawAgent>,
    // `tasks` du snapshot v5 : ignoré au prototype (section Plans en mock).
}

/// Réponse de `get_agents` : snapshot + chemin réellement lu (étiquetage UI).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AgentsSnapshot {
    pub generated_at: Option<String>,
    pub source_path: String,
    pub agents: Vec<RawAgent>,
}

/// Parse le snapshot de statut. Erreur explicite si le JSON est invalide ;
/// les champs inconnus sont ignorés (même contrat que `parse_status` v5).
pub fn parse_status(json: &str) -> Result<(Option<String>, Vec<RawAgent>), String> {
    let raw: RawSnapshot =
        serde_json::from_str(json).map_err(|e| format!("snapshot illisible : {e}"))?;
    Ok((raw.generated_at, raw.agents))
}

/// Résolution du chemin de `status.json`, identique à la v5
/// (`resolve_data_path` + `eve_dir`, sans le hook dev isolé) :
/// `EVE_DATA_DIR` si défini, sinon ProgramData si le fichier y existe
/// (migration faite), sinon le dossier historique (`EVE_CHAT_DIR` ou défaut).
pub fn resolve_status_path(
    env_data_dir: Option<&str>,
    env_chat_dir: Option<&str>,
    program_data: &Path,
    exists: &dyn Fn(&Path) -> bool,
) -> PathBuf {
    if let Some(dir) = env_data_dir.map(str::trim).filter(|d| !d.is_empty()) {
        return PathBuf::from(dir).join("status.json");
    }
    let migrated = program_data.join("status.json");
    if exists(&migrated) {
        return migrated;
    }
    let eve = env_chat_dir
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(EVE_DIR));
    eve.join("status.json")
}

fn status_path() -> PathBuf {
    resolve_status_path(
        std::env::var("EVE_DATA_DIR").ok().as_deref(),
        std::env::var("EVE_CHAT_DIR").ok().as_deref(),
        Path::new(PROGRAM_DATA_DIR),
        &|p| p.exists(),
    )
}

/// Lecture seule du statut réel. Erreur honnête (chemin + cause) si le
/// fichier est absent ou illisible : le frontend affiche alors le mock
/// étiqueté « repli », jamais un faux réel.
#[tauri::command]
fn get_agents() -> Result<AgentsSnapshot, String> {
    let path = status_path();
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("{} absent ou illisible ({e})", path.display()))?;
    let (generated_at, agents) = parse_status(&text)?;
    Ok(AgentsSnapshot {
        generated_at,
        source_path: path.display().to_string(),
        agents,
    })
}

pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![get_agents])
        .run(tauri::generate_context!())
        .expect("erreur au démarrage d'Eve Dashboard");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_snapshot_reel_forme_v5() {
        let json = r#"{
            "generated_at": "2026-12-24T15:50:55+01:00",
            "agents": [
                {"name": "Superviseur shell seam", "task": "Prototype Tauri",
                 "status": "running", "started_at": "2026-12-24T15:50:02+01:00",
                 "progress": "Étape 1.1", "kind": "agent"},
                {"name": "Session SSH", "task": "", "status": "done",
                 "kind": "ssh", "parent": "Superviseur shell seam",
                 "command": "git status", "worktree": "mix-tauri-console",
                 "branch": "feat/mix-tauri-console", "exit_code": 0,
                 "duration_s": 3, "ssh_id": "ssh-1", "machine": "pc-cible"}
            ],
            "tasks": [{"label": "Prototype", "done": false}]
        }"#;
        let (generated_at, agents) = parse_status(json).expect("snapshot valide");
        assert_eq!(generated_at.as_deref(), Some("2026-12-24T15:50:55+01:00"));
        assert_eq!(agents.len(), 2);
        assert_eq!(agents[0].status, "running");
        assert_eq!(agents[0].worktree, None);
        assert_eq!(agents[1].kind, "ssh");
        assert_eq!(agents[1].exit_code, Some(0));
        assert_eq!(agents[1].duration_s, Some(3));
    }

    #[test]
    fn parse_snapshot_invalide_erreur_explicite() {
        assert!(parse_status("{pas du json").is_err());
        assert!(parse_status(r#"{"agents": [{"task": "sans nom"}]}"#).is_err());
    }

    #[test]
    fn resolution_chemin_comme_v5() {
        let pd = Path::new(r"C:\ProgramData\Eve\data");
        // EVE_DATA_DIR gagne toujours.
        assert_eq!(
            resolve_status_path(Some(r"D:\eve-data"), None, pd, &|_| true),
            PathBuf::from(r"D:\eve-data\status.json")
        );
        // Migration faite : ProgramData.
        assert_eq!(
            resolve_status_path(None, None, pd, &|_| true),
            PathBuf::from(r"C:\ProgramData\Eve\data\status.json")
        );
        // Avant migration : dossier historique, EVE_CHAT_DIR respecté.
        assert_eq!(
            resolve_status_path(None, None, pd, &|_| false),
            PathBuf::from(r"C:\Users\Public\eve-chat\status.json")
        );
        assert_eq!(
            resolve_status_path(None, Some(r"E:\eve-chat"), pd, &|_| false),
            PathBuf::from(r"E:\eve-chat\status.json")
        );
    }
}
