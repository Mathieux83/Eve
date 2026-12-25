use super::*;

#[derive(Debug, Clone, PartialEq)]
pub enum AgentStatus {
    Running,
    Done,
    Failed,
    Blocked,
    Unknown(String),
}

impl AgentStatus {
    pub fn label(&self) -> &str {
        match self {
            AgentStatus::Running => "en cours",
            AgentStatus::Done => "terminé",
            AgentStatus::Failed => "échoué",
            AgentStatus::Blocked => "bloqué",
            AgentStatus::Unknown(s) => s.as_str(),
        }
    }

    pub(super) fn from_raw(s: &str) -> Self {
        match s {
            "running" => AgentStatus::Running,
            "done" => AgentStatus::Done,
            "failed" => AgentStatus::Failed,
            "blocked" => AgentStatus::Blocked,
            other => AgentStatus::Unknown(other.to_string()),
        }
    }
}

/// Nature d'une entrée du snapshot : sous-agent délégué ou session SSH
/// (addendum v4, schéma additif — défaut `Agent`, rétrocompatible).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentKind {
    #[default]
    Agent,
    Ssh,
}

impl AgentKind {
    pub(super) fn from_raw(s: &str) -> Self {
        match s {
            "ssh" => AgentKind::Ssh,
            _ => AgentKind::Agent,
        }
    }

    pub fn is_ssh(&self) -> bool {
        matches!(self, AgentKind::Ssh)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Agent {
    pub name: String,
    pub task: String,
    pub status: AgentStatus,
    pub started_at: Option<DateTime<FixedOffset>>,
    pub progress: String,
    // Champs additifs SSH (addendum v4) : absents = valeurs par défaut.
    pub kind: AgentKind,
    pub parent: Option<String>,
    pub command: Option<String>,
    pub worktree: Option<String>,
    pub branch: Option<String>,
    pub exit_code: Option<i32>,
    pub duration_s: Option<u64>,
    pub ssh_id: Option<String>,
    pub machine: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskItem {
    pub label: String,
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Snapshot {
    pub generated_at: Option<DateTime<FixedOffset>>,
    pub agents: Vec<Agent>,
    pub tasks: Vec<TaskItem>,
}

#[derive(Deserialize)]
pub(super) struct RawSnapshot {
    pub(super) generated_at: Option<String>,
    #[serde(default)]
    pub(super) agents: Vec<RawAgent>,
    #[serde(default)]
    pub(super) tasks: Vec<RawTask>,
}

#[derive(Deserialize)]
pub(super) struct RawAgent {
    pub(super) name: String,
    #[serde(default)]
    pub(super) task: String,
    #[serde(default)]
    pub(super) status: String,
    pub(super) started_at: Option<String>,
    #[serde(default)]
    pub(super) progress: String,
    #[serde(default)]
    pub(super) kind: String,
    #[serde(default)]
    pub(super) parent: Option<String>,
    #[serde(default)]
    pub(super) command: Option<String>,
    #[serde(default)]
    pub(super) worktree: Option<String>,
    #[serde(default)]
    pub(super) branch: Option<String>,
    #[serde(default)]
    pub(super) exit_code: Option<i32>,
    #[serde(default)]
    pub(super) duration_s: Option<u64>,
    #[serde(default)]
    pub(super) ssh_id: Option<String>,
    #[serde(default)]
    pub(super) machine: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct RawTask {
    pub(super) label: String,
    #[serde(default)]
    pub(super) done: bool,
}

pub(super) fn parse_ts(s: &str) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(s).ok()
}

/// Parse le snapshot de statut (`status.json`). Erreur explicite si le JSON
/// est invalide ; les champs inconnus sont ignorés.
pub fn parse_status(json: &str) -> Result<Snapshot, String> {
    let raw: RawSnapshot =
        serde_json::from_str(json).map_err(|e| format!("snapshot illisible : {e}"))?;
    Ok(Snapshot {
        generated_at: raw.generated_at.as_deref().and_then(parse_ts),
        agents: raw
            .agents
            .into_iter()
            .map(|a| Agent {
                name: a.name,
                task: a.task,
                status: AgentStatus::from_raw(&a.status),
                started_at: a.started_at.as_deref().and_then(parse_ts),
                progress: a.progress,
                kind: AgentKind::from_raw(&a.kind),
                parent: a.parent,
                command: a.command,
                worktree: a.worktree,
                branch: a.branch,
                exit_code: a.exit_code,
                duration_s: a.duration_s,
                ssh_id: a.ssh_id,
                machine: a.machine,
            })
            .collect(),
        tasks: raw
            .tasks
            .into_iter()
            .map(|t| TaskItem {
                label: t.label,
                done: t.done,
            })
            .collect(),
    })
}

#[derive(Debug, Clone, PartialEq)]
pub enum Presence {
    Online,
    Stale(i64), // âge en secondes
    Unknown,
}

/// Eve est en ligne si le snapshot a moins de 30 s (borne stricte, glossaire).
pub fn presence(generated_at: Option<DateTime<FixedOffset>>, now: DateTime<Utc>) -> Presence {
    match generated_at {
        None => Presence::Unknown,
        Some(gen) => {
            let age = now
                .signed_duration_since(gen.with_timezone(&Utc))
                .num_seconds();
            if age < 30 {
                Presence::Online
            } else {
                Presence::Stale(age)
            }
        }
    }
}

/// Horodatage relatif lisible : « à l'instant », « il y a 2 min », …
pub fn relative_time(ts: DateTime<FixedOffset>, now: DateTime<Utc>) -> String {
    let secs = now
        .signed_duration_since(ts.with_timezone(&Utc))
        .num_seconds();
    if secs < 10 {
        "à l'instant".to_string()
    } else if secs < 60 {
        format!("il y a {secs} s")
    } else if secs < 3600 {
        format!("il y a {} min", secs / 60)
    } else if secs < 86400 {
        format!("il y a {} h", secs / 3600)
    } else {
        format!("il y a {} j", secs / 86400)
    }
}

/// Durée écoulée depuis un début : « 12 s », « 3 min 20 s », « 1 h 05 ».
pub fn elapsed_label(started: DateTime<FixedOffset>, now: DateTime<Utc>) -> String {
    let secs = now
        .signed_duration_since(started.with_timezone(&Utc))
        .num_seconds()
        .max(0);
    if secs < 60 {
        format!("{secs} s")
    } else if secs < 3600 {
        format!("{} min {:02} s", secs / 60, secs % 60)
    } else {
        format!("{} h {:02}", secs / 3600, (secs % 3600) / 60)
    }
}
