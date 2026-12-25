//! Module de données d'Eve Console : parseurs purs et testables.
//! Aucune dépendance UI ici — l'interface ne fait que rendre l'état produit.

use chrono::{DateTime, FixedOffset, Utc};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;

// Configuration generique partagee avec eve-chat (dependance
// eve-chat-common, plus de miroir) : noms d'expediteur
// EVE_USER_NAME / EVE_AGENT_NAME (defauts `user` / `agent`)
// et hotes `hote:port` a defaut local. La production pose ses
// valeurs par l'environnement ; aucun nom/IP personnel en dur.
pub use eve_chat_common::{agent_name, display_name, is_agent_sender, resolve_host, user_name};
#[cfg(test)]
use eve_chat_common::{parse_sender_name, DEFAULT_AGENT_NAME, DEFAULT_USER_NAME};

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

    fn from_raw(s: &str) -> Self {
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
    fn from_raw(s: &str) -> Self {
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
struct RawSnapshot {
    generated_at: Option<String>,
    #[serde(default)]
    agents: Vec<RawAgent>,
    #[serde(default)]
    tasks: Vec<RawTask>,
}

#[derive(Deserialize)]
struct RawAgent {
    name: String,
    #[serde(default)]
    task: String,
    #[serde(default)]
    status: String,
    started_at: Option<String>,
    #[serde(default)]
    progress: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    parent: Option<String>,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    exit_code: Option<i32>,
    #[serde(default)]
    duration_s: Option<u64>,
    #[serde(default)]
    ssh_id: Option<String>,
    #[serde(default)]
    machine: Option<String>,
}

#[derive(Deserialize)]
struct RawTask {
    label: String,
    #[serde(default)]
    done: bool,
}

fn parse_ts(s: &str) -> Option<DateTime<FixedOffset>> {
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
struct RawCommand {
    id: String,
    ts: Option<String>,
    cmd: String,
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

// ---------------------------------------------------------------------------
// Chat
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct ChatMsg {
    pub id: String,
    pub from_eve: bool,
    pub ts: Option<DateTime<FixedOffset>>,
    pub text: String,
    /// Écho local pas encore confirmé par le serveur/fichier.
    pub pending: bool,
    /// Envoi échoué (affiché, renvoyable).
    pub failed: bool,
}

#[derive(Deserialize)]
struct RawChat {
    #[serde(rename = "type")]
    kind: String,
    id: Option<String>,
    from: Option<String>,
    ts: Option<String>,
    text: Option<String>,
}

/// Parse `chat.jsonl` : seuls les messages (`type = msg`) sont retenus,
/// lignes invalides ignorées. Retourne les `limit` derniers, ordre chronologique.
pub fn parse_chat(jsonl: &str, limit: usize) -> Vec<ChatMsg> {
    let mut msgs: Vec<ChatMsg> = jsonl
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() {
                return None;
            }
            let raw = serde_json::from_str::<RawChat>(line).ok()?;
            if raw.kind != "msg" {
                return None;
            }
            Some(ChatMsg {
                id: raw.id.unwrap_or_default(),
                from_eve: is_agent_sender(raw.from.as_deref().unwrap_or(""), &user_name()),
                ts: raw.ts.as_deref().and_then(parse_ts),
                text: raw.text.unwrap_or_default(),
                pending: false,
                failed: false,
            })
        })
        .collect();
    if msgs.len() > limit {
        msgs.drain(..msgs.len() - limit);
    }
    msgs
}

// ---------------------------------------------------------------------------
// T10 F1 : monitoring système Eve (eve-system.json, schéma bridge-t10)
// ---------------------------------------------------------------------------

/// Snapshot système de la VM d'Eve, parsé depuis `eve-system.json`.
/// Tous les champs sont tolérants : absent/null -> défaut, jamais de panic.
/// Schéma réel (bridge-t10) : `per_core_pct` = (number|null)[] de longueur
/// == cores (tout null au premier échantillon), `global_pct` null au
/// premier tick, `processes` nullable, `free_bytes` = f_bavail,
/// `used_bytes` = total - f_bfree.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveSystem {
    pub schema: Option<i64>,
    pub generated_at: Option<DateTime<FixedOffset>>,
    pub host: EveHost,
    pub cpu: EveCpu,
    pub memory: EveMemory,
    pub disks: Vec<EveDisk>,
    pub gpu: Option<EveGpu>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveHost {
    pub hostname: String,
    pub os: String,
    pub uptime_s: Option<u64>,
    pub processes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveCpu {
    pub cores: usize,
    pub global_pct: Option<f64>,
    pub per_core_pct: Vec<Option<f64>>,
    pub load1: Option<f64>,
    pub load5: Option<f64>,
    pub load15: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveMemory {
    pub total_kb: Option<u64>,
    pub available_kb: Option<u64>,
    pub used_kb: Option<u64>,
    pub swap_total_kb: Option<u64>,
    pub swap_free_kb: Option<u64>,
    pub mem_total_kb: Option<u64>,
    pub balloon_kb: Option<u64>,
    pub mem_available_kb: Option<u64>,
    pub mem_used_effective_pct: Option<f64>,
    pub swap_used_pct: Option<f64>,
    pub zswapped_kb: Option<u64>,
    pub zswap_kb: Option<u64>,
    pub psi_memory_some_avg60: Option<f64>,
    pub psi_cpu_some_avg60: Option<f64>,
    pub total_effective_kb: Option<u64>,
    pub used_effective_kb: Option<u64>,
    pub ram_pressure_alert: bool,
}

impl EveMemory {
    /// Total RAM réellement disponible pour la VM : MemTotal - Balloon
    /// (la part réservée par l'hôte n'est jamais comptée comme utilisée).
    pub fn ram_total_effective_kb(&self) -> Option<u64> {
        if let Some(total) = self.total_effective_kb.filter(|t| *t > 0) {
            return Some(total);
        }
        let total = self.mem_total_kb.or(self.total_kb)?;
        total
            .checked_sub(self.balloon_kb.unwrap_or(0))
            .filter(|t| *t > 0)
    }

    pub fn ram_available_kb(&self) -> Option<u64> {
        self.mem_available_kb.or(self.available_kb)
    }

    /// Utilisé effectif : jamais `used_kb / total_kb` (21 % faux sur
    /// l'exemple réel : used_kb est effectif, total_kb est le MemTotal brut).
    pub fn ram_used_effective_kb(&self) -> Option<u64> {
        if let Some(used) = self.used_effective_kb {
            return Some(used);
        }
        let total = self.ram_total_effective_kb()?;
        let available = self.ram_available_kb()?;
        Some(total.saturating_sub(available))
    }

    /// Pourcentage de la jauge RAM : `mem_used_effective_pct` du bridge,
    /// sinon recalculé sur le couple effectif (jamais le naïf balloon).
    pub fn ram_pct_effective(&self) -> Option<f64> {
        if let Some(pct) = self.mem_used_effective_pct.filter(|p| p.is_finite()) {
            return Some(pct.clamp(0.0, 100.0));
        }
        let total = self.ram_total_effective_kb().filter(|t| *t > 0)?;
        let used = self.ram_used_effective_kb()?;
        Some((used as f64 / total as f64 * 100.0).clamp(0.0, 100.0))
    }

    pub fn swap_used_kb(&self) -> Option<u64> {
        match (self.swap_total_kb, self.swap_free_kb) {
            (Some(total), Some(free)) => Some(total.saturating_sub(free)),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveDisk {
    pub mount: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
}

impl EveDisk {
    pub fn pct(&self) -> Option<f64> {
        if self.total_bytes == 0 {
            None
        } else {
            Some((self.used_bytes as f64 / self.total_bytes as f64 * 100.0).clamp(0.0, 100.0))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveGpu {
    pub name: String,
    pub usage_pct: Option<f64>,
    pub vram_used_mb: Option<u64>,
    pub vram_total_mb: Option<u64>,
    pub temp_c: Option<f64>,
}

/// Désérialiseur tolérant : `null` retombe sur le défaut du type
/// (fix review : `#[serde(default)]` seul rejetait tout le
/// snapshot sur un null de champ non-Option). Un type faux reste
/// une erreur propre.
fn de_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Deserialize, Default)]
struct RawEveSystem {
    #[serde(default)]
    schema: Option<i64>,
    #[serde(default)]
    generated_at: Option<String>,
    #[serde(default, deserialize_with = "de_null_default")]
    host: RawEveHost,
    #[serde(default, deserialize_with = "de_null_default")]
    cpu: RawEveCpu,
    #[serde(default, deserialize_with = "de_null_default")]
    memory: RawEveMemory,
    #[serde(default, deserialize_with = "de_null_default")]
    disks: Vec<RawEveDisk>,
    #[serde(default)]
    gpu: Option<RawEveGpu>,
}

#[derive(Deserialize, Default)]
struct RawEveHost {
    #[serde(default, deserialize_with = "de_null_default")]
    hostname: String,
    #[serde(default, deserialize_with = "de_null_default")]
    os: String,
    #[serde(default)]
    uptime_s: Option<u64>,
    #[serde(default)]
    processes: Option<u64>,
}

#[derive(Deserialize, Default)]
struct RawEveCpu {
    #[serde(default, deserialize_with = "de_null_default")]
    cores: usize,
    #[serde(default)]
    global_pct: Option<f64>,
    #[serde(default, deserialize_with = "de_null_default")]
    per_core_pct: Vec<Option<f64>>,
    #[serde(default)]
    load1: Option<f64>,
    #[serde(default)]
    load5: Option<f64>,
    #[serde(default)]
    load15: Option<f64>,
}

#[derive(Deserialize, Default)]
struct RawEveMemory {
    #[serde(default)]
    total_kb: Option<u64>,
    #[serde(default)]
    available_kb: Option<u64>,
    #[serde(default)]
    used_kb: Option<u64>,
    #[serde(default)]
    swap_total_kb: Option<u64>,
    #[serde(default)]
    swap_free_kb: Option<u64>,
    #[serde(default)]
    mem_total_kb: Option<u64>,
    #[serde(default)]
    balloon_kb: Option<u64>,
    #[serde(default)]
    mem_available_kb: Option<u64>,
    #[serde(default)]
    mem_used_effective_pct: Option<f64>,
    #[serde(default)]
    swap_used_pct: Option<f64>,
    #[serde(default)]
    zswapped_kb: Option<u64>,
    #[serde(default)]
    zswap_kb: Option<u64>,
    #[serde(default)]
    psi_memory_some_avg60: Option<f64>,
    #[serde(default)]
    psi_cpu_some_avg60: Option<f64>,
    #[serde(default)]
    total_effective_kb: Option<u64>,
    #[serde(default)]
    used_effective_kb: Option<u64>,
    #[serde(default, deserialize_with = "de_null_default")]
    ram_pressure_alert: bool,
}

#[derive(Deserialize, Default)]
struct RawEveDisk {
    #[serde(default, deserialize_with = "de_null_default")]
    mount: String,
    #[serde(default, deserialize_with = "de_null_default")]
    total_bytes: u64,
    #[serde(default, deserialize_with = "de_null_default")]
    used_bytes: u64,
    #[serde(default, deserialize_with = "de_null_default")]
    free_bytes: u64,
}

#[derive(Deserialize, Default)]
struct RawEveGpu {
    #[serde(default, deserialize_with = "de_null_default")]
    name: String,
    #[serde(default)]
    usage_pct: Option<f64>,
    #[serde(default)]
    vram_used_mb: Option<u64>,
    #[serde(default)]
    vram_total_mb: Option<u64>,
    #[serde(default)]
    temp_c: Option<f64>,
}

fn clean_pct(value: Option<f64>) -> Option<f64> {
    value.filter(|v| v.is_finite())
}

/// Parse `eve-system.json` (T10 F1). JSON invalide -> erreur explicite ;
/// champs absents/null tolérés (défauts), jamais de panic.
pub fn parse_eve_system(json: &str) -> Result<EveSystem, String> {
    let raw: RawEveSystem =
        serde_json::from_str(json).map_err(|e| format!("eve-system illisible : {e}"))?;
    // Schéma : absent ou 1 accepté ; tout autre rejeté proprement
    // (l'erreur remonte en system_error, jamais de lecture
    // silencieuse d'un format inconnu).
    match raw.schema {
        None | Some(1) => {}
        Some(v) => {
            return Err(format!(
                "eve-system : schéma {v} non pris en charge (attendu 1)"
            ));
        }
    }
    let per_core_pct: Vec<Option<f64>> =
        raw.cpu.per_core_pct.iter().map(|v| clean_pct(*v)).collect();
    let cores = if raw.cpu.cores > 0 {
        raw.cpu.cores
    } else {
        per_core_pct.len()
    };
    Ok(EveSystem {
        schema: raw.schema,
        generated_at: raw.generated_at.as_deref().and_then(parse_ts),
        host: EveHost {
            hostname: raw.host.hostname,
            os: raw.host.os,
            uptime_s: raw.host.uptime_s,
            processes: raw.host.processes,
        },
        cpu: EveCpu {
            cores,
            global_pct: clean_pct(raw.cpu.global_pct),
            per_core_pct,
            load1: clean_pct(raw.cpu.load1),
            load5: clean_pct(raw.cpu.load5),
            load15: clean_pct(raw.cpu.load15),
        },
        memory: EveMemory {
            total_kb: raw.memory.total_kb,
            available_kb: raw.memory.available_kb,
            used_kb: raw.memory.used_kb,
            swap_total_kb: raw.memory.swap_total_kb,
            swap_free_kb: raw.memory.swap_free_kb,
            mem_total_kb: raw.memory.mem_total_kb,
            balloon_kb: raw.memory.balloon_kb,
            mem_available_kb: raw.memory.mem_available_kb,
            mem_used_effective_pct: clean_pct(raw.memory.mem_used_effective_pct),
            swap_used_pct: clean_pct(raw.memory.swap_used_pct),
            zswapped_kb: raw.memory.zswapped_kb,
            zswap_kb: raw.memory.zswap_kb,
            psi_memory_some_avg60: clean_pct(raw.memory.psi_memory_some_avg60),
            psi_cpu_some_avg60: clean_pct(raw.memory.psi_cpu_some_avg60),
            total_effective_kb: raw.memory.total_effective_kb,
            used_effective_kb: raw.memory.used_effective_kb,
            ram_pressure_alert: raw.memory.ram_pressure_alert,
        },
        disks: raw
            .disks
            .into_iter()
            .map(|d| EveDisk {
                mount: d.mount,
                total_bytes: d.total_bytes,
                used_bytes: d.used_bytes,
                free_bytes: d.free_bytes,
            })
            .collect(),
        gpu: raw.gpu.map(|g| EveGpu {
            name: g.name,
            usage_pct: clean_pct(g.usage_pct),
            vram_used_mb: g.vram_used_mb,
            vram_total_mb: g.vram_total_mb,
            temp_c: clean_pct(g.temp_c),
        }),
    })
}

// ---------------------------------------------------------------------------
// T12 F3a : panneau Eve — `eve-info.json` et protocole `eve_file_write`
// ---------------------------------------------------------------------------

/// Plafonds de rendu `eve-info` (même discipline que T10 : un
/// snapshot adverse ne fait pas exploser l'UI). Le bridge réel
/// publie 7 fichiers, ~42 skills, ~12 outils.
const MAX_CONFIG_FILES_RENDER: usize = 16;
const MAX_SKILLS_RENDER: usize = 512;
const MAX_TOOLS_RENDER: usize = 256;
const MAX_CONFIG_CONTENT_BYTES: usize = 512 * 1024;
const MAX_CURRENT_CONTENT_BYTES: usize = 600 * 1024;

/// Tronque une chaîne à `max` caractères (frontière de caractère).
fn cap_chars(text: String, max: usize) -> String {
    if text.chars().count() <= max {
        text
    } else {
        text.chars().take(max).collect()
    }
}

/// Plafonne un contenu de fichier à 512 Kio (frontière de
/// caractère) ; retourne (contenu, plafonné ?).
fn cap_content_bytes(text: String, max: usize) -> (String, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_string(), true)
}

/// Snapshot `eve-info.json` (T12 F3a) : settings, 7 fichiers de
/// configuration allowlistés avec sha256, skills et outils de la
/// VM d'Eve. Tous les champs tolérants : absent/null -> défaut.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveInfo {
    pub schema: Option<i64>,
    pub generated_at: Option<DateTime<FixedOffset>>,
    pub settings: EveSettings,
    pub config_files: Vec<EveConfigFile>,
    pub skills: Vec<EveSkill>,
    pub tools: Vec<EveTool>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveSettings {
    pub agent_name: String,
    /// Fait runtime : `null` côté bridge -> « non renseigné ».
    pub model: Option<String>,
    pub timezone: String,
    pub proactivity: String,
    pub hostname: String,
    pub os: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveConfigFile {
    /// `path_key` de l'allowlist (agents, soul, identity, user,
    /// memory, tools, proactive) — jamais un chemin libre.
    pub key: String,
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    pub mtime: Option<DateTime<FixedOffset>>,
    pub sha256: String,
    pub content: String,
    /// Contenu tronqué côté bridge (fichier > 512 Kio) : édition
    /// désactivée pour ce fichier.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveSkill {
    pub name: String,
    pub description: String,
    pub dir: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveTool {
    pub name: String,
    pub version: String,
}

#[derive(Deserialize, Default)]
struct RawEveInfo {
    #[serde(default)]
    schema: Option<i64>,
    #[serde(default)]
    generated_at: Option<String>,
    #[serde(default, deserialize_with = "de_null_default")]
    settings: RawEveSettings,
    #[serde(default, deserialize_with = "de_null_default")]
    config_files: Vec<RawEveConfigFile>,
    #[serde(default, deserialize_with = "de_null_default")]
    skills: Vec<RawEveSkill>,
    #[serde(default, deserialize_with = "de_null_default")]
    tools: Vec<RawEveTool>,
}

#[derive(Deserialize, Default)]
struct RawEveSettings {
    #[serde(default, deserialize_with = "de_null_default")]
    agent_name: String,
    #[serde(default)]
    model: Option<String>,
    #[serde(default, deserialize_with = "de_null_default")]
    timezone: String,
    #[serde(default, deserialize_with = "de_null_default")]
    proactivity: String,
    #[serde(default, deserialize_with = "de_null_default")]
    hostname: String,
    #[serde(default, deserialize_with = "de_null_default")]
    os: String,
}

#[derive(Deserialize, Default)]
struct RawEveConfigFile {
    #[serde(default, deserialize_with = "de_null_default")]
    key: String,
    #[serde(default, deserialize_with = "de_null_default")]
    name: String,
    #[serde(default, deserialize_with = "de_null_default")]
    path: String,
    #[serde(default, deserialize_with = "de_null_default")]
    size_bytes: u64,
    #[serde(default)]
    mtime: Option<String>,
    #[serde(default, deserialize_with = "de_null_default")]
    sha256: String,
    #[serde(default, deserialize_with = "de_null_default")]
    content: String,
    #[serde(default, deserialize_with = "de_null_default")]
    truncated: bool,
}

#[derive(Deserialize, Default)]
struct RawEveSkill {
    #[serde(default, deserialize_with = "de_null_default")]
    name: String,
    #[serde(default, deserialize_with = "de_null_default")]
    description: String,
    #[serde(default, deserialize_with = "de_null_default")]
    dir: String,
}

#[derive(Deserialize, Default)]
struct RawEveTool {
    #[serde(default, deserialize_with = "de_null_default")]
    name: String,
    #[serde(default, deserialize_with = "de_null_default")]
    version: String,
}

/// Parse `eve-info.json` (T12 F3a). JSON invalide -> erreur
/// explicite ; schéma absent ou 1 accepté, tout autre rejeté
/// proprement ; champs absents/null tolérés (défauts), jamais de
/// panic. Plafonds de rendu appliqués (fichiers, skills, outils,
/// contenus et textes).
pub fn parse_eve_info(json: &str) -> Result<EveInfo, String> {
    let raw: RawEveInfo =
        serde_json::from_str(json).map_err(|e| format!("eve-info illisible : {e}"))?;
    match raw.schema {
        None | Some(1) => {}
        Some(v) => {
            return Err(format!(
                "eve-info : schéma {v} non pris en charge (attendu 1)"
            ));
        }
    }
    let mut skills: Vec<EveSkill> = raw
        .skills
        .into_iter()
        .take(MAX_SKILLS_RENDER)
        .map(|s| EveSkill {
            name: cap_chars(s.name, 256),
            description: cap_chars(s.description, 1000),
            dir: cap_chars(s.dir, 256),
        })
        .collect();
    skills.sort_by_key(|s| s.name.to_lowercase());
    Ok(EveInfo {
        schema: raw.schema,
        generated_at: raw.generated_at.as_deref().and_then(parse_ts),
        settings: EveSettings {
            agent_name: cap_chars(raw.settings.agent_name, 256),
            model: raw
                .settings
                .model
                .map(|m| cap_chars(m, 256))
                .filter(|m| !m.trim().is_empty()),
            timezone: cap_chars(raw.settings.timezone, 128),
            proactivity: cap_chars(raw.settings.proactivity, 4096),
            hostname: cap_chars(raw.settings.hostname, 256),
            os: cap_chars(raw.settings.os, 512),
        },
        config_files: raw
            .config_files
            .into_iter()
            .take(MAX_CONFIG_FILES_RENDER)
            .map(|f| {
                let (content, capped) = cap_content_bytes(f.content, MAX_CONFIG_CONTENT_BYTES);
                EveConfigFile {
                    key: cap_chars(f.key, 64),
                    name: cap_chars(f.name, 256),
                    path: cap_chars(f.path, 512),
                    size_bytes: f.size_bytes,
                    mtime: f.mtime.as_deref().and_then(parse_ts),
                    sha256: cap_chars(f.sha256, 128),
                    content,
                    truncated: f.truncated || capped,
                }
            })
            .collect(),
        skills,
        tools: raw
            .tools
            .into_iter()
            .take(MAX_TOOLS_RENDER)
            .map(|t| EveTool {
                name: cap_chars(t.name, 128),
                version: cap_chars(t.version, 256),
            })
            .collect(),
    })
}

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
struct RawEveCommandResult {
    #[serde(rename = "type")]
    kind: String,
    id: Option<String>,
    #[serde(default)]
    exit: Option<i32>,
    #[serde(default)]
    stdout: String,
    #[serde(default)]
    stderr: String,
    #[serde(default)]
    duration_ms: u64,
    #[serde(default)]
    truncated: bool,
    #[serde(default)]
    error: Option<String>,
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
struct RawEveCommandHistory {
    id: Option<String>,
    #[serde(default)]
    ts: Option<String>,
    cmd: Option<String>,
    #[serde(default)]
    exit: Option<i32>,
    #[serde(default)]
    duration_ms: u64,
    #[serde(default)]
    truncated: bool,
    #[serde(default)]
    stdout: String,
    #[serde(default)]
    stderr: String,
    #[serde(default)]
    error: Option<String>,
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

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SourceKind {
    Status,
    Commands,
    Chat,
    Results,
    EveSystem,
    EveInfo,
    EveCommands,
    Other,
}

/// À quelle source appartient un chemin modifié ? Sert au watcher pour ne
/// relire que ce qui a changé.
pub fn classify_path(path: &Path) -> SourceKind {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if name == "status.json" {
        return SourceKind::Status;
    }
    if name == "commands.jsonl" {
        return SourceKind::Commands;
    }
    if name == "chat.jsonl" {
        return SourceKind::Chat;
    }
    if name == "eve-system.json" {
        return SourceKind::EveSystem;
    }
    if name == "eve-info.json" {
        return SourceKind::EveInfo;
    }
    if name == "eve-commands.jsonl" {
        return SourceKind::EveCommands;
    }
    let in_results = path
        .parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_lowercase() == "results")
        .unwrap_or(false);
    if in_results && (name.ends_with(".exit") || name.ends_with(".txt")) {
        return SourceKind::Results;
    }
    SourceKind::Other
}

// ---------------------------------------------------------------------------
// v3 : protocole chat WebSocket (enveloppes du serveur Eve Chat v2)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum WsEvent {
    History(Vec<ChatMsg>),
    Msg(ChatMsg),
    TypingEve,
    Presence { eve: bool, client: bool },
    EveFileWriteResult(EveFileWriteResult),
    EveCommandResult(EveCommandResult),
    Ignored,
}

#[derive(Deserialize)]
struct RawEnvelope {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    messages: Vec<RawChatMsg>,
    id: Option<String>,
    ts: Option<String>,
    from: Option<String>,
    text: Option<String>,
    eve: Option<bool>,
    client: Option<bool>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    new_sha256: Option<String>,
    #[serde(default)]
    mtime: Option<String>,
    #[serde(default)]
    backup_name: Option<String>,
    #[serde(default)]
    current_content: Option<String>,
    #[serde(default)]
    current_sha256: Option<String>,
    #[serde(default)]
    current_truncated: Option<bool>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Deserialize)]
struct RawChatMsg {
    id: Option<String>,
    ts: Option<String>,
    from: Option<String>,
    text: Option<String>,
}

fn raw_to_chat(m: &RawChatMsg) -> Option<ChatMsg> {
    let id = m.id.clone().filter(|i| !i.is_empty())?;
    let text = m.text.clone()?;
    let from = m
        .from
        .as_deref()
        .filter(|f| !f.is_empty() && *f != "system")?;
    let from_eve = is_agent_sender(from, &user_name());
    Some(ChatMsg {
        id,
        from_eve,
        ts: m.ts.as_deref().and_then(parse_ts),
        text,
        pending: false,
        failed: false,
    })
}

/// Parse une enveloppe WebSocket du serveur de chat. Les types inconnus
/// (dont `status`, réservé au bridge) donnent `Ignored`.
pub fn parse_ws_envelope(json: &str) -> Result<WsEvent, String> {
    let raw: RawEnvelope =
        serde_json::from_str(json).map_err(|e| format!("enveloppe illisible : {e}"))?;
    Ok(match raw.kind.as_str() {
        "history" => WsEvent::History(raw.messages.iter().filter_map(raw_to_chat).collect()),
        "msg" => {
            let body = RawChatMsg {
                id: raw.id.clone(),
                ts: raw.ts.clone(),
                from: raw.from.clone(),
                text: raw.text.clone(),
            };
            match raw_to_chat(&body) {
                Some(m) => WsEvent::Msg(m),
                None => return Err("enveloppe msg incomplète".to_string()),
            }
        }
        "typing" => {
            if is_agent_sender(raw.from.as_deref().unwrap_or(""), &user_name()) {
                WsEvent::TypingEve
            } else {
                WsEvent::Ignored
            }
        }
        "presence" => match (raw.eve, raw.client) {
            (Some(eve), Some(client)) => WsEvent::Presence { eve, client },
            _ => return Err("enveloppe presence incomplète".to_string()),
        },
        "eve_file_write_result" => {
            let id = raw.id.clone().filter(|i| !i.is_empty());
            let status = match raw.status.as_deref() {
                // "pending" : STATUS_PENDING du protocole eve-chat (common).
                Some("pending") => Some(EveWriteStatus::Pending),
                Some("ok") => Some(EveWriteStatus::Ok),
                Some("conflict") => Some(EveWriteStatus::Conflict),
                Some("error") => Some(EveWriteStatus::Error),
                _ => None,
            };
            match (id, status) {
                (Some(id), Some(status)) => {
                    // Un conflit sans version VM complete (contenu
                    // + sha) est rejete : le dialogue Recharger ne
                    // doit jamais viser un tampon vide.
                    if status == EveWriteStatus::Conflict
                        && (raw.current_content.is_none()
                            || raw.current_sha256.as_deref().is_none_or(str::is_empty))
                    {
                        return Err(
                            "enveloppe eve_file_write_result incomplète : conflit sans version VM"
                                .to_string(),
                        );
                    }
                    let (current_content, capped) = match raw.current_content.clone() {
                        Some(c) => {
                            let (c, capped) = cap_content_bytes(c, MAX_CURRENT_CONTENT_BYTES);
                            (Some(c), capped)
                        }
                        None => (None, false),
                    };
                    WsEvent::EveFileWriteResult(EveFileWriteResult {
                        id,
                        status,
                        new_sha256: raw.new_sha256.clone().map(|s| cap_chars(s, 128)),
                        mtime: raw.mtime.clone().map(|s| cap_chars(s, 64)),
                        backup_name: raw.backup_name.clone().map(|s| cap_chars(s, 256)),
                        current_content,
                        current_sha256: raw.current_sha256.clone().map(|s| cap_chars(s, 128)),
                        // Le plafond app compte comme tronque : un
                        // contenu plafonne ne doit jamais etre
                        // recharge comme complet puis reenregistre.
                        current_truncated: raw.current_truncated.unwrap_or(false) || capped,
                        error: raw.error.clone().map(|s| cap_chars(s, 512)),
                    })
                }
                _ => return Err("enveloppe eve_file_write_result incomplète".to_string()),
            }
        }
        "eve_command_result" => WsEvent::EveCommandResult(parse_eve_command_result(json)?),
        _ => WsEvent::Ignored,
    })
}

/// Enveloppe `msg` sortante (rôle client : le serveur attribue l'expéditeur).
pub fn build_msg_envelope(id: &str, ts_rfc3339: &str, text: &str) -> String {
    serde_json::json!({
        "type": "msg",
        "id": id,
        "ts": ts_rfc3339,
        "from": user_name(),
        "text": text,
    })
    .to_string()
}

pub fn build_typing_envelope() -> String {
    serde_json::json!({ "type": "typing", "from": user_name() }).to_string()
}

/// Enveloppe `eve_file_write` sortante (T12 F3a) : `path_key` est
/// une clé de l'allowlist des 7 fichiers, jamais un chemin libre.
pub fn build_eve_file_write_envelope(
    id: &str,
    path_key: &str,
    content: &str,
    base_sha256: &str,
) -> String {
    serde_json::json!({
        "type": "eve_file_write",
        "id": id,
        "path_key": path_key,
        "content": content,
        "base_sha256": base_sha256,
    })
    .to_string()
}

/// Enveloppe `eve_command` sortante : commande bash non
/// interactive executee par le bridge sur la VM d'Eve.
pub fn build_eve_command_envelope(id: &str, cmd: &str) -> String {
    serde_json::json!({
        "type": "eve_command",
        "id": id,
        "cmd": cmd,
    })
    .to_string()
}

/// Enveloppe `eve_command_cancel` sortante : arret de la
/// commande `id` en cours (bouton Arrêter, aucun timeout).
pub fn build_eve_command_cancel_envelope(id: &str) -> String {
    serde_json::json!({
        "type": "eve_command_cancel",
        "id": id,
    })
    .to_string()
}

/// Fusionne deux listes de messages : déduplication par id (repli
/// expéditeur+horodatage+texte si id vide), ordre chronologique, derniers
/// `limit` conservés. Sert à l'écho local confirmé par l'historique/fichier.
pub fn merge_messages(
    existing: Vec<ChatMsg>,
    incoming: Vec<ChatMsg>,
    limit: usize,
) -> Vec<ChatMsg> {
    fn key(m: &ChatMsg) -> String {
        if !m.id.is_empty() {
            format!("id:{}", m.id)
        } else {
            format!(
                "fb:{}:{}:{}",
                m.from_eve,
                m.ts.map(|t| t.timestamp_millis()).unwrap_or(0),
                m.text
            )
        }
    }
    // La version entrante (confirmée serveur/fichier) remplace l'écho
    // local en attente de même clé ; l'ordre suit la première occurrence.
    let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut all: Vec<(usize, ChatMsg)> = Vec::new();
    for (seq, m) in existing.into_iter().chain(incoming).enumerate() {
        let k = key(&m);
        match index.get(&k) {
            Some(&pos) => {
                let first_seq = all[pos].0;
                all[pos] = (first_seq, m);
            }
            None => {
                index.insert(k, all.len());
                all.push((seq, m));
            }
        }
    }
    all.sort_by(|a, b| {
        let ta = a.1.ts.map(|t| t.timestamp_millis()).unwrap_or(i64::MAX);
        let tb = b.1.ts.map(|t| t.timestamp_millis()).unwrap_or(i64::MAX);
        ta.cmp(&tb).then(a.0.cmp(&b.0))
    });
    let mut msgs: Vec<ChatMsg> = all.into_iter().map(|(_, m)| m).collect();
    if msgs.len() > limit {
        msgs.drain(..msgs.len() - limit);
    }
    msgs
}

// ---------------------------------------------------------------------------
// v3 : validation stricte des lignes de commande (garde-fou exécuteur)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct CommandLine {
    pub id: String,
    pub ts: Option<DateTime<FixedOffset>>,
    pub cmd: String,
    pub cwd: Option<String>,
    /// Affinité de voie (ticket 15a) : nom du worker demandeur, additif.
    pub lane: Option<String>,
    /// Tags additifs (ticket 15a) : `git:<repo>`, `heavy`, `net`, inconnus ignorés.
    pub tags: Vec<String>,
}

/// Un id sûr pour nommer des fichiers résultats : alphanumérique, `-`, `_`.
pub fn valid_command_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

#[derive(Deserialize)]
struct RawCommandLine {
    id: String,
    ts: Option<String>,
    cmd: String,
    cwd: Option<String>,
    // Additifs 15a : absents = défauts ; champs inconnus ignorés par serde
    // (rétrocompatibilité ascendante, un ancien exécuteur lit aussi ces lignes).
    #[serde(default)]
    lane: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
}

/// Bornes 15a : lane/tags ≤ 64 caractères, sans caractère de contrôle.
fn valid_lane_or_tag(value: &str) -> bool {
    !value.is_empty() && value.chars().count() <= 64 && !value.chars().any(|c| c.is_control())
}

/// Valide une ligne de `commands.jsonl` avant toute exécution.
pub fn parse_command_line(line: &str) -> Result<CommandLine, String> {
    let raw: RawCommandLine =
        serde_json::from_str(line.trim()).map_err(|e| format!("JSON invalide : {e}"))?;
    if !valid_command_id(&raw.id) {
        return Err(format!("id de commande refusé : {:?}", raw.id));
    }
    if raw.cmd.trim().is_empty() {
        return Err("commande vide refusée".to_string());
    }
    // Validation bornée 15a : un tag mal formé ne doit jamais faire
    // exécuter une commande sans son mutex (`git:` sans repo = invalide).
    if let Some(lane) = &raw.lane {
        if !valid_lane_or_tag(lane) {
            return Err(format!("lane refusée : {lane:?}"));
        }
    }
    if raw.tags.len() > 8 {
        return Err(format!("trop de tags : {} > 8", raw.tags.len()));
    }
    let mut git_tags = 0usize;
    for tag in &raw.tags {
        if !valid_lane_or_tag(tag) {
            return Err(format!("tag refusé : {tag:?}"));
        }
        if let Some(repo) = tag_git_repo(tag) {
            git_tags += 1;
            if repo.trim().is_empty() {
                return Err("tag git: sans repo refusé".to_string());
            }
        }
    }
    if git_tags > 1 {
        return Err("plusieurs tags git: refusés (un seul repo par commande)".to_string());
    }
    Ok(CommandLine {
        id: raw.id,
        ts: raw.ts.as_deref().and_then(parse_ts),
        cmd: raw.cmd,
        cwd: raw.cwd.filter(|c| !c.trim().is_empty()),
        lane: raw.lane,
        tags: raw.tags,
    })
}

/// Repo d'un tag `git:<repo>` : préfixe reconnu insensible à la casse
/// (`GIT:Eve` accepté, revue 15a) ; le repo garde sa casse d'origine.
fn tag_git_repo(tag: &str) -> Option<&str> {
    tag.get(..4)
        .filter(|prefix| prefix.eq_ignore_ascii_case("git:"))
        .map(|_| &tag[4..])
}

/// Repo du tag `git:<repo>` (unique, validé au parsing), si présent.
pub fn git_repo_tag(line: &CommandLine) -> Option<&str> {
    line.tags
        .iter()
        .find_map(|t| tag_git_repo(t))
        .map(|repo| repo.trim())
        .filter(|repo| !repo.is_empty())
}

/// Commande lourde : tag explicite `heavy` seul (casse insensible ;
/// défaut spec 15a, pas d'heuristique automatique non demandée).
pub fn is_heavy(line: &CommandLine) -> bool {
    line.tags.iter().any(|t| t.eq_ignore_ascii_case("heavy"))
}

/// Commande réseau : tag `net` (casse insensible), ou `gh` détecté.
pub fn is_net(line: &CommandLine) -> bool {
    line.tags.iter().any(|t| t.eq_ignore_ascii_case("net")) || is_gh(line)
}

/// Premier token exécutable de chaque segment d'une commande PowerShell.
/// Segments séparés par `;`, `|`, `&`, retours ligne et accolades, hors
/// chaînes quotées. Un token quoté en tête de segment est l'exécutable
/// (`& 'C:\...\gh.exe' pr list`) ; un mot dans une chaîne en argument
/// (`Write-Output 'git status'`) n'est jamais en tête, donc pas de faux
/// positif évident. Borné : pas un parseur PowerShell complet (here-strings
/// et substitutions complexes peuvent échapper, le tag explicite reste la
/// voie sûre).
/// Segments bruts d'une commande PowerShell : séparés par `;`, `|`, `&`,
/// retours ligne et accolades, hors chaînes quotées.
fn segments(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut segment = String::new();
    let mut quote: Option<char> = None;
    let mut chars = cmd.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                segment.push(c);
                if c == q {
                    if q == '\'' && chars.peek() == Some(&'\'') {
                        segment.push(chars.next().unwrap());
                    } else {
                        quote = None;
                    }
                }
            }
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    segment.push(c);
                }
                ';' | '|' | '\n' | '{' | '}' => out.push(std::mem::take(&mut segment)),
                '&' => {
                    if chars.peek() == Some(&'&') {
                        chars.next();
                        out.push(std::mem::take(&mut segment));
                    } else if segment.trim().is_empty() {
                        segment.push(c); // opérateur d'appel en tête
                    } else {
                        out.push(std::mem::take(&mut segment));
                    }
                }
                _ => segment.push(c),
            },
        }
    }
    out.push(segment);
    out
}

/// Texte d'invocation d'un segment : trim, opérateur d'appel `&` retiré,
/// affectation en tête (`$x = git ...`) regardée après le `=`.
fn segment_text(segment: &str) -> String {
    let text = segment.trim().trim_start_matches(['&', '(', ')']).trim();
    let mut text = text;
    while let Some((lhs, rhs)) = text.split_once('=') {
        let lhs = lhs.trim();
        if lhs.starts_with('$') && !lhs.contains(char::is_whitespace) {
            text = rhs.trim();
        } else {
            break;
        }
    }
    text.to_string()
}

/// Tokens d'un texte d'invocation, quotes simples/doubles retirées
/// (`''` échappé en chaîne simple). Borné : pas un parseur PowerShell.
fn shell_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == q {
                    if q == '\'' && chars.peek() == Some(&'\'') {
                        chars.next();
                        cur.push('\'');
                    } else {
                        quote = None;
                    }
                } else {
                    cur.push(c);
                }
            }
            None => match c {
                '\'' | '"' => quote = Some(c),
                c if c.is_whitespace() => {
                    if !cur.is_empty() {
                        tokens.push(std::mem::take(&mut cur));
                    }
                }
                _ => cur.push(c),
            },
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

/// Textes d'invocation d'un segment, sous-invocation dépliée :
/// `cmd /c git ...` et `powershell -Command "git ..."` donnent aussi le
/// texte intérieur (revue 15a : détection et cible sur le vrai repo).
fn invocation_texts(segment: &str) -> Vec<String> {
    let text = segment_text(segment);
    let mut out = vec![text.clone()];
    let tokens = shell_tokens(&text);
    if let Some(head) = tokens.first() {
        if matches!(exe_name(head).as_str(), "cmd" | "powershell" | "pwsh") {
            if let Some(pos) = tokens
                .iter()
                .position(|t| matches!(t.to_lowercase().as_str(), "/c" | "-command" | "-c"))
            {
                let inner = tokens[pos + 1..].join(" ");
                for inner_segment in segments(&inner) {
                    out.extend(invocation_texts(&inner_segment));
                }
            }
        }
    }
    out
}

fn segment_heads(cmd: &str) -> Vec<String> {
    let mut heads = Vec::new();
    for segment in segments(cmd) {
        for text in invocation_texts(&segment) {
            if let Some(head) = shell_tokens(&text).into_iter().next() {
                heads.push(head);
            }
        }
    }
    heads
}

/// Nom d'exécutable normalisé d'une tête de segment (`...\gh.exe` -> `gh`).
fn exe_name(head: &str) -> String {
    let base = head.rsplit(['\\', '/']).next().unwrap_or(head);
    let lower = base.trim_matches(['"', '\'']).to_lowercase();
    lower
        .strip_suffix(".exe")
        .map(str::to_string)
        .unwrap_or(lower)
}

fn invokes(line: &CommandLine, exe: &str) -> bool {
    segment_heads(&line.cmd)
        .iter()
        .any(|head| exe_name(head) == exe)
}

/// La commande invoque-t-elle `git` en tête d'un segment ? (amendement 3)
pub fn is_git(line: &CommandLine) -> bool {
    invokes(line, "git")
}

/// La commande invoque-t-elle `gh` en tête d'un segment ? (amendement 4)
pub fn is_gh(line: &CommandLine) -> bool {
    invokes(line, "gh")
}

/// Résout une cible de chemin (absolue, ou relative au `cwd`).
/// Variable (`$x`, `%VAR%`) ou relatif sans `cwd` : inconnue (`None`,
/// mutex global prudent côté appelant).
fn resolve_target(raw: &str, cwd: Option<&str>) -> Option<String> {
    let raw = raw.trim().trim_matches(['"', '\'']);
    if raw.is_empty()
        || raw.contains('$')
        || raw.contains('%')
        || raw == "~"
        || raw.starts_with("~\\")
        || raw.starts_with("~/")
    {
        return None;
    }
    let bytes = raw.as_bytes();
    let absolute = raw.starts_with("\\\\")
        || raw.starts_with('/')
        || (bytes.len() >= 3 && bytes[1] == b':' && matches!(bytes[2], b'\\' | b'/'));
    if absolute {
        Some(raw.to_string())
    } else {
        cwd.map(|c| format!("{c}\\{raw}"))
    }
}

/// Cibles explicites d'une invocation git (options globales
/// seulement, avant la sous-commande : `git log -C` n'est pas une
/// cible). `None` externe = pas d'option, `None` interne = cible
/// inexploitable. Sémantique git (ronde 3) : chaque `-C` répété est
/// relatif au précédent (chaîne résolue depuis le `cwd`), et un
/// `--git-dir`/`--work-tree` relatif s'interprète après cette chaîne,
/// même placé avant elle. `--work-tree` et `--git-dir` combinés
/// donnent deux cibles (les deux sont sérialisées) ; un seul des
/// deux laisse git découvrir l'autre moitié depuis le répertoire
/// effectif (chaîne `-C`/`cd` suivi), ajouté comme cible ; la
/// dernière occurrence de chaque drapeau gagne.
fn git_explicit_targets(tokens: &[String], cwd: Option<&str>) -> Option<Vec<Option<String>>> {
    let mut effective: Option<String> = cwd.map(str::to_string);
    let mut seen_c = false;
    let mut git_dir: Option<Option<String>> = None;
    let mut work_tree: Option<Option<String>> = None;
    let mut i = 1;
    while i < tokens.len() {
        let tok = &tokens[i];
        if !tok.starts_with('-') || tok == "--" {
            break;
        }
        let lower = tok.to_lowercase();
        if tok == "-C" {
            seen_c = true;
            effective = tokens
                .get(i + 1)
                .and_then(|v| resolve_target(v, effective.as_deref()));
            i += 1;
        } else if let Some(rest) = tok.strip_prefix("-C").filter(|r| !r.is_empty()) {
            seen_c = true;
            effective = resolve_target(rest, effective.as_deref());
        } else if lower == "--git-dir" || lower == "--work-tree" {
            let slot = if lower == "--git-dir" {
                &mut git_dir
            } else {
                &mut work_tree
            };
            *slot = Some(tokens.get(i + 1).cloned());
            i += 1;
        } else if let Some((flag, _)) = ["--git-dir=", "--work-tree="]
            .iter()
            .find_map(|f| lower.strip_prefix(f).map(|rest| (*f, rest)))
        {
            let raw = tok[flag.len()..].to_string();
            if flag == "--git-dir=" {
                git_dir = Some(Some(raw));
            } else {
                work_tree = Some(Some(raw));
            }
        } else if matches!(lower.as_str(), "-c" | "--namespace" | "--super-prefix") {
            // Options globales à valeur séparée : sauter la valeur.
            i += 1;
        }
        i += 1;
    }
    if !seen_c && git_dir.is_none() && work_tree.is_none() {
        return None;
    }
    let both_flags = git_dir.is_some() && work_tree.is_some();
    let mut targets: Vec<Option<String>> = Vec::new();
    if let Some(raw) = work_tree {
        targets.push(raw.and_then(|v| resolve_target(&v, effective.as_deref())));
    }
    if let Some(raw) = git_dir {
        targets.push(
            raw.and_then(|v| resolve_target(&v, effective.as_deref()))
                .map(|p| strip_dot_git(&p)),
        );
    }
    if !both_flags {
        targets.push(effective);
    }
    Some(targets)
}

fn strip_dot_git(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    match trimmed.rsplit_once(['\\', '/']) {
        Some((parent, last)) if last.eq_ignore_ascii_case(".git") => parent.to_string(),
        _ => trimmed.to_string(),
    }
}

/// Retire un suffixe `.git` insensible à la casse (`Eve.GIT` -> `Eve`) :
/// le tag `git:Eve.GIT` et le repo `Eve` partagent la clé `repo:eve`.
fn strip_dot_git_suffix(base: &str) -> &str {
    // Comparaison d'octets ASCII (ronde 3) : slicer `base[len-4..]`
    // paniquait sur un basename multi-octet (`€abc`, 6 octets). Si les
    // 4 derniers octets sont `.git`, `len-4` est une frontière de
    // caractère (le `.` est ASCII) et le slice final est sûr.
    let bytes = base.as_bytes();
    if bytes.len() > 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".git") {
        &base[..base.len() - 4]
    } else {
        base
    }
}

