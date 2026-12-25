use super::*;

// ---------------------------------------------------------------------------
// Commandes Eve Run
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum CmdState {
    Pending,
    Running,
    Success,
    Failed(i32),
}

impl CmdState {
    pub fn label(&self) -> String {
        match self {
            CmdState::Pending => "en attente".to_string(),
            CmdState::Running => "en cours".to_string(),
            CmdState::Success => "succès".to_string(),
            // 124 = timeout dur de l'exécuteur (note UI déjà
            // « timeout ») : le badge le nomme au lieu d'un code nu.
            CmdState::Failed(124) => "Échec · timeout (124)".to_string(),
            CmdState::Failed(code) => format!("Échec · code {code}"),
        }
    }
}

/// Métadonnées `.meta` affichables (T15 15c) : voie, latence de
/// prise en charge (`start_ts - enqueue_ts`) et profondeur de file
/// à l'arrivée. Chaque champ est optionnel et borné au parsing ;
/// `None` global pour les anciennes entrées sans `.meta`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunMeta {
    pub lane: Option<usize>,
    pub latency_ms: Option<i64>,
    pub queue_depth: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CommandRun {
    pub id: String,
    pub ts: Option<DateTime<FixedOffset>>,
    pub cmd: String,
    pub state: CmdState,
    pub excerpt: String,
    /// `.meta` de la commande (voie, latence, profondeur) ;
    /// `None` pour les anciennes entrées sans `.meta`.
    pub meta: Option<RunMeta>,
}

#[derive(Deserialize)]
pub(super) struct RawCommand {
    pub(super) id: String,
    pub(super) ts: Option<String>,
    pub(super) cmd: String,
}

/// Parse le journal `commands.jsonl`. Les lignes invalides sont ignorées.
pub fn parse_commands(jsonl: &str) -> Vec<(String, Option<DateTime<FixedOffset>>, String)> {
    jsonl
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() {
                return None;
            }
            serde_json::from_str::<RawCommand>(line)
                .ok()
                .map(|c| (c.id, c.ts.as_deref().and_then(parse_ts), c.cmd))
        })
        .collect()
}

/// Assemble commandes + résultats. `results` associe un id à (code de sortie
/// si terminé, extrait de sortie). Sans entrée : commande en cours.
/// Retourne les plus récentes d'abord, limitées à `limit`.
pub fn build_command_runs(
    raw: Vec<(String, Option<DateTime<FixedOffset>>, String)>,
    results: &HashMap<String, (Option<i32>, String)>,
    limit: usize,
) -> Vec<CommandRun> {
    raw.into_iter()
        .rev()
        .take(limit)
        .map(|(id, ts, cmd)| {
            let (state, excerpt) = match results.get(&id) {
                Some((Some(0), out)) => (CmdState::Success, out.clone()),
                Some((Some(code), out)) => (CmdState::Failed(*code), out.clone()),
                Some((None, out)) => (CmdState::Running, out.clone()),
                None => (CmdState::Pending, String::new()),
            };
            CommandRun {
                id,
                ts,
                cmd,
                state,
                excerpt,
                meta: None,
            }
        })
        .collect()
}

/// Extrait lisible d'une sortie de commande : dernières lignes non vides,
/// bornées en nombre de lignes et en longueur.
pub fn excerpt_of(output: &str, max_lines: usize, max_chars: usize) -> String {
    let lines: Vec<&str> = output
        .lines()
        .map(|l| l.trim_end())
        .filter(|l| !l.trim().is_empty())
        .collect();
    let start = lines.len().saturating_sub(max_lines);
    let mut text = lines[start..].join("\n");
    if text.chars().count() > max_chars {
        text = text.chars().take(max_chars).collect();
        text.push('…');
    }
    text
}