/// `-StackName` présent (forme séparée, `:` ou `=`) : pile nommée
/// inconnue de nous, le répertoire résultant est inconnu (global
/// prudent, ronde 3).
fn has_stack_name(tokens: &[String]) -> bool {
    tokens.iter().any(|t| {
        let lower = t.to_lowercase();
        lower == "-stackname"
            || lower.starts_with("-stackname:")
            || lower.starts_with("-stackname=")
    })
}

/// Argument d'un `cd`/`Set-Location`/`Push-Location` (flags
/// `-LiteralPath`/`-Path` sautés), résolu contre le répertoire
/// courant suivi. `cd -` (retour PS), l'absence d'argument
/// (domicile) et `-StackName` sont inconnus : mutex global prudent.
fn cd_target(tokens: &[String], cwd: Option<&str>) -> Option<String> {
    if has_stack_name(tokens) {
        return None;
    }
    let mut i = 1;
    while i < tokens.len() {
        let tok = &tokens[i];
        if tok.starts_with('-') {
            i += 1;
            continue;
        }
        return resolve_target(tok, cwd).map(|p| normalize_lexical(&p));
    }
    None
}

/// Cibles repo de chaque invocation git de la commande, dans l'ordre.
/// Le répertoire courant est suivi segment par segment (revue ronde 2) :
/// `cd`/`Set-Location` successifs et `git -C` relatif se résolvent
/// contre le courant suivi, jamais contre le `cwd` initial seul ;
/// `Push-Location`/`pushd` empilent le courant, `Pop-Location`/`popd`
/// le restaurent (pop sans push = courant inconnu, mutex global
/// prudent). Option explicite git prioritaire, sinon courant suivi.
/// `None` externe = aucune invocation git ; `None` interne = inconnue.
fn git_target_paths(line: &CommandLine) -> Option<Vec<Option<String>>> {
    let mut targets: Vec<Option<String>> = Vec::new();
    let mut current: Option<String> = line.cwd.clone();
    let mut stack: Vec<Option<String>> = Vec::new();
    for segment in segments(&line.cmd) {
        for text in invocation_texts(&segment) {
            let tokens = shell_tokens(&text);
            let Some(head) = tokens.first() else { continue };
            match exe_name(head).as_str() {
                "cd" | "set-location" | "sl" => {
                    current = cd_target(&tokens, current.as_deref());
                }
                "pushd" | "push-location" => {
                    stack.push(current.clone());
                    current = cd_target(&tokens, current.as_deref());
                }
                "popd" | "pop-location" => {
                    current = if has_stack_name(&tokens) {
                        None
                    } else {
                        stack.pop().unwrap_or(None)
                    };
                }
                "git" => match git_explicit_targets(&tokens, current.as_deref()) {
                    Some(explicit) => targets.extend(explicit),
                    None => targets.push(current.clone()),
                },
                _ => {}
            }
        }
    }
    if targets.is_empty() {
        None
    } else {
        Some(targets)
    }
}

/// Normalisation lexicale d'un chemin Windows : `/` -> `\\`, `.` retiré,
/// `..` résolu sans toucher le disque (chemin inexistant).
fn normalize_lexical(path: &str) -> String {
    let unified = path.replace('/', "\\");
    let unc = unified.starts_with("\\\\");
    let mut parts: Vec<&str> = Vec::new();
    for part in unified.split('\\') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.len() > 1 {
                    parts.pop();
                }
            }
            _ => parts.push(part),
        }
    }
    let joined = parts.join("\\");
    if unc {
        format!("\\\\{joined}")
    } else {
        joined
    }
}

/// Racine repo d'un chemin : canonicalize si le chemin existe (résout
/// jonction/symlink/`..`), remontée bornée jusqu'à l'ancêtre portant
/// `.git` (fichier de worktree ou dossier) ; sinon chemin normalisé.
/// Retourne (racine normalisée minuscules, basename minuscules).
fn repo_root(raw: &str) -> Option<(String, String)> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let lexical = normalize_lexical(raw);
    if lexical.is_empty() {
        return None;
    }
    let canon = |p: &std::path::Path| -> Option<String> {
        std::fs::canonicalize(p).ok().map(|c| {
            c.to_string_lossy()
                .trim_start_matches(r"\\?\")
                .trim_end_matches('\\')
                .to_string()
        })
    };
    let start = canon(std::path::Path::new(&lexical)).unwrap_or(lexical);
    let mut root = start.clone();
    for ancestor in std::path::Path::new(&start).ancestors().take(32) {
        if ancestor.join(".git").exists() {
            root = canon(ancestor).unwrap_or_else(|| ancestor.to_string_lossy().to_string());
            break;
        }
    }
    let root = root.trim_end_matches('\\').to_lowercase();
    if root.is_empty() {
        return None;
    }
    let basename = strip_dot_git_suffix(root.rsplit('\\').next().unwrap_or(&root)).to_string();
    Some((root, basename))
}

/// Clé repo déduite du `cwd` : racine repo normalisée (voir `repo_root`).
/// Deux sous-dossiers du même worktree partagent la clé, deux worktrees
/// distincts gardent des clés distinctes (index.lock par worktree).
pub fn repo_key_from_cwd(cwd: Option<&str>) -> Option<String> {
    repo_root(cwd?).map(|(root, _)| root)
}

/// Ensemble de clés de mutex git d'une commande (revue 15a) : tag
/// normalisé (`repo:<basename minuscules>`, plus `path:<racine>` si le
/// tag est un chemin), racine déduite de chaque cible git (`-C`, `cd`,
/// sinon `cwd`) et racine du `cwd` — un git tagué `git:Eve` et un git
/// non tagué `cwd=...\\Eve` (ou sous-dossier) partagent `repo:eve` et se
/// sérialisent. Même basename sur deux repos distincts = sérialisation
/// prudente acceptée. Cible inconnue = clé `global` (sérialise contre
/// tout git). Vide = pas de mutex git.
pub fn git_mutex_keys(line: &CommandLine) -> Vec<String> {
    let tag = git_repo_tag(line);
    let targets = git_target_paths(line);
    if tag.is_none() && targets.is_none() {
        return Vec::new();
    }
    let mut keys: Vec<String> = Vec::new();
    let mut push = |key: String| {
        if !keys.contains(&key) {
            keys.push(key);
        }
    };
    if let Some(repo) = tag {
        let repo = repo.trim().trim_end_matches(['\\', '/']);
        let base = repo.rsplit(['\\', '/']).next().unwrap_or(repo);
        let base = strip_dot_git_suffix(base).to_lowercase();
        if !base.is_empty() {
            push(format!("repo:{base}"));
        }
        if repo.contains(['\\', '/']) {
            if let Some((root, _)) = repo_root(repo) {
                push(format!("path:{root}"));
            }
        }
    }
    let mut paths: Vec<Option<String>> = targets.unwrap_or_default();
    if line.cwd.is_some() {
        paths.push(line.cwd.clone());
    }
    for path in paths {
        match path.as_deref().and_then(repo_root) {
            Some((root, basename)) => {
                push(format!("repo:{basename}"));
                push(format!("path:{root}"));
            }
            // Cible inconnue : global seulement sans tag (le tag identifie
            // déjà le repo, pas de sérialisation contre tout git).
            None if tag.is_none() => push("global".to_string()),
            None => {}
        }
    }
    keys
}

/// Deux ensembles de clés git sont-ils en conflit ? Intersection, ou
/// `global` d'un côté face à un git de l'autre.
pub fn git_keys_conflict(a: &[String], b: &[String]) -> bool {
    !a.is_empty()
        && !b.is_empty()
        && (a.iter().any(|k| k == "global" || b.contains(k)) || b.iter().any(|k| k == "global"))
}

/// Sépare les lignes valides des erreurs (lignes vides ignorées).
#[cfg(test)]
pub fn parse_command_lines(jsonl: &str) -> (Vec<CommandLine>, Vec<String>) {
    let mut valid = Vec::new();
    let mut errors = Vec::new();
    for line in jsonl.lines() {
        if line.trim().is_empty() {
            continue;
        }
        match parse_command_line(line) {
            Ok(c) => valid.push(c),
            Err(e) => errors.push(e),
        }
    }
    (valid, errors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::path::PathBuf;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 20, 22, 0, 0).unwrap()
    }

    fn ts(s: &str) -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339(s).unwrap()
    }
    #[test]
    fn parse_status_champs_ssh_additifs() {
        let json = r#"{"generated_at":"2026-12-21T00:40:00+01:00","agents":[{"name":"SSH ping","task":"ping","status":"failed","started_at":"2026-12-21T00:39:00+01:00","progress":"","kind":"ssh","parent":"Worker X","command":"ping -n 20 127.0.0.1","worktree":"Ytap-w1","branch":"test-w1","exit_code":3,"duration_s":42,"ssh_id":"ssh-42","machine":"PC-EXEMPLE"}],"tasks":[]}"#;
        let snap = parse_status(json).unwrap();
        let a = &snap.agents[0];
        assert_eq!(a.kind, AgentKind::Ssh);
        assert_eq!(a.parent.as_deref(), Some("Worker X"));
        assert_eq!(a.command.as_deref(), Some("ping -n 20 127.0.0.1"));
        assert_eq!(a.worktree.as_deref(), Some("Ytap-w1"));
        assert_eq!(a.branch.as_deref(), Some("test-w1"));
        assert_eq!(a.exit_code, Some(3));
        assert_eq!(a.duration_s, Some(42));
        assert_eq!(a.ssh_id.as_deref(), Some("ssh-42"));
        assert_eq!(a.machine.as_deref(), Some("PC-EXEMPLE"));
    }

    #[test]
    fn parse_status_retrocompatible_sans_champs_ssh() {
        // Ancien snapshot (avant addendum) : aucun champ SSH, rendu actuel.
        let json = r#"{"agents":[{"name":"W","task":"t","status":"running","started_at":null,"progress":"p"}],"tasks":[]}"#;
        let snap = parse_status(json).unwrap();
        let a = &snap.agents[0];
        assert_eq!(a.kind, AgentKind::Agent);
        assert_eq!(a.parent, None);
        assert_eq!(a.command, None);
        assert_eq!(a.worktree, None);
        assert_eq!(a.branch, None);
        assert_eq!(a.exit_code, None);
        assert_eq!(a.duration_s, None);
        assert_eq!(a.ssh_id, None);
        assert_eq!(a.machine, None);
    }

    #[test]
    fn parse_status_kind_inconnu_retombe_agent() {
        let json = r#"{"agents":[{"name":"W","status":"done","kind":"autre"}],"tasks":[]}"#;
        assert_eq!(parse_status(json).unwrap().agents[0].kind, AgentKind::Agent);
    }

    const FIXTURE: &str = r#"{
        "agents": [
            {"name": "Worker A", "task": "Tâche A", "status": "running",
             "started_at": "2026-12-20T21:58:00+01:00", "progress": "Build en cours"},
            {"name": "Worker B", "task": "Tâche B", "status": "done",
             "started_at": "2026-12-20T21:30:00+01:00", "progress": "Terminé"},
            {"name": "Worker C", "task": "Tâche C", "status": "weird", "progress": ""},
            {"name": "Worker D", "task": "Tâche D", "status": "blocked", "progress": "Attend l'utilisateur"}
        ],
        "generated_at": "2026-12-20T22:59:55+01:00",
        "tasks": [
            {"done": true, "label": "Fait"},
            {"done": false, "label": "À faire"}
        ]
    }"#;

    #[test]
    fn parse_status_lit_agents_et_taches() {
        let snap = parse_status(FIXTURE).expect("fixture valide");
        assert_eq!(snap.agents.len(), 4);
        assert_eq!(snap.agents[0].status, AgentStatus::Running);
        assert_eq!(snap.agents[1].status, AgentStatus::Done);
        assert_eq!(snap.agents[2].status, AgentStatus::Unknown("weird".into()));
        assert_eq!(snap.agents[3].status, AgentStatus::Blocked);
        assert_eq!(snap.agents[0].name, "Worker A");
        assert_eq!(snap.tasks.len(), 2);
        assert!(snap.tasks[0].done);
        assert!(!snap.tasks[1].done);
        assert!(snap.generated_at.is_some());
    }

    #[test]
    fn parse_status_rejette_json_invalide() {
        assert!(parse_status("{pas du json").is_err());
    }

    #[test]
    fn parse_status_tolere_champs_absents() {
        let snap = parse_status("{}").expect("objet vide accepté");
        assert!(snap.agents.is_empty());
        assert!(snap.tasks.is_empty());
        assert!(snap.generated_at.is_none());
    }

    #[test]
    fn presence_en_ligne_si_snapshot_frais() {
        let gen = ts("2026-12-20T22:59:55+01:00");
        assert_eq!(presence(Some(gen), now()), Presence::Online);
    }

    #[test]
    fn presence_borne_30s_stricte() {
        let gen = ts("2026-12-20T22:59:30+01:00");
        assert_eq!(presence(Some(gen), now()), Presence::Stale(30));
    }

    #[test]
    fn presence_ancienne_si_snapshot_vieux() {
        let gen = ts("2026-12-20T22:00:00+01:00");
        assert_eq!(presence(Some(gen), now()), Presence::Stale(3600));
    }

    #[test]
    fn presence_inconnue_sans_horodatage() {
        assert_eq!(presence(None, now()), Presence::Unknown);
    }

    #[test]
    fn temps_relatif_secondes_minutes_heures() {
        assert_eq!(
            relative_time(ts("2026-12-20T22:59:58+01:00"), now()),
            "à l'instant"
        );
        assert_eq!(
            relative_time(ts("2026-12-20T22:59:30+01:00"), now()),
            "il y a 30 s"
        );
        assert_eq!(
            relative_time(ts("2026-12-20T22:58:00+01:00"), now()),
            "il y a 2 min"
        );
        assert_eq!(
            relative_time(ts("2026-12-20T20:00:00+01:00"), now()),
            "il y a 3 h"
        );
        assert_eq!(
            relative_time(ts("2026-12-19T22:00:00+01:00"), now()),
            "il y a 1 j"
        );
    }

    #[test]
    fn duree_ecoulee_formats() {
        assert_eq!(
            elapsed_label(ts("2026-12-20T22:59:48+01:00"), now()),
            "12 s"
        );
        assert_eq!(
            elapsed_label(ts("2026-12-20T22:56:40+01:00"), now()),
            "3 min 20 s"
        );
        assert_eq!(
            elapsed_label(ts("2026-12-20T21:55:00+01:00"), now()),
            "1 h 05"
        );
    }

    const CMDS: &str =
        "{\"id\":\"1\",\"ts\":\"2026-12-20T21:00:00+01:00\",\"cmd\":\"cargo test\"}\n\
        ligne cassee\n\
        {\"id\":\"2\",\"ts\":\"2026-12-20T21:05:00+01:00\",\"cmd\":\"git status\"}\n\
        {\"id\":\"3\",\"ts\":\"2026-12-20T21:10:00+01:00\",\"cmd\":\"cargo build\"}\n";

    #[test]
    fn parse_commands_ignore_lignes_invalides() {
        let raw = parse_commands(CMDS);
        assert_eq!(raw.len(), 3);
        assert_eq!(raw[0].0, "1");
        assert_eq!(raw[2].2, "cargo build");
    }

    #[test]
    fn build_command_runs_etats_et_ordre() {
        let raw = parse_commands(CMDS);
        let mut results = HashMap::new();
        results.insert("1".to_string(), (Some(0), "ok".to_string()));
        results.insert("2".to_string(), (Some(2), "boom".to_string()));
        let runs = build_command_runs(raw, &results, 10);
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[0].id, "3");
        assert_eq!(runs[0].state, CmdState::Pending);
        assert_eq!(runs[1].state, CmdState::Failed(2));
        assert_eq!(runs[2].state, CmdState::Success);
        assert_eq!(runs[2].excerpt, "ok");
    }

    #[test]
    fn build_command_runs_garde_extrait_en_cours() {
        let raw = parse_commands(CMDS);
        let mut results = HashMap::new();
        results.insert("3".to_string(), (None, "compilation…".to_string()));
        let runs = build_command_runs(raw, &results, 10);
        assert_eq!(runs[0].state, CmdState::Running);
        assert_eq!(runs[0].excerpt, "compilation…");
    }

    #[test]
    fn build_command_runs_respecte_limite() {
        let raw = parse_commands(CMDS);
        let runs = build_command_runs(raw, &HashMap::new(), 2);
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].id, "3");
    }

    #[test]
    fn excerpt_prend_dernieres_lignes_non_vides() {
        let out = "ligne1\n\nligne2\nligne3\n\n";
        assert_eq!(excerpt_of(out, 2, 100), "ligne2\nligne3");
    }

    #[test]
    fn excerpt_borne_en_longueur() {
        let out = "abcdefghijklmnopqrstuvwxyz";
        let ex = excerpt_of(out, 5, 10);
        assert!(ex.chars().count() <= 11, "extrait trop long : {ex}");
        assert!(ex.ends_with('…'));
    }

    const CHAT: &str = "{\"type\":\"msg\",\"from\":\"user\",\"ts\":\"2026-12-20T21:00:00+01:00\",\"text\":\"salut\"}\n\
        {\"type\":\"typing\",\"from\":\"agent\"}\n\
        {\"type\":\"msg\",\"from\":\"agent\",\"ts\":\"2026-12-20T21:01:00+01:00\",\"text\":\"bonjour\"}\n\
        pas json\n\
        {\"type\":\"msg\",\"from\":\"user\",\"ts\":\"2026-12-20T21:02:00+01:00\",\"text\":\"go\"}\n";

    #[test]
    fn parse_chat_ne_garde_que_les_messages() {
        let msgs = parse_chat(CHAT, 30);
        assert_eq!(msgs.len(), 3);
        assert!(!msgs[0].from_eve);
        assert!(msgs[1].from_eve);
        assert_eq!(msgs[2].text, "go");
    }

    #[test]
    fn parse_chat_limite_aux_derniers() {
        let msgs = parse_chat(CHAT, 2);
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].text, "bonjour");
        assert_eq!(msgs[1].text, "go");
    }

    #[test]
    fn classify_path_sources_connues() {
        let base = PathBuf::from(r"C:\Users\Public\eve-chat");
        assert_eq!(classify_path(&base.join("status.json")), SourceKind::Status);
        assert_eq!(
            classify_path(&base.join("commands.jsonl")),
            SourceKind::Commands
        );
        assert_eq!(classify_path(&base.join("chat.jsonl")), SourceKind::Chat);
        assert_eq!(
            classify_path(&base.join(r"results\123.exit")),
            SourceKind::Results
        );
        assert_eq!(
            classify_path(&base.join(r"results\123.txt")),
            SourceKind::Results
        );
        assert_eq!(classify_path(&base.join("token.txt")), SourceKind::Other);
        assert_eq!(classify_path(&base.join("server.log")), SourceKind::Other);
    }
    // --- v3 : protocole chat WebSocket ---

    #[test]
    fn ws_envelope_msg_produit_un_message() {
        let ev = parse_ws_envelope(
            r#"{"type":"msg","id":"abc-1","ts":"2026-12-20T23:00:00+01:00","from":"agent","text":"salut"}"#,
        )
        .expect("enveloppe valide");
        match ev {
            WsEvent::Msg(m) => {
                assert_eq!(m.id, "abc-1");
                assert!(m.from_eve);
                assert_eq!(m.text, "salut");
                assert!(m.ts.is_some());
            }
            _ => panic!("variante Msg attendue"),
        }
    }

    #[test]
    fn ws_envelope_history_typing_presence() {
        let ev = parse_ws_envelope(
            r#"{"type":"history","messages":[{"type":"msg","id":"1","ts":"2026-12-20T22:00:00+01:00","from":"user","text":"yo"},{"type":"msg","id":"2","ts":"2026-12-20T22:01:00+01:00","from":"agent","text":"re"}]}"#,
        )
        .expect("history valide");
        match ev {
            WsEvent::History(msgs) => {
                assert_eq!(msgs.len(), 2);
                assert!(!msgs[0].from_eve);
                assert!(msgs[1].from_eve);
            }
            _ => panic!("variante History attendue"),
        }
        assert_eq!(
            parse_ws_envelope(r#"{"type":"typing","from":"agent"}"#).unwrap(),
            WsEvent::TypingEve
        );
        assert_eq!(
            parse_ws_envelope(r#"{"type":"presence","eve":true,"client":false}"#).unwrap(),
            WsEvent::Presence {
                eve: true,
                client: false
            }
        );
        assert_eq!(
            parse_ws_envelope(r#"{"type":"status","snapshot":{}}"#).unwrap(),
            WsEvent::Ignored
        );
        assert!(parse_ws_envelope("pas json").is_err());
    }

    #[test]
    fn ws_message_sortant_roundtrip() {
        let json = build_msg_envelope("id-42", "2026-12-20T23:05:00+01:00", "bonjour agent");
        match parse_ws_envelope(&json).expect("roundtrip") {
            WsEvent::Msg(m) => {
                assert_eq!(m.id, "id-42");
                assert!(!m.from_eve);
                assert_eq!(m.text, "bonjour agent");
            }
            _ => panic!("variante Msg attendue"),
        }
        assert!(build_typing_envelope().contains("\"typing\""));
    }

    fn msg(id: &str, ts_str: &str, from_eve: bool, text: &str) -> ChatMsg {
        ChatMsg {
            id: id.to_string(),
            from_eve,
            ts: Some(ts(ts_str)),
            text: text.to_string(),
            pending: false,
            failed: false,
        }
    }

    #[test]
    fn merge_dedup_par_id_et_ordre() {
        let existing = vec![
            msg("1", "2026-12-20T22:00:00+01:00", false, "a"),
            msg("2", "2026-12-20T22:02:00+01:00", false, "echo local"),
        ];
        let incoming = vec![
            msg("2", "2026-12-20T22:02:00+01:00", false, "echo local"),
            msg("3", "2026-12-20T22:01:00+01:00", true, "reponse"),
        ];
        let merged = merge_messages(existing, incoming, 100);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].id, "1");
        assert_eq!(merged[1].id, "3");
        assert_eq!(merged[2].id, "2");
    }

    #[test]
    fn merge_respecte_limite() {
        let existing = vec![msg("1", "2026-12-20T22:00:00+01:00", false, "a")];
        let incoming = vec![
            msg("2", "2026-12-20T22:01:00+01:00", true, "b"),
            msg("3", "2026-12-20T22:02:00+01:00", false, "c"),
        ];
        let merged = merge_messages(existing, incoming, 2);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].id, "2");
        assert_eq!(merged[1].id, "3");
    }

    #[test]
    fn parse_chat_expose_id() {
        let msgs = parse_chat(
            "{\"type\":\"msg\",\"id\":\"xyz\",\"from\":\"agent\",\"ts\":\"2026-12-20T21:00:00+01:00\",\"text\":\"hi\"}\n",
            30,
        );
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].id, "xyz");
    }

    // --- v3 : validation des lignes de commande ---

    #[test]
    fn command_line_valide_avec_cwd() {
        let line = parse_command_line(
            r#"{"id":"1797805893","ts":"2026-12-20T23:00:00+01:00","cmd":"git status","cwd":"C:\\repo"}"#,
        )
        .expect("ligne valide");
        assert_eq!(line.id, "1797805893");
        assert_eq!(line.cmd, "git status");
        assert_eq!(line.cwd.as_deref(), Some(r"C:\repo"));
        assert!(line.ts.is_some());
    }

    #[test]
    fn command_line_rejette_ids_dangereux_et_cmd_vide() {
        assert!(parse_command_line(r#"{"id":"../evil","cmd":"x"}"#).is_err());
        assert!(parse_command_line(r#"{"id":"a/b","cmd":"x"}"#).is_err());
        assert!(parse_command_line(r#"{"id":"","cmd":"x"}"#).is_err());
        assert!(parse_command_line(r#"{"id":"ok-1","cmd":"   "}"#).is_err());
        assert!(parse_command_line(r#"{"id":"ok-1"}"#).is_err());
        assert!(parse_command_line("pas json").is_err());
        assert!(valid_command_id("1797805893114291523"));
        assert!(valid_command_id("a_B-9"));
        assert!(!valid_command_id("a.b"));
        assert!(!valid_command_id(""));
    }

    #[test]
    fn command_lines_separe_valides_et_erreurs() {
        let (valid, errors) = parse_command_lines(
            "{\"id\":\"1\",\"cmd\":\"ok\"}\nligne cassee\n{\"id\":\"2\",\"cmd\":\"ok2\"}\n",
        );
        assert_eq!(valid.len(), 2);
        assert_eq!(errors.len(), 1);
    }
    #[test]
    fn merge_confirme_echo_en_attente() {
        let mut echo = msg("9", "2026-12-20T22:05:00+01:00", false, "salut");
        echo.pending = true;
        let confirmed = msg("9", "2026-12-20T22:05:00+01:00", false, "salut");
        let merged = merge_messages(vec![echo], vec![confirmed], 100);
        assert_eq!(merged.len(), 1);
        assert!(!merged[0].pending);
        assert!(!merged[0].failed);
    }

    #[test]
    fn ws_envelope_msg_incomplete_rejetee() {
        assert!(parse_ws_envelope(r#"{"type":"msg","from":"agent","text":"x"}"#).is_err());
        assert!(parse_ws_envelope(r#"{"type":"msg","id":"1","from":"agent"}"#).is_err());
        assert!(parse_ws_envelope(r#"{"type":"presence","eve":true}"#).is_err());
    }

    #[test]
    fn build_command_runs_pending_vs_running() {
        let raw = parse_commands(CMDS);
        let mut results = HashMap::new();
        results.insert("3".to_string(), (None, "en cours…".to_string()));
        let runs = build_command_runs(raw, &results, 10);
        assert_eq!(runs[0].state, CmdState::Running);
        assert_eq!(runs[1].state, CmdState::Pending);
    }
    // --- T10 F1 : parse eve-system.json (schéma réel bridge-t10) ---

    const EVE_SYSTEM_FIXTURE: &str = r#"{
      "schema": 1,
      "generated_at": "2026-12-21T09:39:34.926414891+00:00",
      "host": {"hostname": "htch-runtime", "os": "Linux", "uptime_s": 5097, "processes": 12},
      "cpu": {"cores": 4, "global_pct": 13.35559265442404,
              "per_core_pct": [14.333333333333334, 13.043478260869565, 16.05351170568562, 10.0],
              "load1": 0.78, "load5": 0.78, "load15": 0.55},
      "memory": {"total_kb": 8189768, "available_kb": 781972, "used_kb": 1719416,
                 "swap_total_kb": 1048572, "swap_free_kb": 566468,
                 "mem_total_kb": 8189768, "balloon_kb": 5688380, "mem_available_kb": 781972,
                 "mem_used_effective_pct": 68.73847639790388, "swap_used_pct": 45.97719565275441,
                 "zswapped_kb": 383484, "zswap_kb": 141540,
                 "psi_memory_some_avg60": 0.13, "psi_cpu_some_avg60": 4.53,
                 "total_effective_kb": 2501388, "used_effective_kb": 1719416,
                 "ram_pressure_alert": false},
      "disks": [{"mount": "/", "total_bytes": 8053063680, "used_bytes": 650268672, "free_bytes": 7402795008},
                {"mount": "~", "total_bytes": 161042399232, "used_bytes": 8264966144, "free_bytes": 152777433088}],
      "gpu": null
    }"#;

    #[test]
    fn parse_eve_system_complet() {
        let sys = parse_eve_system(EVE_SYSTEM_FIXTURE).expect("fixture exemple valide");
        assert_eq!(sys.schema, Some(1));
        assert!(sys.generated_at.is_some(), "generated_at RFC3339 parsé");
        assert_eq!(sys.host.hostname, "htch-runtime");
        assert_eq!(sys.host.os, "Linux");
        assert_eq!(sys.host.uptime_s, Some(5097));
        assert_eq!(sys.host.processes, Some(12));
        assert_eq!(sys.cpu.cores, 4);
        let g = sys.cpu.global_pct.expect("global présent");
        assert!((g - 13.3556).abs() < 0.01, "global={g}");
        assert_eq!(sys.cpu.per_core_pct.len(), 4);
        assert!((sys.cpu.per_core_pct[0].expect("cœur 0") - 14.3333).abs() < 0.01);
        assert_eq!(sys.cpu.load1, Some(0.78));
        assert_eq!(sys.memory.balloon_kb, Some(5688380));
        assert_eq!(sys.memory.zswapped_kb, Some(383484));
        assert_eq!(sys.memory.zswap_kb, Some(141540));
        assert!(!sys.memory.ram_pressure_alert);
        assert_eq!(sys.disks.len(), 2);
        assert_eq!(sys.disks[0].mount, "/");
        assert_eq!(sys.disks[0].total_bytes, 8053063680);
        assert!(sys.gpu.is_none(), "gpu null = aucun GPU (VM)");
    }

    #[test]
    fn jauge_ram_effective_exemple() {
        // Piège T10 : used_kb/total_kb donnerait 21 % (faux) et
        // (total-available)/total ~90 % (naïf balloon). La jauge doit
        // valoir mem_used_effective_pct = 68,74 %.
        let sys = parse_eve_system(EVE_SYSTEM_FIXTURE).expect("fixture");
        let pct = sys.memory.ram_pct_effective().expect("pct effectif");
        assert!((pct - 68.7385).abs() < 0.01, "pct={pct}");
        assert!(pct > 60.0 && pct < 75.0, "ni 21 % ni 90 % : {pct}");
        assert_eq!(sys.memory.ram_used_effective_kb(), Some(1719416));
        assert_eq!(sys.memory.ram_total_effective_kb(), Some(2501388));
    }

    #[test]
    fn parse_eve_system_champs_absents() {
        // Tolérance totale : champs manquants/null -> défauts, jamais de panic.
        let sys = parse_eve_system("{}").expect("objet vide accepté");
        assert!(sys.generated_at.is_none());
        assert!(sys.cpu.global_pct.is_none());
        assert!(sys.cpu.per_core_pct.is_empty());
        assert!(sys.host.processes.is_none());
        assert!(sys.memory.ram_pct_effective().is_none());
        assert!(sys.gpu.is_none());
        assert!(sys.disks.is_empty());

        // Premier échantillon bridge : global null, per_core tout null
        // (longueur == cores) ; ancien format tableau vide toléré aussi.
        let premier = parse_eve_system(
            r#"{"cpu":{"cores":2,"global_pct":null,"per_core_pct":[null,null]},"host":{"processes":null},"memory":{"swap_used_pct":null,"balloon_kb":null,"psi_memory_some_avg60":null}}"#,
        )
        .expect("premier échantillon");
        assert!(premier.cpu.global_pct.is_none(), "pas de faux 0 %");
        assert_eq!(premier.cpu.per_core_pct, vec![None, None]);
        assert!(premier.host.processes.is_none());
        assert!(premier.memory.swap_used_pct.is_none());
        assert!(premier.memory.balloon_kb.is_none());

        let ancien =
            parse_eve_system(r#"{"cpu":{"cores":4,"per_core_pct":[]}}"#).expect("ancien format");
        assert!(ancien.cpu.per_core_pct.is_empty());

        let gpu = parse_eve_system(
            r#"{"gpu":{"name":"RTX Test","usage_pct":42.0,"vram_used_mb":100,"vram_total_mb":8000,"temp_c":55}}"#,
        )
        .expect("gpu présent");
        let gpu = gpu.gpu.expect("gpu parsé");
        assert_eq!(gpu.name, "RTX Test");
        assert_eq!(gpu.usage_pct, Some(42.0));
        assert_eq!(gpu.vram_total_mb, Some(8000));

        assert!(parse_eve_system("pas du json").is_err());
    }

    #[test]
    fn parse_eve_system_nulls_partout() {
        // Tolérance totale (fix review) : un null sur un champ
        // non-Option retombe sur le défaut, jamais de rejet du
        // snapshot entier.
        let sys = parse_eve_system(
            r#"{"schema":1,"generated_at":null,"host":null,"cpu":null,"memory":null,"disks":null,"gpu":null}"#,
        )
        .expect("nulls racine acceptes");
        assert_eq!(sys.host.hostname, "");
        assert_eq!(sys.cpu.cores, 0);
        assert!(sys.cpu.per_core_pct.is_empty());
        assert!(!sys.memory.ram_pressure_alert);
        assert!(sys.disks.is_empty());

        let sys = parse_eve_system(
            r#"{"host":{"hostname":null,"os":null,"uptime_s":null},"cpu":{"cores":null,"per_core_pct":null,"global_pct":null},"memory":{"ram_pressure_alert":null},"disks":[{"mount":null,"total_bytes":null,"used_bytes":null,"free_bytes":null}],"gpu":{"name":null}}"#,
        )
        .expect("nulls imbriques acceptes");
        assert_eq!(sys.host.os, "");
        assert!(sys.cpu.per_core_pct.is_empty());
        assert!(!sys.memory.ram_pressure_alert);
        assert_eq!(sys.disks.len(), 1);
        assert_eq!(sys.disks[0].mount, "");
        assert_eq!(sys.disks[0].total_bytes, 0);
        assert_eq!(sys.gpu.expect("gpu").name, "");

        // Types faux : rejet propre conserve.
        assert!(parse_eve_system(r#"{"host":42}"#).is_err());
        assert!(parse_eve_system(r#"{"cpu":{"cores":"x"}}"#).is_err());
        assert!(parse_eve_system(r#"{"disks":{}}"#).is_err());
    }

    #[test]
    fn parse_eve_system_schema() {
        // Schema absent ou 1 accepte ; tout autre schema rejete
        // proprement (erreur explicite affichee en system_error).
        assert!(parse_eve_system("{}").is_ok());
        assert!(parse_eve_system(r#"{"schema":1}"#).is_ok());
        let err = parse_eve_system(r#"{"schema":2}"#).expect_err("schema 2 rejete");
        assert!(err.contains("schéma 2"), "{err}");
        assert!(parse_eve_system(r#"{"schema":0}"#).is_err());
    }

    #[test]
    fn classify_eve_system() {
        let base = std::path::Path::new(r"C:\Users\Public\eve-chat");
        assert_eq!(
            classify_path(&base.join("eve-system.json")),
            SourceKind::EveSystem
        );
    }

    // --- T12 F3a : panneau Eve (eve-info + eve_file_write) ---

    const EVE_INFO_FIXTURE: &str = r##"{
      "schema": 1,
      "generated_at": "2026-12-21T09:44:19+00:00",
      "settings": {"agent_name": "Eve", "model": "Muse Spark", "timezone": "Europe/Paris",
        "proactivity": "Messages proactifs légers et peu nombreux.", "hostname": "htch-runtime",
        "os": "Ubuntu 24.04.5 LTS"},
      "config_files": [
        {"key": "agents", "name": "AGENTS.md", "path": "~/AGENTS.md", "size_bytes": 21812,
         "mtime": "2026-12-21T09:43:08+00:00", "sha256": "d62ce702bb350000000000000000000000000000000000000000000000000000", "content": "# AGENTS\n"},
        {"key": "soul", "name": "SOUL.md", "path": "~/SOUL.md", "size_bytes": 10908,
         "mtime": "2026-12-20T23:51:46+00:00", "sha256": "2829915b94bd0000000000000000000000000000000000000000000000000000", "content": "# SOUL\n"},
        {"key": "identity", "name": "IDENTITY.md", "path": "~/IDENTITY.md", "size_bytes": 184,
         "mtime": "2026-12-12T16:07:44+00:00", "sha256": "f6b7136158710000000000000000000000000000000000000000000000000000", "content": "- **Name:** Eve\n"},
        {"key": "user", "name": "USER.md", "path": "~/USER.md", "size_bytes": 2492,
         "mtime": "2026-12-20T17:43:09+00:00", "sha256": "a6127318c4e90000000000000000000000000000000000000000000000000000", "content": "# USER\n"},
        {"key": "memory", "name": "MEMORY.md", "path": "~/MEMORY.md", "size_bytes": 37459,
         "mtime": "2026-12-21T09:44:00+00:00", "sha256": "6ce43bc0bb6c0000000000000000000000000000000000000000000000000000", "content": "# MEMORY\n"},
        {"key": "tools", "name": "TOOLS.md", "path": "~/TOOLS.md", "size_bytes": 15051,
         "mtime": "2026-12-21T02:36:28+00:00", "sha256": "02b928ae40fb0000000000000000000000000000000000000000000000000000", "content": "# TOOLS\nligne marqueur\n"},
        {"key": "proactive", "name": "PROACTIVE_PREFERENCES.md", "path": "~/PROACTIVE_PREFERENCES.md", "size_bytes": 496,
         "mtime": "2026-12-08T21:02:08+00:00", "sha256": "f2f64550148a0000000000000000000000000000000000000000000000000000", "content": "# PROACTIF\n", "truncated": true}
      ],
      "skills": [
        {"name": "code-review", "description": "Review the changes since a fixed point.", "dir": "mp-code-review"},
        {"name": "ui-review", "description": "Review any user interface.", "dir": "ui-review"}
      ],
      "tools": [
        {"name": "rustc", "version": "rustc 1.100.1 (20ddd0171 2026-11-25)"},
        {"name": "node", "version": "v24.11.1"}
      ]
    }"##;

    #[test]
    fn parse_eve_info_complet() {
        let info = parse_eve_info(EVE_INFO_FIXTURE).expect("fixture exemple réel valide");
        assert_eq!(info.schema, Some(1));
        assert!(info.generated_at.is_some(), "generated_at RFC3339 parsé");
        assert_eq!(info.settings.agent_name, "Eve");
        assert_eq!(info.settings.model.as_deref(), Some("Muse Spark"));
        assert_eq!(info.settings.timezone, "Europe/Paris");
        assert!(info.settings.proactivity.contains("proactifs"));
        assert_eq!(info.settings.hostname, "htch-runtime");
        assert_eq!(info.settings.os, "Ubuntu 24.04.5 LTS");
        assert_eq!(info.config_files.len(), 7);
        let keys: Vec<&str> = info.config_files.iter().map(|f| f.key.as_str()).collect();
        assert_eq!(
            keys,
            vec![
                "agents",
                "soul",
                "identity",
                "user",
                "memory",
                "tools",
                "proactive"
            ]
        );
        let tools = &info.config_files[5];
        assert_eq!(tools.name, "TOOLS.md");
        assert_eq!(tools.size_bytes, 15051);
        assert!(tools.mtime.is_some());
        assert!(tools.sha256.starts_with("02b928ae"));
        assert!(tools.content.contains("ligne marqueur"));
        assert!(!tools.truncated);
        assert!(
            info.config_files[6].truncated,
            "truncated explicite conservé"
        );
        assert_eq!(info.skills.len(), 2);
        assert_eq!(info.skills[0].dir, "mp-code-review");
        assert_eq!(info.tools.len(), 2);
        assert_eq!(info.tools[1].version, "v24.11.1");
    }

    #[test]
    fn parse_eve_info_nulls_et_schema() {
        // Tolérance totale : null sur champ non-Option -> défaut.
        let info = parse_eve_info(
            r#"{"schema":1,"generated_at":null,"settings":null,"config_files":null,"skills":null,"tools":null}"#,
        )
        .expect("nulls racine acceptés");
        assert_eq!(info.settings.agent_name, "");
        assert!(info.settings.model.is_none());
        assert!(info.config_files.is_empty());

        let info = parse_eve_info(
            r#"{"settings":{"agent_name":null,"model":null,"timezone":null,"proactivity":null,"hostname":null,"os":null},"config_files":[{"key":null,"name":null,"path":null,"size_bytes":null,"mtime":null,"sha256":null,"content":null,"truncated":null}],"skills":[{"name":null,"description":null,"dir":null}],"tools":[{"name":null,"version":null}]}"#,
        )
        .expect("nulls imbriqués acceptés");
        assert_eq!(info.config_files[0].content, "");
        assert_eq!(info.config_files[0].size_bytes, 0);
        assert!(info.config_files[0].mtime.is_none());
        assert!(!info.config_files[0].truncated);
        assert_eq!(info.skills[0].name, "");

        // Objet vide + schéma absent tolérés ; modèle null = non renseigné.
        let info = parse_eve_info("{}").expect("objet vide accepté");
        assert!(info.settings.model.is_none());

        // Schéma ≠ 1 rejeté explicitement.
        let err = parse_eve_info(r#"{"schema":2}"#).expect_err("schéma 2 rejeté");
        assert!(err.contains("schéma 2"), "{err}");
        assert!(parse_eve_info(r#"{"schema":0}"#).is_err());

        // Types faux : rejet propre conservé.
        assert!(parse_eve_info(r#"{"settings":42}"#).is_err());
        assert!(parse_eve_info(r#"{"config_files":{}}"#).is_err());
        assert!(parse_eve_info(r#"{"config_files":[{"size_bytes":"x"}]}"#).is_err());
        assert!(parse_eve_info("pas du json").is_err());
    }

    #[test]
    fn parse_eve_info_plafonds() {
        // Plafonds de rendu : un eve-info adverse ne fait pas exploser l'UI.
        let skills: Vec<serde_json::Value> = (0..900)
            .map(|i| serde_json::json!({"name": format!("skill-{i}"), "description": "d".repeat(5000), "dir": "x"}))
            .collect();
        let tools: Vec<serde_json::Value> = (0..900)
            .map(|i| serde_json::json!({"name": format!("tool-{i}"), "version": "v".repeat(2000)}))
            .collect();
        let big_content = "a".repeat(600 * 1024);
        let json = serde_json::json!({
            "schema": 1,
            "settings": {"proactivity": "p".repeat(20000)},
            "config_files": (0..40).map(|i| serde_json::json!({
                "key": format!("k{i}"), "name": "F.md", "path": "~/F.md",
                "size_bytes": 1, "sha256": "abc", "content": big_content
            })).collect::<Vec<_>>(),
            "skills": skills,
            "tools": tools
        })
        .to_string();
        let info = parse_eve_info(&json).expect("adverse plafonné");
        assert!(
            info.config_files.len() <= 16,
            "config_files={}",
            info.config_files.len()
        );
        assert!(info.skills.len() <= 512, "skills={}", info.skills.len());
        assert!(info.tools.len() <= 256, "tools={}", info.tools.len());
        assert!(info.settings.proactivity.chars().count() <= 4096);
        assert!(info.skills[0].description.chars().count() <= 1000);
        assert!(info.tools[0].version.chars().count() <= 256);
        let f = &info.config_files[0];
        assert!(f.content.len() <= 512 * 1024, "content={}", f.content.len());
        assert!(f.truncated, "contenu plafonné marqué truncated");
    }

    #[test]
    fn classify_eve_info() {
        let base = std::path::Path::new(r"C:\Users\Public\eve-chat");
        assert_eq!(
            classify_path(&base.join("eve-info.json")),
            SourceKind::EveInfo
        );
    }

    #[test]
    fn eve_file_write_result_enveloppes() {
        // ok
        let ev = parse_ws_envelope(
            r#"{"type":"eve_file_write_result","id":"w1","status":"ok","new_sha256":"abc123","mtime":"2026-12-21T12:00:00+00:00","backup_name":"TOOLS.md.bak-20261221-120000"}"#,
        )
        .expect("ok parsé");
        match ev {
            WsEvent::EveFileWriteResult(r) => {
                assert_eq!(r.id, "w1");
                assert_eq!(r.status, EveWriteStatus::Ok);
                assert_eq!(r.new_sha256.as_deref(), Some("abc123"));
                assert_eq!(
                    r.backup_name.as_deref(),
                    Some("TOOLS.md.bak-20261221-120000")
                );
            }
            other => panic!("attendu EveFileWriteResult, reçu {other:?}"),
        }
        // conflict
        let ev = parse_ws_envelope(
            r#"{"type":"eve_file_write_result","id":"w2","status":"conflict","current_content":"version VM","current_sha256":"def456","current_truncated":true}"#,
        )
        .expect("conflict parsé");
        match ev {
            WsEvent::EveFileWriteResult(r) => {
                assert_eq!(r.status, EveWriteStatus::Conflict);
                assert_eq!(r.current_content.as_deref(), Some("version VM"));
                assert_eq!(r.current_sha256.as_deref(), Some("def456"));
                assert!(r.current_truncated);
            }
            other => panic!("attendu conflit, reçu {other:?}"),
        }
        // error
        let ev = parse_ws_envelope(
            r#"{"type":"eve_file_write_result","id":"w3","status":"error","error":"contenu vide refusé"}"#,
        )
        .expect("error parsé");
        match ev {
            WsEvent::EveFileWriteResult(r) => {
                assert_eq!(r.status, EveWriteStatus::Error);
                assert_eq!(r.error.as_deref(), Some("contenu vide refusé"));
            }
            other => panic!("attendu erreur, reçu {other:?}"),
        }
        // Incomplets / inconnus : rejet propre.
        assert!(parse_ws_envelope(r#"{"type":"eve_file_write_result","status":"ok"}"#).is_err());
        assert!(parse_ws_envelope(
            r#"{"type":"eve_file_write_result","id":"w4","status":"bizarre"}"#
        )
        .is_err());

        // Enveloppe sortante : champs exacts du protocole.
        let json = build_eve_file_write_envelope("w9", "tools", "nouveau contenu", "base123");
        let v: serde_json::Value = serde_json::from_str(&json).expect("json sortant");
        assert_eq!(v["type"], "eve_file_write");
        assert_eq!(v["id"], "w9");
        assert_eq!(v["path_key"], "tools");
        assert_eq!(v["content"], "nouveau contenu");
        assert_eq!(v["base_sha256"], "base123");
    }

    #[test]
    fn eve_file_write_result_pending() {
        // pending : demande en file, application par Eve en attente ;
        // aucun champ supplémentaire requis.
        let ev = parse_ws_envelope(
            r#"{"type":"eve_file_write_result","id":"w-pending","status":"pending"}"#,
        )
        .expect("pending parsé");
        match ev {
            WsEvent::EveFileWriteResult(r) => {
                assert_eq!(r.id, "w-pending");
                assert_eq!(r.status, EveWriteStatus::Pending);
                assert!(r.new_sha256.is_none());
                assert!(r.current_content.is_none());
                assert!(r.error.is_none());
                assert!(!r.current_truncated);
            }
            other => panic!("attendu pending, reçu {other:?}"),
        }
        // pending sans id : rejeté comme les autres statuts.
        assert!(
            parse_ws_envelope(r#"{"type":"eve_file_write_result","status":"pending"}"#).is_err()
        );
    }

    #[test]
    fn eve_file_write_result_pending_avec_queued_at() {
        // Format réel du bridge : champ additif queued_at, ignoré
        // au parse (régression filaire).
        let ev = parse_ws_envelope(
            r#"{"type":"eve_file_write_result","id":"w-pending","status":"pending","queued_at":"2026-12-21T21:40:00+01:00"}"#,
        )
        .expect("pending avec queued_at parsé");
        match ev {
            WsEvent::EveFileWriteResult(r) => {
                assert_eq!(r.id, "w-pending");
                assert_eq!(r.status, EveWriteStatus::Pending);
            }
            other => panic!("attendu pending, reçu {other:?}"),
        }
    }

    #[test]
    fn eve_file_write_result_plafonds_et_conflit_incomplet() {
        // current_content au-dela de 600 Kio : plafonne ET marque
        // tronque (le plafond app ne doit pas passer pour complet).
        let big = "a".repeat(700 * 1024);
        let json = serde_json::json!({
            "type": "eve_file_write_result",
            "id": "w-big",
            "status": "conflict",
            "current_content": big,
            "current_sha256": "def456",
            "current_truncated": false,
        })
        .to_string();
        let ev = parse_ws_envelope(&json).expect("conflit volumineux parse");
        match ev {
            WsEvent::EveFileWriteResult(r) => {
                let content = r.current_content.expect("contenu present");
                assert!(content.len() <= 600 * 1024, "content={}", content.len());
                assert!(r.current_truncated, "plafond app -> tronque");
            }
            other => panic!("attendu conflit, recu {other:?}"),
        }

        // Champs resultat surdimensionnes : plafonnes en
        // caracteres (frontiere de caractere respectee).
        let json = serde_json::json!({
            "type": "eve_file_write_result",
            "id": "w-caps",
            "status": "ok",
            "new_sha256": "\u{e9}".repeat(500),
            "backup_name": "b".repeat(1000),
        })
        .to_string();
        let ev = parse_ws_envelope(&json).expect("ok plafonne parse");
        match ev {
            WsEvent::EveFileWriteResult(r) => {
                assert_eq!(r.new_sha256.expect("sha").chars().count(), 128);
                assert_eq!(r.backup_name.expect("backup").chars().count(), 256);
            }
            other => panic!("attendu ok, recu {other:?}"),
        }
        let json = serde_json::json!({
            "type": "eve_file_write_result",
            "id": "w-err",
            "status": "error",
            "error": "e".repeat(2000),
        })
        .to_string();
        let ev = parse_ws_envelope(&json).expect("erreur plafonnee parsee");
        match ev {
            WsEvent::EveFileWriteResult(r) => {
                assert_eq!(r.error.expect("erreur").chars().count(), 512);
            }
            other => panic!("attendu erreur, recu {other:?}"),
        }
        // sha actuel surdimensionne : plafonne a 128 aussi.
        let json = serde_json::json!({
            "type": "eve_file_write_result",
            "id": "w-sha",
            "status": "conflict",
            "current_content": "version VM",
            "current_sha256": "c".repeat(500),
        })
        .to_string();
        let ev = parse_ws_envelope(&json).expect("conflit sha plafonne");
        match ev {
            WsEvent::EveFileWriteResult(r) => {
                assert_eq!(r.current_sha256.expect("sha").chars().count(), 128);
            }
            other => panic!("attendu conflit, recu {other:?}"),
        }

        // Conflit sans version VM complete : rejete au parse,
        // jamais un Recharger vers un tampon vide.
        for json in [
            r#"{"type":"eve_file_write_result","id":"w5","status":"conflict"}"#,
            r#"{"type":"eve_file_write_result","id":"w5","status":"conflict","current_content":"version VM"}"#,
            r#"{"type":"eve_file_write_result","id":"w5","status":"conflict","current_sha256":"def456"}"#,
            r#"{"type":"eve_file_write_result","id":"w5","status":"conflict","current_content":"version VM","current_sha256":""}"#,
        ] {
            assert!(
                parse_ws_envelope(json).is_err(),
                "conflit incomplet rejete : {json}"
            );
        }
    }
    #[test]
    fn eve_command_result_enveloppes() {
        // Complet : succes code 0.
        let ev = parse_ws_envelope(
            r#"{"type":"eve_command_result","id":"c1","exit":0,"stdout":"ok\n","stderr":"","duration_ms":123,"truncated":false,"error":null}"#,
        )
        .expect("resultat complet parse");
        match ev {
            WsEvent::EveCommandResult(r) => {
                assert_eq!(r.id, "c1");
                assert_eq!(r.exit, Some(0));
                assert_eq!(r.stdout, "ok\n");
                assert_eq!(r.stderr, "");
                assert_eq!(r.duration_ms, 123);
                assert!(!r.truncated);
                assert_eq!(r.error, None);
            }
            other => panic!("attendu EveCommandResult, recu {other:?}"),
        }
        // Timeout bridge : exit null + error conservee.
        let r = parse_eve_command_result(
            r#"{"type":"eve_command_result","id":"c2","exit":null,"stdout":"","stderr":"","duration_ms":30000,"truncated":false,"error":"timeout 30 s"}"#,
        )
        .expect("timeout parse");
        assert_eq!(r.exit, None);
        assert_eq!(r.error.as_deref(), Some("timeout 30 s"));
        assert_eq!(r.duration_ms, 30000);
        // Echec : code non nul + stderr.
        let r = parse_eve_command_result(
            r#"{"type":"eve_command_result","id":"c3","exit":3,"stdout":"","stderr":"boom\n","duration_ms":5,"truncated":false,"error":null}"#,
        )
        .expect("echec parse");
        assert_eq!(r.exit, Some(3));
        assert_eq!(r.stderr, "boom\n");
        // Champs optionnels absents : defauts tolerants (patron common).
        let r = parse_eve_command_result(r#"{"type":"eve_command_result","id":"c4"}"#)
            .expect("minimal parse");
        assert_eq!(r.exit, None);
        assert_eq!(r.stdout, "");
        assert_eq!(r.stderr, "");
        assert_eq!(r.duration_ms, 0);
        assert!(!r.truncated);
        assert_eq!(r.error, None);
        // Rejets propres : id absent/vide, mauvais type, types faux.
        assert!(parse_eve_command_result(r#"{"type":"eve_command_result","exit":0}"#).is_err());
        assert!(parse_eve_command_result(r#"{"type":"eve_command_result","id":""}"#).is_err());
        assert!(parse_eve_command_result(r#"{"type":"msg","id":"c5"}"#).is_err());
        assert!(parse_eve_command_result(
            r#"{"type":"eve_command_result","id":"c6","exit":"zero"}"#
        )
        .is_err());
        assert!(parse_ws_envelope(r#"{"type":"eve_command_result","exit":0}"#).is_err());
        assert!(parse_eve_command_result("pas json").is_err());
    }

    #[test]
    fn eve_command_result_plafonds_sorties() {
        // stdout > 16 Kio : plafonne sur frontiere de caractere + truncated.
        let big_out = "a".repeat(20 * 1024);
        let big_err = "b".repeat(5 * 1024);
        let json = serde_json::json!({
            "type": "eve_command_result",
            "id": "c-big",
            "exit": 0,
            "stdout": big_out,
            "stderr": big_err,
            "duration_ms": 10,
            "truncated": false,
            "error": null,
        })
        .to_string();
        let r = parse_eve_command_result(&json).expect("plafonne parse");
        assert!(
            r.stdout.len() <= EVE_COMMAND_STDOUT_MAX_BYTES,
            "stdout={}",
            r.stdout.len()
        );
        assert!(
            r.stderr.len() <= EVE_COMMAND_STDERR_MAX_BYTES,
            "stderr={}",
            r.stderr.len()
        );
        assert!(r.truncated, "plafond app marque truncated");
        // Frontiere de caractere : des 'e' accentues (2 octets) ne
        // doivent jamais etre coupes au milieu.
        let accents = "\u{e9}".repeat(10 * 1024);
        let json = serde_json::json!({
            "type": "eve_command_result",
            "id": "c-acc",
            "exit": 0,
            "stdout": accents,
            "stderr": "",
            "duration_ms": 1,
            "truncated": false,
            "error": null,
        })
        .to_string();
        let r = parse_eve_command_result(&json).expect("accents parse");
        assert!(r.stdout.len() <= EVE_COMMAND_STDOUT_MAX_BYTES);
        assert_eq!(r.stdout.len() % 2, 0, "frontiere de caractere respectee");
        assert!(r.truncated);
    }

    #[test]
    fn eve_command_enveloppe_sortante() {
        let json = build_eve_command_envelope("c9", "echo ok");
        let v: serde_json::Value = serde_json::from_str(&json).expect("json sortant");
        assert_eq!(v["type"], "eve_command");
        assert_eq!(v["id"], "c9");
        assert_eq!(v["cmd"], "echo ok");
    }

    #[test]
    fn eve_command_cancel_enveloppe_sortante() {
        let json = build_eve_command_cancel_envelope("c9");
        let v: serde_json::Value = serde_json::from_str(&json).expect("json sortant");
        assert_eq!(v["type"], "eve_command_cancel");
        assert_eq!(v["id"], "c9");
        assert_eq!(
            v.as_object().map(|o| o.len()),
            Some(2),
            "forme exacte : {json}"
        );
    }

    #[test]
    fn parse_eve_commands_historique() {
        let jsonl = concat!(
            "{\"id\":\"h1\",\"ts\":\"2026-12-21T12:00:00+01:00\",\"cmd\":\"echo un\",\"exit\":0,\"duration_ms\":10,\"truncated\":false,\"stdout\":\"un\\n\",\"stderr\":\"\"}\n",
            "pas du json\n",
            "\n",
            "{\"id\":\"h2\",\"ts\":\"2026-12-21T12:01:00+01:00\",\"cmd\":\"sleep 60\",\"exit\":null,\"duration_ms\":42000,\"truncated\":false,\"stdout\":\"partiel\\n\",\"stderr\":\"\",\"error\":\"arrêtée par l'utilisateur\"}\n",
            "{\"ts\":\"2026-12-21T12:02:00+01:00\",\"cmd\":\"sans id\",\"exit\":0}\n",
            "{\"id\":\"h3\",\"cmd\":\"false\",\"exit\":1,\"duration_ms\":3,\"truncated\":true,\"stdout\":\"\",\"stderr\":\"err\\n\",\"error\":null}\n",
        );
        let hist = parse_eve_commands(jsonl);
        assert_eq!(hist.len(), 3, "lignes invalides ignorees : {hist:?}");
        assert_eq!(hist[0].id, "h1");
        assert_eq!(hist[0].cmd, "echo un");
        assert_eq!(hist[0].exit, Some(0));
        assert_eq!(hist[0].stdout, "un\n");
        assert!(hist[0].ts.is_some(), "ts parse");
        assert_eq!(hist[0].error, None, "ancienne ligne sans error");
        assert_eq!(hist[1].id, "h2");
        assert_eq!(hist[1].exit, None, "exit null (arrêtée) conserve");
        assert_eq!(hist[1].duration_ms, 42000);
        assert_eq!(hist[1].error.as_deref(), Some("arrêtée par l'utilisateur"));
        assert_eq!(hist[2].error, None, "error null conserve");
        assert_eq!(hist[2].id, "h3");
        assert_eq!(hist[2].exit, Some(1));
        assert!(hist[2].truncated);
        assert_eq!(hist[2].ts, None, "ts absent tolere");
        // Rotation : 25 lignes valides -> 20 plus recentes, ordre conserve.
        let mut many = String::new();
        for i in 0..25 {
            many.push_str(&format!(
                "{{\"id\":\"m{i}\",\"cmd\":\"echo {i}\",\"exit\":0,\"duration_ms\":1,\"truncated\":false,\"stdout\":\"\",\"stderr\":\"\"}}\n"
            ));
        }
        let hist = parse_eve_commands(&many);
        assert_eq!(hist.len(), 20);
        assert_eq!(hist[0].id, "m5");
        assert_eq!(hist[19].id, "m24");
        // Vide -> vide, aucun panic.
        assert!(parse_eve_commands("").is_empty());
        assert!(parse_eve_commands("\n\n").is_empty());
    }

    #[test]
    fn classify_eve_commands() {
        let base = std::path::Path::new(r"C:\Users\Public\eve-chat");
        assert_eq!(
            classify_path(&base.join("eve-commands.jsonl")),
            SourceKind::EveCommands
        );
    }

    // --- Ticket 15a : lane/tags additifs + helpers mutex ---

    #[test]
    fn parse_lane_tags_additifs() {
        let c = parse_command_line(
            r#"{"id":"a1","cmd":"git status","cwd":"C:\\repo","lane":"Worker X","tags":["git:ytap","heavy"]}"#,
        )
        .unwrap();
        assert_eq!(c.lane.as_deref(), Some("Worker X"));
        assert_eq!(c.tags, vec!["git:ytap".to_string(), "heavy".to_string()]);
        assert_eq!(git_repo_tag(&c), Some("ytap"));
        assert!(is_heavy(&c));
        assert!(!is_net(&c));
        // Ligne ancienne sans lane/tags : défauts, inchangée.
        let old = parse_command_line(r#"{"id":"a2","cmd":"Write-Output 1"}"#).unwrap();
        assert_eq!(old.lane, None);
        assert!(old.tags.is_empty());
        assert_eq!(git_repo_tag(&old), None);
        assert!(!is_heavy(&old));
    }

    #[test]
    fn parse_tags_invalides_refuses() {
        // git: sans repo = ligne invalide (jamais exécutée sans mutex).
        assert!(parse_command_line(r#"{"id":"b1","cmd":"git status","tags":["git:"]}"#).is_err());
        assert!(parse_command_line(r#"{"id":"b2","cmd":"git status","tags":["git:  "]}"#).is_err());
        // Tag > 64 caractères.
        let long = "x".repeat(65);
        let line = format!(r#"{{"id":"b3","cmd":"echo","tags":["{long}"]}}"#);
        assert!(parse_command_line(&line).is_err());
        // Plus de 8 tags.
        let many = (0..9)
            .map(|i| format!("\"t{i}\""))
            .collect::<Vec<_>>()
            .join(",");
        let line = format!(r#"{{"id":"b4","cmd":"echo","tags":[{many}]}}"#);
        assert!(parse_command_line(&line).is_err());
        // Lane avec caractère de contrôle.
        assert!(
            parse_command_line("{\"id\":\"b5\",\"cmd\":\"echo\",\"lane\":\"W\\u0001X\"}").is_err()
        );
        // Lane > 64 caractères.
        let long_lane = "w".repeat(65);
        let line = format!(r#"{{"id":"b6","cmd":"echo","lane":"{long_lane}"}}"#);
        assert!(parse_command_line(&line).is_err());
        // Tag vide / lane vide refusés.
        assert!(parse_command_line(r#"{"id":"b7","cmd":"echo","tags":[""]}"#).is_err());
        assert!(parse_command_line(r#"{"id":"b8","cmd":"echo","lane":""}"#).is_err());
        // Bornes exactes acceptées : 8 tags de 64, lane de 64.
        let ok_tags = (0..8)
            .map(|_| format!("\"{}\"", "y".repeat(64)))
            .collect::<Vec<_>>()
            .join(",");
        let line = format!(
            r#"{{"id":"b9","cmd":"echo","lane":"{}","tags":[{ok_tags}]}}"#,
            "w".repeat(64)
        );
        assert!(parse_command_line(&line).is_ok());
    }

    #[test]
    fn parse_champs_inconnus_ignores() {
        let c = parse_command_line(
            r#"{"id":"c1","cmd":"echo","lane":"W1","tags":["net"],"futur":{"x":1},"autre":42}"#,
        )
        .unwrap();
        assert_eq!(c.lane.as_deref(), Some("W1"));
        assert!(is_net(&c));
    }

    #[test]
    fn detection_git_gh_robuste() {
        let mk = |cmd: &str| CommandLine {
            id: "d1".to_string(),
            ts: None,
            cmd: cmd.to_string(),
            cwd: Some(r"C:\Users\Alice Exemple\Documents\DEV\Ytap".to_string()),
            lane: None,
            tags: Vec::new(),
        };
        assert!(is_git(&mk("git status")));
        assert!(is_git(&mk("git -C C:\\repo push")));
        assert!(is_git(&mk("cd C:\\repo; git merge main")));
        assert!(is_git(&mk(
            "& 'C:\\Program Files\\Git\\bin\\git.exe' status"
        )));
        assert!(is_gh(&mk("& 'C:\\Users\\Public\\gh\\bin\\gh.exe' pr list")));
        assert!(is_gh(&mk("gh pr merge 3")));
        assert!(is_gh(&mk("git push; gh release create v1")));
        // Faux positifs évidents évités : mentions dans des chaînes/arguments.
        assert!(!is_git(&mk("Write-Output 'git status'")));
        assert!(!is_gh(&mk("Write-Output \"gh pr list\"")));
        assert!(!is_git(&mk("echo github")));
        assert!(!is_gh(&mk("Get-Content gh-notes.txt")));
        assert!(!is_git(&mk("cargo test")));
        // Ensemble de clés mutex : tag normalisé + racine cwd (croisé).
        let mut tagged = mk("git status");
        tagged.tags = vec!["git:Eve".to_string()];
        assert!(git_mutex_keys(&tagged).contains(&"repo:eve".to_string()));
        let untagged = mk("git status");
        let keys = git_mutex_keys(&untagged);
        assert!(keys.contains(&"repo:ytap".to_string()), "{keys:?}");
        assert!(
            keys.contains(&r"path:c:\users\alice exemple\documents\dev\ytap".to_string()),
            "{keys:?}"
        );
        assert!(git_mutex_keys(&mk("cargo test")).is_empty());
        assert_eq!(
            repo_key_from_cwd(Some(r"C:\Repo\Sub\\")).as_deref(),
            Some(r"c:\repo\sub")
        );
        assert_eq!(repo_key_from_cwd(None), None);
        assert_eq!(repo_key_from_cwd(Some("  ")), None);
    }

    #[test]
    fn tags_casse_insensible_et_git_multiple() {
        // Reconnaissance insensible à la casse (documentée) : GIT:/Heavy/NET.
        let c = parse_command_line(
            r#"{"id":"t1","cmd":"git status","tags":["GIT:Eve","Heavy","NET"]}"#,
        )
        .unwrap();
        assert_eq!(git_repo_tag(&c), Some("Eve"));
        assert!(is_heavy(&c));
        assert!(is_net(&c));
        assert!(git_mutex_keys(&c).contains(&"repo:eve".to_string()));
        // Plus d'un tag git: = ligne invalide, quelle que soit la casse.
        assert!(
            parse_command_line(r#"{"id":"t2","cmd":"git status","tags":["git:A","git:B"]}"#)
                .is_err()
        );
        assert!(
            parse_command_line(r#"{"id":"t3","cmd":"git status","tags":["git:A","GIT:B"]}"#)
                .is_err()
        );
        assert!(parse_command_line(r#"{"id":"t4","cmd":"git status","tags":["GIT:"]}"#).is_err());
    }

    #[test]
    fn detection_git_cible_cd_et_sous_invocation() {
        let mk = |cmd: &str, cwd: Option<&str>| CommandLine {
            id: "d2".to_string(),
            ts: None,
            cmd: cmd.to_string(),
            cwd: cwd.map(|c| c.to_string()),
            lane: None,
            tags: Vec::new(),
        };
        let eve = Some(r"C:\DEV\Eve");
        let has = |cmd: &str, cwd: Option<&str>, key: &str| {
            git_mutex_keys(&mk(cmd, cwd)).contains(&key.to_string())
        };
        // git -C <repo> : sérialisé sur le repo cible, pas seulement le cwd.
        assert!(has(r"git -C C:\DEV\Ytap status", eve, "repo:ytap"));
        assert!(has(r"git -C'C:\DEV\Ytap' status", eve, "repo:ytap"));
        // cd / Set-Location avant git dans la même commande.
        assert!(has(r"cd C:\DEV\Ytap; git status", eve, "repo:ytap"));
        assert!(has(
            r"Set-Location -LiteralPath 'C:\DEV\Ytap'; git status",
            eve,
            "repo:ytap"
        ));
        // Sous-invocations cmd /c et powershell -Command, affectation $x =.
        assert!(has(r"cmd /c git -C C:\DEV\Ytap status", eve, "repo:ytap"));
        assert!(has(
            r#"powershell -Command "git -C C:\DEV\Ytap status""#,
            eve,
            "repo:ytap"
        ));
        assert!(has(r"$x = git -C C:\DEV\Ytap status", eve, "repo:ytap"));
        assert!(is_gh(&mk(r"$x = gh pr list", eve)));
        assert!(is_git(&mk(r"cmd /c git status", eve)));
        assert!(is_gh(&mk(r#"powershell -Command "gh pr list""#, eve)));
        // Git sans cible exploitable : mutex global prudent.
        assert!(has("git status", None, "global"));
        assert!(has(r"git -C ..\Ytap status", None, "global"));
        // .. lexical sur chemin inexistant normalisé.
        assert_eq!(
            repo_key_from_cwd(Some(r"C:\ZZZ-inexistant\Eve\sub\..\autre")).as_deref(),
            Some(r"c:\zzz-inexistant\eve\autre")
        );
    }

    #[test]
    fn resolution_relative_chainee_cd_git_c_push_pop() {
        // Fixture réelle : <tmp>/DEV/Eve/.git + Eve/eve-console-app,
        // cwd = <tmp>/DEV (cas revue ronde 2 : cd Eve; cd eve-console-app).
        let dev = std::env::temp_dir().join(format!("eve-chaine-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dev);
        std::fs::create_dir_all(dev.join("Eve").join(".git")).unwrap();
        std::fs::create_dir_all(dev.join("Eve").join("eve-console-app")).unwrap();
        std::fs::create_dir_all(dev.join("Ytap").join(".git")).unwrap();
        let mk = |cmd: &str| CommandLine {
            id: "r2".to_string(),
            ts: None,
            cmd: cmd.to_string(),
            cwd: Some(dev.to_string_lossy().to_string()),
            lane: None,
            tags: Vec::new(),
        };
        let has = |cmd: &str, key: &str| git_mutex_keys(&mk(cmd)).contains(&key.to_string());
        // cd successifs relatifs au répertoire courant suivi, pas au cwd.
        assert!(has("cd Eve; cd eve-console-app; git status", "repo:eve"));
        assert!(!has(
            "cd Eve; cd eve-console-app; git status",
            "repo:eve-console-app"
        ));
        assert!(has(
            "Set-Location Eve; Set-Location eve-console-app; git status",
            "repo:eve"
        ));
        // git -C relatif résolu contre le cd précédent.
        assert!(has("cd Eve; git -C eve-console-app status", "repo:eve"));
        // cd .. remonte d'un cran depuis le courant suivi.
        assert!(has(
            "cd Eve\\eve-console-app; cd ..; git status",
            "repo:eve"
        ));
        assert!(has("cd Eve; cd ..; cd Ytap; git status", "repo:ytap"));
        // Push-Location/Pop-Location : pile restaurée.
        assert!(has("Push-Location Eve; git status", "repo:eve"));
        assert!(has(
            "Push-Location Eve; Pop-Location; cd Ytap; git status",
            "repo:ytap"
        ));
        assert!(has("pushd Eve; popd; cd Ytap; git status", "repo:ytap"));
        // Pop sans push : courant inconnu, mutex global prudent.
        assert!(has("Pop-Location; git status", "global"));
        // Tag .git insensible à la casse : même clé que repo:eve.
        for tag in ["git:Eve.git", "git:Eve.GIT", "git:Eve.Git"] {
            let mut c = mk("git status");
            c.tags = vec![tag.to_string()];
            assert!(
                git_mutex_keys(&c).contains(&"repo:eve".to_string()),
                "{tag}: {:?}",
                git_mutex_keys(&c)
            );
        }
        let _ = std::fs::remove_dir_all(&dev);
    }

    #[test]
    fn tag_et_dossier_unicode_sans_panic_suffixe_git() {
        // Ronde 3 must 1 : `€abc` (6 octets) faisait paniquer le slice
        // `base[len-4..]` en plein caractère multi-octet.
        let mk = |cwd: Option<&str>, tags: Vec<String>| CommandLine {
            id: "u1".to_string(),
            ts: None,
            cmd: "git status".to_string(),
            cwd: cwd.map(|c| c.to_string()),
            lane: None,
            tags,
        };
        let tagged = mk(None, vec!["git:€abc".to_string()]);
        assert!(
            git_mutex_keys(&tagged).contains(&"repo:€abc".to_string()),
            "{:?}",
            git_mutex_keys(&tagged)
        );
        let tagged_git = mk(None, vec!["git:€abc.GIT".to_string()]);
        assert!(git_mutex_keys(&tagged_git).contains(&"repo:€abc".to_string()));
        let folder = mk(Some(r"C:\DEV\€abc"), Vec::new());
        assert!(
            git_mutex_keys(&folder).contains(&"repo:€abc".to_string()),
            "{:?}",
            git_mutex_keys(&folder)
        );
        assert_eq!(strip_dot_git_suffix("€abc"), "€abc");
        assert_eq!(strip_dot_git_suffix("€abc.git"), "€abc");
    }

    #[test]
    fn git_c_repete_chaine_git_dir_work_tree_stackname() {
        // Ronde 3 must 2 : chaque `-C` est relatif au précédent.
        let dev = std::env::temp_dir().join(format!("eve-chaine3-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dev);
        std::fs::create_dir_all(dev.join("eve").join("repos").join("Eve").join(".git")).unwrap();
        std::fs::create_dir_all(dev.join("Ytap").join(".git")).unwrap();
        let mk = |cmd: &str| CommandLine {
            id: "r3".to_string(),
            ts: None,
            cmd: cmd.to_string(),
            cwd: Some(dev.to_string_lossy().to_string()),
            lane: None,
            tags: Vec::new(),
        };
        let has = |cmd: &str, key: &str| git_mutex_keys(&mk(cmd)).contains(&key.to_string());
        // Cas prouvé en re-revue : cwd=DEV.
        let chained = r"git -C eve\repos\Eve -C ..\..\..\Ytap status";
        assert!(
            has(chained, "repo:ytap"),
            "{:?}",
            git_mutex_keys(&mk(chained))
        );
        assert!(
            !has(chained, "repo:eve"),
            "{:?}",
            git_mutex_keys(&mk(chained))
        );
        // Forme attachée chaînée.
        assert!(has(
            r"git -Ceve\repos\Eve -C..\..\..\Ytap status",
            "repo:ytap"
        ));
        // `--git-dir` relatif : interprété après la chaîne `-C`, même
        // placé avant elle dans la ligne (sémantique git).
        assert!(has(
            r"git --git-dir=.git -C eve\repos\Eve status",
            "repo:eve"
        ));
        // `--work-tree` + `--git-dir` combinés : les deux cibles sont
        // sérialisées (work-tree Ytap, git-dir Eve).
        let combined = r"git -C eve\repos\Eve --work-tree=..\..\..\Ytap --git-dir=.git status";
        assert!(
            has(combined, "repo:ytap"),
            "{:?}",
            git_mutex_keys(&mk(combined))
        );
        assert!(
            has(combined, "repo:eve"),
            "{:?}",
            git_mutex_keys(&mk(combined))
        );
        // `-StackName` : pile nommée inconnue de nous = global prudent.
        assert!(has(
            "Push-Location -StackName foo eve; git status",
            "global"
        ));
        assert!(has(
            "Push-Location eve; Pop-Location -StackName foo; git status",
            "global"
        ));
        let _ = std::fs::remove_dir_all(&dev);
    }

    #[test]
    fn cible_effective_ajoutee_si_un_seul_drapeau_git() {
        // Ronde 3 must : un seul de --git-dir/--work-tree laisse git
        // découvrir l'autre moitié depuis le répertoire effectif
        // (-C chaîné ou cd suivi) : cette cible doit être sérialisée,
        // sinon aucune intersection avec un git plain du même repo.
        let dev = std::env::temp_dir().join(format!("eve-cible-eff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dev);
        std::fs::create_dir_all(dev.join("Eve").join(".git")).unwrap();
        std::fs::create_dir_all(dev.join("Ytap").join(".git")).unwrap();
        let mk = |cmd: &str, cwd: &std::path::Path| CommandLine {
            id: "r3b".to_string(),
            ts: None,
            cmd: cmd.to_string(),
            cwd: Some(cwd.to_string_lossy().to_string()),
            lane: None,
            tags: Vec::new(),
        };
        let has = |cmd: &str, key: &str| git_mutex_keys(&mk(cmd, &dev)).contains(&key.to_string());
        // -C + --work-tree seul : l'index découvert est Eve/.git.
        let a = mk(r"git -C Eve --work-tree=..\Ytap status", &dev);
        assert!(has(r"git -C Eve --work-tree=..\Ytap status", "repo:ytap"));
        assert!(
            git_mutex_keys(&a).contains(&"repo:eve".to_string()),
            "{:?}",
            git_mutex_keys(&a)
        );
        let plain = mk("git status", &dev.join("Eve"));
        assert!(git_keys_conflict(
            &git_mutex_keys(&a),
            &git_mutex_keys(&plain)
        ));
        // cd + --git-dir seul : le work-tree par défaut est Eve.
        assert!(has(
            r"cd Eve; git --git-dir=..\Ytap\.git status",
            "repo:ytap"
        ));
        assert!(
            has(r"cd Eve; git --git-dir=..\Ytap\.git status", "repo:eve"),
            "{:?}",
            git_mutex_keys(&mk(r"cd Eve; git --git-dir=..\Ytap\.git status", &dev))
        );
        // Combiné : les deux moitiés sont explicites, le répertoire
        // effectif (Eve) n'est pas ajouté.
        let combined = r"git -C Eve --work-tree=..\Ytap --git-dir=..\Ytap\.git status";
        assert!(
            has(combined, "repo:ytap"),
            "{:?}",
            git_mutex_keys(&mk(combined, &dev))
        );
        assert!(
            !has(combined, "repo:eve"),
            "{:?}",
            git_mutex_keys(&mk(combined, &dev))
        );
        // Aucun drapeau : inchangé (-C seul, cd + plain).
        assert!(has("git -C Eve status", "repo:eve"));
        assert!(!has("git -C Eve status", "repo:ytap"));
        assert!(has("cd Eve; git status", "repo:eve"));
        assert!(!has("cd Eve; git status", "repo:ytap"));
        let _ = std::fs::remove_dir_all(&dev);
    }
    #[test]
    fn repo_key_canonicalise_chemin_existant() {
        // Racine .git réelle : sous-dossier via .. remonte à la racine
        // canonicalisée (jonction/symlink/.. résolus par canonicalize).
        let root = std::env::temp_dir().join(format!("eve-repo-key-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(root.join("autre")).unwrap();
        let via = root.join("sub").join("..").join("autre");
        let key = repo_key_from_cwd(Some(&via.to_string_lossy())).unwrap();
        let canon = std::fs::canonicalize(&root).unwrap();
        let canon = canon
            .to_string_lossy()
            .trim_start_matches(r"\\?\")
            .to_lowercase();
        assert_eq!(key, canon);
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn config_generique_noms_et_hotes() {
        assert_eq!(parse_sender_name(None, DEFAULT_USER_NAME), "user");
        assert_eq!(
            parse_sender_name(Some(" alice "), DEFAULT_AGENT_NAME),
            "alice"
        );
        assert_eq!(parse_sender_name(Some("a b"), DEFAULT_USER_NAME), "user");
        assert_eq!(resolve_host(None, 8766), "127.0.0.1:8766");
        assert_eq!(resolve_host(Some("192.0.2.10"), 8765), "192.0.2.10:8765");
        assert_eq!(resolve_host(Some("invalide:0"), 8765), "127.0.0.1:8765");
        assert!(is_agent_sender("ancien-agent", "user"));
        assert!(!is_agent_sender("user", "user"));
    }

    #[test]
    fn historique_ancien_nom_agent_relu_tel_quel() {
        let json = r#"{"type":"msg","id":"h1","ts":"2026-12-20T21:00:00+01:00","from":"ancien-agent","text":"yo"}"#;
        match parse_ws_envelope(json).unwrap() {
            WsEvent::Msg(m) => assert!(m.from_eve),
            _ => panic!("variante Msg attendue"),
        }
        let chat = "{\"type\":\"msg\",\"id\":\"h2\",\"from\":\"ancien-agent\",\"ts\":\"2026-12-20T21:00:00+01:00\",\"text\":\"yo\"}\n";
        assert!(parse_chat(chat, 10)[0].from_eve);
    }
}
