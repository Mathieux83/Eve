//! Exécuteur intégré Eve Console v3 : assume le rôle d'Eve Run.
//! Contrat : `commands.jsonl` -> `results\<id>.txt` + `.exit` + `.meta`.
//! Prise en charge événementielle (watcher `notify`, ticket 15a0) ; repli
//! polling lent documenté par une note d'exécuteur si le watcher échoue.
//! Anti-doublon : battement de cœur du terminal eve-run (+ détection CIM),
//! claim atomique partagé, verrou d'exécution entre instances (ADR 0003
//! amendé). Un PowerShell frais par commande (ADR 0004 amendé).

use crate::data::{parse_command_line, CommandLine};
use notify::{RecursiveMode, Watcher};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// Repli si le watcher échoue : polling lent de `commands.jsonl`.
const FALLBACK_POLL_INTERVAL: Duration = Duration::from_secs(2);
/// Cadence de réessai d'acquisition du verrou quand il est détenu ailleurs.
const LOCK_RETRY_INTERVAL: Duration = Duration::from_secs(2);
const WAIT_TICK: Duration = Duration::from_millis(50);
const DETECT_CACHE: Duration = Duration::from_secs(3);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
const LOCK_MAX_AGE: Duration = Duration::from_secs(15);
const EVE_RUN_HEARTBEAT_MAX_AGE: Duration = Duration::from_secs(3);
const DETECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Au-delà, Eve (send-command.sh) a abandonné l'attente : commande expirée.
const COMMAND_EXPIRY: Duration = Duration::from_secs(600);
/// Timeout dur d'exécution d'une commande (défense anti-blocage) :
/// aligné sur l'expiry Eve Run.
const COMMAND_TIMEOUT: Duration = COMMAND_EXPIRY;

#[derive(Debug, Clone, PartialEq)]
pub enum ExecStatus {
    Ready,
    Running { id: String, cmd: String },
    PausedEveRun,
    HeldByOther,
    Disabled,
}

impl ExecStatus {
    pub fn label(&self) -> &'static str {
        match self {
            ExecStatus::Ready => "actif",
            ExecStatus::Running { .. } => "en cours",
            ExecStatus::PausedEveRun => "pause (terminal eve-run actif)",
            ExecStatus::HeldByOther => "détenu par une autre instance",
            ExecStatus::Disabled => "désactivé",
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self, ExecStatus::Ready | ExecStatus::Running { .. })
    }
}

/// Décision d'état de l'exécuteur (seam testé, ticket 03).
pub fn exec_state(enabled: bool, lock_held: bool, eve_run_present: bool) -> ExecStatus {
    if !enabled {
        ExecStatus::Disabled
    } else if !lock_held {
        ExecStatus::HeldByOther
    } else if eve_run_present {
        ExecStatus::PausedEveRun
    } else {
        ExecStatus::Ready
    }
}

// ---------------------------------------------------------------------------
// Ticket 15a : planificateur multi-voies (fonction pure), config rollback,
// mesure CPU. La config vit dans `eve-run-lanes.txt` (dossier Eve Run),
// relue par l'exécuteur à chaque tour (réveil d'entretien ≤ 3 s) :
//   lanes=3            (défaut, borné 1..=8)
//   single_queue=true  (rollback : FIFO strict séquentiel, sans redéploiement)
// Toute bascule est journalisée dans `results\lanes.log` et exposée à
// l'UI via `ExecEvent::Lanes` (mode file unique visible en 15c).
// ---------------------------------------------------------------------------

/// Seuil CPU de lancement des commandes `heavy` (spec T15).
const CPU_HEAVY_THRESHOLD: f32 = 85.0;
/// Nombre maximal de voies (borne dure spec).
const MAX_LANES: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaneConfig {
    pub lanes: usize,
    pub single_queue: bool,
}

impl Default for LaneConfig {
    fn default() -> Self {
        LaneConfig {
            lanes: 3,
            single_queue: false,
        }
    }
}

impl LaneConfig {
    /// Voies effectives : rollback = 1, sinon borné 1..=8.
    pub fn effective_lanes(&self) -> usize {
        if self.single_queue {
            1
        } else {
            self.lanes.clamp(1, MAX_LANES)
        }
    }
}

/// Parse `eve-run-lanes.txt` : lignes `clé=valeur`, `#` = commentaire,
/// clés inconnues et valeurs invalides ignorées (défaut conservé).
/// BOM UTF-8 toléré ; booléens `true`/`false` seuls (casse insensible).
pub fn parse_lane_config(text: &str) -> LaneConfig {
    let text = text.trim_start_matches('\u{feff}');
    let mut config = LaneConfig::default();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match (key.trim(), value.trim()) {
            ("lanes", v) => {
                if let Ok(n) = v.parse::<usize>() {
                    config.lanes = n;
                }
            }
            ("single_queue", v) => match v.to_lowercase().as_str() {
                "true" => config.single_queue = true,
                "false" => config.single_queue = false,
                _ => {}
            },
            _ => {}
        }
    }
    config
}

/// État d'une voie pour le planificateur : worker d'affinité stable
/// (conservé quand la voie se libère) et commande en cours.
#[derive(Debug, Clone, PartialEq)]
pub struct LaneState {
    pub index: usize,
    pub worker: Option<String>,
    pub running: Option<CommandLine>,
}

impl LaneState {
    pub fn free(index: usize) -> Self {
        LaneState {
            index,
            worker: None,
            running: None,
        }
    }
}

/// Assignation décidée par `plan` : commande `pending[pending_index]`
/// sur la voie `lane`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Assignment {
    pub pending_index: usize,
    pub lane: usize,
}

/// Faits de planificateur d'une commande, calculés une fois puis
/// mémoïsés par id dans la boucle (revue 15a échelle : clés mutex,
/// détections git/gh sans reparse à chaque tour ni par paire).
#[derive(Debug, Clone)]
struct CmdFacts {
    git_keys: Vec<String>,
    gh: bool,
    heavy: bool,
    net: bool,
}

fn facts_of(cmd: &CommandLine) -> CmdFacts {
    CmdFacts {
        git_keys: crate::data::git_mutex_keys(cmd),
        gh: crate::data::is_gh(cmd),
        heavy: crate::data::is_heavy(cmd),
        net: crate::data::is_net(cmd),
    }
}

/// Commande en cours (ou assignée dans ce plan) face au planificateur.
struct BusyCmd {
    id: String,
    worker: Option<String>,
    facts: CmdFacts,
}

/// Raison d'attente si inéligible (mutex git/gh, CPU heavy).
/// CPU inconnu (`None`, mesure impossible après amorçage) : fail-safe,
/// heavy différée ; les légères partent. Raison stable pour la
/// déduplication journal/snapshot ; la valeur mesurée est ajoutée à la
/// ligne `lanes.log` par l'appelant.
fn wait_reason_facts(facts: &CmdFacts, busy: &[BusyCmd], cpu_pct: Option<f32>) -> Option<String> {
    if facts.heavy {
        match cpu_pct {
            None => return Some("cpu inconnu (heavy différée)".to_string()),
            Some(pct) if pct >= CPU_HEAVY_THRESHOLD => {
                return Some("cpu >= 85% (heavy différée)".to_string())
            }
            _ => {}
        }
    }
    if !facts.git_keys.is_empty() {
        if let Some(blocker) = busy
            .iter()
            .find(|r| crate::data::git_keys_conflict(&facts.git_keys, &r.facts.git_keys))
        {
            return Some(format!(
                "mutex git {} (bloquée par {})",
                facts.git_keys.join("+"),
                blocker.id
            ));
        }
    }
    if facts.gh {
        if let Some(blocker) = busy.iter().find(|r| r.facts.gh) {
            return Some(format!("mutex gh (bloquée par {})", blocker.id));
        }
    }
    None
}

/// Planificateur pur (ticket 15a) : décide les lancements parmi les
/// commandes en attente (ordre d'arrivée = FIFO), sur les voies libres.
/// Garanties : plafond de voies effectives y compris en drain après
/// réduction de config (aucun refill au-delà, jamais de parallélisme
/// même worker), FIFO parmi les éligibles, affinité lane stable (ordre
/// intra-worker préservé), mutex git croisé tagué/non-tagué, mutex gh
/// global, heavy différée à CPU >= 85 % ou CPU inconnu (les légères
/// partent, rien en cours n'est tué), voie 0 préférée aux `net` sans
/// famine, `single_queue` OU `lanes = 1` = FIFO strict tête-de-file.
#[cfg(test)]
pub fn plan(
    pending: &[CommandLine],
    lanes: &[LaneState],
    cpu_pct: f32,
    config: &LaneConfig,
) -> Vec<Assignment> {
    plan_with_cpu(pending, lanes, Some(cpu_pct), config)
}

/// Variante CPU optionnel (`None` = mesure impossible, fail-safe heavy).
#[cfg(test)]
fn plan_with_cpu(
    pending: &[CommandLine],
    lanes: &[LaneState],
    cpu_pct: Option<f32>,
    config: &LaneConfig,
) -> Vec<Assignment> {
    let pending_facts: Vec<CmdFacts> = pending.iter().map(facts_of).collect();
    let running_facts: Vec<Option<CmdFacts>> = lanes
        .iter()
        .map(|l| l.running.as_ref().map(facts_of))
        .collect();
    plan_facts(
        pending,
        &pending_facts,
        lanes,
        &running_facts,
        cpu_pct,
        config,
    )
}

/// Variante à faits mémoïsés (boucle exécuteur, échelle 15a).
fn plan_cached(
    pending: &[CommandLine],
    lanes: &[LaneState],
    cpu_pct: Option<f32>,
    config: &LaneConfig,
    cache: &HashMap<String, CmdFacts>,
) -> Vec<Assignment> {
    let get = |cmd: &CommandLine| cache.get(&cmd.id).cloned().unwrap_or_else(|| facts_of(cmd));
    let pending_facts: Vec<CmdFacts> = pending.iter().map(&get).collect();
    let running_facts: Vec<Option<CmdFacts>> =
        lanes.iter().map(|l| l.running.as_ref().map(&get)).collect();
    plan_facts(
        pending,
        &pending_facts,
        lanes,
        &running_facts,
        cpu_pct,
        config,
    )
}

fn plan_facts(
    pending: &[CommandLine],
    pending_facts: &[CmdFacts],
    lanes: &[LaneState],
    running_facts: &[Option<CmdFacts>],
    cpu_pct: Option<f32>,
    config: &LaneConfig,
) -> Vec<Assignment> {
    let effective = config.effective_lanes().min(lanes.len());
    if effective == 0 || pending.is_empty() {
        return Vec::new();
    }
    let mut busy: Vec<BusyCmd> = lanes
        .iter()
        .zip(running_facts)
        .filter_map(|(lane, facts)| {
            lane.running.as_ref().map(|running| BusyCmd {
                id: running.id.clone(),
                worker: running.lane.clone(),
                facts: facts.clone().unwrap_or_else(|| facts_of(running)),
            })
        })
        .collect();

    if config.single_queue || effective == 1 {
        // FIFO strict : tête de file seulement, rien si une commande
        // tourne (y compris sur une voie hors config réduite, en drain).
        if !busy.is_empty() {
            return Vec::new();
        }
        if wait_reason_facts(&pending_facts[0], &busy, cpu_pct).is_some() {
            return Vec::new();
        }
        let lane = (0..effective)
            .find(|&i| lanes[i].running.is_none())
            .unwrap_or(0);
        return vec![Assignment {
            pending_index: 0,
            lane,
        }];
    }

    // Capacité en drain : les commandes en cours hors voies effectives
    // comptent dans le plafond, aucun refill au-delà.
    let capacity = effective.saturating_sub(busy.len());
    if capacity == 0 {
        return Vec::new();
    }
    let mut assignments: Vec<Assignment> = Vec::new();
    let mut taken: Vec<usize> = Vec::new();
    let mut blocked_workers: Vec<String> = Vec::new();

    for (idx, cmd) in pending.iter().enumerate() {
        if assignments.len() >= capacity {
            break;
        }
        if let Some(worker) = &cmd.lane {
            if blocked_workers.contains(worker) {
                continue;
            }
        }
        let block = |blocked: &mut Vec<String>, cmd: &CommandLine| {
            if let Some(worker) = &cmd.lane {
                if !blocked.contains(worker) {
                    blocked.push(worker.clone());
                }
            }
        };
        // Jamais de parallélisme même worker (y compris voie en drain).
        let same_worker_running = cmd
            .lane
            .as_ref()
            .is_some_and(|w| busy.iter().any(|b| b.worker.as_ref() == Some(w)));
        if same_worker_running || wait_reason_facts(&pending_facts[idx], &busy, cpu_pct).is_some() {
            block(&mut blocked_workers, cmd);
            continue;
        }
        let free: Vec<usize> = (0..effective)
            .filter(|&i| lanes[i].running.is_none() && !taken.contains(&i))
            .collect();
        if free.is_empty() {
            block(&mut blocked_workers, cmd);
            continue;
        }
        let chosen = choose_lane(
            cmd,
            &pending_facts[idx],
            pending,
            pending_facts,
            lanes,
            effective,
            &free,
            &busy,
            cpu_pct,
            &assignments,
        );
        match chosen {
            Some(lane) => {
                taken.push(lane);
                busy.push(BusyCmd {
                    id: cmd.id.clone(),
                    worker: cmd.lane.clone(),
                    facts: pending_facts[idx].clone(),
                });
                assignments.push(Assignment {
                    pending_index: idx,
                    lane,
                });
            }
            None => block(&mut blocked_workers, cmd),
        }
    }
    assignments
}

/// Choix de voie pour une commande éligible. Affinité : la voie du
/// worker si elle existe (libre sinon attente) ; sinon voie libre sans
/// worker, sinon voie libre dont le worker n'a rien en attente ni en
/// cours (réassignation d'une affinité inactive, anti-famine).
/// Sans affinité : première voie libre, sauf voie 0 réservée à une
/// commande `net` éligible en attente quand une autre voie est libre
/// (préférence net) ou quand c'est la seule voie libre.
#[allow(clippy::too_many_arguments)]
fn choose_lane(
    cmd: &CommandLine,
    facts: &CmdFacts,
    pending: &[CommandLine],
    pending_facts: &[CmdFacts],
    lanes: &[LaneState],
    effective: usize,
    free: &[usize],
    busy: &[BusyCmd],
    cpu_pct: Option<f32>,
    assignments: &[Assignment],
) -> Option<usize> {
    if let Some(worker) = &cmd.lane {
        if let Some(affinity) = lanes
            .iter()
            .filter(|l| l.index < effective)
            .find(|l| l.worker.as_deref() == Some(worker.as_str()))
        {
            return free.contains(&affinity.index).then_some(affinity.index);
        }
        if let Some(&lane) = free.iter().find(|&&i| lanes[i].worker.is_none()) {
            return Some(lane);
        }
        return free.iter().copied().find(|&i| {
            let owner = lanes[i].worker.as_deref().unwrap_or_default();
            !pending.iter().any(|p| p.lane.as_deref() == Some(owner))
                && !busy.iter().any(|b| b.worker.as_deref() == Some(owner))
        });
    }
    if facts.net {
        if free.contains(&0) {
            return Some(0);
        }
        return free.first().copied();
    }
    let net_waiting = pending.iter().enumerate().any(|(i, p)| {
        pending_facts[i].net
            && p.lane.is_none()
            && !assignments.iter().any(|a| a.pending_index == i)
            && wait_reason_facts(&pending_facts[i], busy, cpu_pct).is_none()
    });
    if net_waiting && free.contains(&0) {
        return free.iter().copied().find(|&i| i != 0);
    }
    free.first().copied()
}

/// Échantillon GetSystemTimes (idle, kernel, user).
type CpuSample = (u64, u64, u64);

/// Pourcentage CPU total entre deux échantillons GetSystemTimes
/// (idle, kernel, user ; kernel inclut idle). `None` si aucun temps
/// mesurable ne s'est écoulé : inconnu, jamais 0.0 caché (ronde 2).
/// Pur, testé.
pub fn cpu_pct_from_samples(prev: CpuSample, cur: CpuSample) -> Option<f32> {
    let idle = cur.0.saturating_sub(prev.0) as f64;
    let total = (cur.1.saturating_sub(prev.1) + cur.2.saturating_sub(prev.2)) as f64;
    if total <= 0.0 {
        return None;
    }
    Some(((1.0 - idle / total) * 100.0).clamp(0.0, 100.0) as f32)
}

/// État d'échantillonnage CPU (ronde 2, fail-safe complet) : tant
/// qu'aucune mesure réelle n'existe (premier GetSystemTimes en échec,
/// amorçage à un seul échantillon, fenêtre 250 ms non écoulée),
/// `update` rend `None` — le planificateur diffère les `heavy`.
/// Un échec transitoire rend `None` sans perdre l'échantillon de
/// référence : l'amorçage/la reprise sont réessayés à l'appel suivant.
#[derive(Default)]
struct CpuMeter {
    state: Option<(CpuSample, Instant, Option<f32>)>,
}

impl CpuMeter {
    fn update(&mut self, sample: Option<CpuSample>, now: Instant) -> Option<f32> {
        let sample = sample?;
        match self.state {
            None => {
                self.state = Some((sample, now, None));
                None
            }
            Some((prev, at, cached)) => {
                if now.duration_since(at) < Duration::from_millis(250) {
                    return cached;
                }
                let pct = cpu_pct_from_samples(prev, sample);
                if pct.is_some() {
                    self.state = Some((sample, now, pct));
                }
                pct
            }
        }
    }
}

/// Échantillon (idle, kernel, user) via GetSystemTimes (Windows),
/// implémentation partagée `eve-system-times` (audit Nice 9).
fn cpu_sample() -> Option<CpuSample> {
    eve_system_times::system_times()
}

/// CPU total % mesuré entre appels (cache 250 ms). `None` tant
/// qu'aucune mesure réelle n'existe (amorçage, GetSystemTimes en
/// échec, non-Windows) : le planificateur diffère alors les `heavy`
/// (fail-safe complet, jamais de 0.0 caché ni de fail-open).
pub fn cpu_total_pct() -> Option<f32> {
    use std::sync::Mutex;
    static METER: Mutex<CpuMeter> = Mutex::new(CpuMeter { state: None });
    let mut meter = METER.lock().unwrap_or_else(|e| e.into_inner());
    meter.update(cpu_sample(), Instant::now())
}

/// État d'une voie exposé à l'UI (cartes 15c).
#[derive(Debug, Clone, PartialEq)]
pub struct LaneStatus {
    pub index: usize,
    /// Worker de la commande en cours (`lane` de la commande),
    /// jamais l'affinité périmée d'une commande précédente.
    pub worker: Option<String>,
    /// Affinité stable de la voie, affichée seulement voie libre
    /// (« assignée à X »).
    pub affinity: Option<String>,
    pub running_id: Option<String>,
    pub cmd: Option<String>,
    pub tags: Vec<String>,
    pub started_ts: Option<String>,
    /// Latence de prise en charge de la commande en cours
    /// (`start_ts - enqueue_ts` du `.meta`), si saine.
    pub latency_ms: Option<i64>,
    /// Profondeur de file à l'arrivée de la commande en cours.
    pub queue_depth: Option<usize>,
}

/// Commande en attente différée et sa raison (mutex, CPU) pour l'UI.
#[derive(Debug, Clone, PartialEq)]
pub struct DeferredInfo {
    pub id: String,
    pub reason: String,
    /// Commande différée tronquée (identifiable sans l'id brut).
    pub cmd: String,
    /// Worker demandeur, si la commande en déclare un.
    pub worker: Option<String>,
}

/// Instantané des voies exposé à l'UI : mode rollback visible
/// (`single_queue`), voies effectives, file et différés.
#[derive(Debug, Clone, PartialEq)]
pub struct LanesSnapshot {
    pub lanes: Vec<LaneStatus>,
    pub single_queue: bool,
    pub effective_lanes: usize,
    pub pending_count: usize,
    /// CPU total arrondi à 5 % ; `None` = inconnu (aucune mesure
    /// réelle), jamais 0 caché — 15c l'affichera honnêtement.
    pub cpu_pct: Option<u32>,
    pub deferred: Vec<DeferredInfo>,
}

pub enum ExecEvent {
    Status(ExecStatus),
    Note(String),
    InvalidLine(String),
    // id conserve pour l'affichage par commande (non lu pour l'instant).
    #[allow(dead_code)]
    Output {
        id: String,
    },
    /// Instantané des voies (ticket 15a, cartes UI en 15c).
    Lanes(LanesSnapshot),
}

pub enum ExecControl {
    SetEnabled(bool),
    /// Arrêt d'une voie (ticket 15a) : code 130 sur cette voie seule.
    /// Bouton par carte en 15c ; déjà émis par les tests 15a.
    #[allow(dead_code)]
    StopLane(usize),
    /// Arrêt de toutes les voies (code 130 chacune).
    StopAll,
    /// Fermeture de l'app (spec Q7) : voies tuées par arbre, `.exit`
    /// 130 écrits, puis le thread exécuteur se termine (borné).
    /// Émis par `on_exit`/`Drop` de l'app et par les tests.
    Shutdown,
}

/// Mode d'obtention du watcher `commands.jsonl` (seam testé, ticket 15a0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WatcherSetup {
    /// Watcher `notify` réel ; échec de création => repli polling documenté.
    Real,
    /// Watcher créé mais événements avalés : simule un événement manqué.
    #[cfg(test)]
    Silent,
    /// Création du watcher impossible : simule l'indisponibilité du watcher.
    #[cfg(test)]
    Failing,
    /// Watcher créé puis erreur runtime signalée : simule un watcher qui
    /// meurt après le setup (revue ticket 15a0).
    #[cfg(test)]
    ErroringRuntime,
}

fn no_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
}

/// Encodage base64 standard (pour transmettre commande/cwd à PowerShell
/// sans aucun souci de quoting).
pub fn base64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[((n >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Claim atomique d'une commande : crée `results\<id>.claim` en create_new
/// (pid du propriétaire dedans). Faux si le claim ou le `.exit` existe déjà.
pub fn claim_command(results_dir: &Path, id: &str) -> bool {
    if results_dir.join(format!("{id}.exit")).exists() {
        return false;
    }
    let claim = results_dir.join(format!("{id}.claim"));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&claim)
    {
        Ok(mut f) => {
            let _ = write!(f, "{}", std::process::id());
            true
        }
        Err(_) => false,
    }
}

/// Pid propriétaire d'un claim, si lisible.
pub fn claim_pid(results_dir: &Path, id: &str) -> Option<u32> {
    std::fs::read_to_string(results_dir.join(format!("{id}.claim")))
        .ok()
        .and_then(|s| s.trim().parse().ok())
}

/// Un pid figure-t-il dans une sortie `tasklist` ? (seam testé)
pub fn pid_alive_in(tasklist_output: &str, pid: u32) -> bool {
    tasklist_output
        .lines()
        .any(|l| l.split_whitespace().any(|tok| tok == pid.to_string()))
}

pub fn pid_alive(pid: u32) -> bool {
    let mut cmd = Command::new("tasklist");
    cmd.args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    no_window(&mut cmd);
    match cmd.output() {
        Ok(out) => pid_alive_in(&String::from_utf8_lossy(&out.stdout), pid),
        Err(_) => false,
    }
}

/// Pid embarqué dans le nom d'un temporaire de l'exécuteur, si le nom suit
/// un des deux schémas créés par ce module :
/// `eve-wrapper-{pid}-{n}.ps1` (pid de l'app) et
/// `eve-run-{leaf}-{pid}.{ps1,out,err}` (pid du wrapper PowerShell).
/// Tout autre nom retourne `None` (jamais supprimé par le balayage).
fn temp_file_pid(name: &str) -> Option<u32> {
    if let Some(rest) = name.strip_prefix("eve-wrapper-") {
        let stem = rest.strip_suffix(".ps1")?;
        return stem.split('-').next()?.parse().ok().filter(|pid| *pid != 0);
    }
    if let Some(rest) = name.strip_prefix("eve-run-") {
        let stem = [".ps1", ".out", ".err"]
            .iter()
            .find_map(|ext| rest.strip_suffix(ext))?;
        // Le leaf peut contenir des '-' : le pid est le dernier segment.
        let (leaf, pid) = stem.rsplit_once('-')?;
        if leaf.is_empty() {
            return None;
        }
        return pid.parse().ok().filter(|pid| *pid != 0);
    }
    None
}

/// Comme `pid_alive`, mais un échec de `tasklist` vaut « vivant »
/// (inconnu) : le balayage ne supprime que sur un pid prouvé mort.
fn pid_alive_strict(pid: u32) -> bool {
    let mut cmd = Command::new("tasklist");
    cmd.args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    no_window(&mut cmd);
    match cmd.output() {
        Ok(out) => pid_alive_in(&String::from_utf8_lossy(&out.stdout), pid),
        Err(_) => true,
    }
}

/// Balayage des temporaires périmés d'un dossier (au démarrage de
/// l'exécuteur). Critère de péremption, le plus sûr : le pid embarqué dans
/// le nom est mort. Un temporaire d'une exécution en cours porte toujours
/// un pid vivant (le wrapper PowerShell crée ses `eve-run-*` lui-même,
/// l'app crée ses `eve-wrapper-*` avant le spawn), donc rien en cours
/// n'est supprimé, y compris par une autre instance de l'app. Un pid
/// réutilisé par un processus sans rapport conserve le fichier (fuite
/// temporaire, jamais de suppression à tort) ; un petit-fils détaché
/// tenant encore les handles fait échouer la suppression, réessayée au
/// prochain démarrage. Retourne (supprimés, échecs) ; les échecs sont
/// journalisés par l'appelant et ne bloquent jamais le démarrage.
pub fn sweep_temp_dir(dir: &Path, alive: &dyn Fn(u32) -> bool) -> (usize, Vec<PathBuf>) {
    let mut removed = 0usize;
    let mut failed: Vec<PathBuf> = Vec::new();
    let mut alive_cache: std::collections::HashMap<u32, bool> = std::collections::HashMap::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return (removed, failed),
    };
    for entry in entries.flatten() {
        if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(pid) = temp_file_pid(&name) else {
            continue;
        };
        if pid == std::process::id() {
            continue;
        }
        let is_alive = *alive_cache.entry(pid).or_insert_with(|| alive(pid));
        if is_alive {
            continue;
        }
        match std::fs::remove_file(entry.path()) {
            Ok(()) => removed += 1,
            Err(_) => failed.push(entry.path()),
        }
    }
    (removed, failed)
}

#[derive(Debug, PartialEq)]
pub enum RunOutcome {
    Completed(i32),
    Skipped,
}

/// Écrit le `.exit` (tmp + rename). Faux si l'écriture échoue.
pub fn write_exit(results_dir: &Path, id: &str, code: i32) -> bool {
    let tmp = results_dir.join(format!("{id}.exit.tmp"));
    let dst = results_dir.join(format!("{id}.exit"));
    std::fs::write(&tmp, code.to_string()).is_ok() && std::fs::rename(&tmp, &dst).is_ok()
}

/// Métadonnées d'exécution d'une commande (ticket 15a0), écrites dans
/// `results\<id>.meta`. Timestamps RFC 3339 UTC ; `queue_depth` est le
/// nombre de commandes en attente devant celle-ci à son enqueue.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CommandMeta {
    pub enqueue_ts: String,
    pub start_ts: String,
    pub end_ts: String,
    pub queue_depth: usize,
    /// Voie assignée (ticket 15a), absente des anciens .meta.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lane: Option<usize>,
    /// Repo git (tag ou déduit du cwd, ticket 15a), si applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
}

/// Écrit le `.meta` (tmp + rename, comme `.exit`). Faux si l'écriture échoue.
pub fn write_meta(results_dir: &Path, id: &str, meta: &CommandMeta) -> bool {
    let Ok(json) = serde_json::to_string(meta) else {
        return false;
    };
    let tmp = results_dir.join(format!("{id}.meta.tmp"));
    let dst = results_dir.join(format!("{id}.meta"));
    std::fs::write(&tmp, json).is_ok() && std::fs::rename(&tmp, &dst).is_ok()
}

/// Timestamp courant au format des `.meta` (RFC 3339 UTC, millisecondes).
fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn spawn_powershell(script: &str) -> std::io::Result<(Child, PathBuf)> {
    // Lancement par fichier : `powershell -Command -` (stdin) abandonne
    // silencieusement les blocs multi-lignes (function/try/while),
    // prouvé le 21 Dec 2026. Le fichier temporaire est supprimé par
    // l'appelant après la sortie du processus.
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let path = std::env::temp_dir().join(format!("eve-wrapper-{}-{}.ps1", std::process::id(), n));
    std::fs::write(&path, script)?;
    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
    ])
    .arg(&path)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    no_window(&mut cmd);
    match cmd.spawn() {
        Ok(child) => Ok((child, path)),
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            Err(e)
        }
    }
}

/// Descendants (DFS borné par la déduplication, cycles ignorés) d'un pid dans des paires
/// (pid, ppid). Pur, testé.
fn descendants_from_pairs(pairs: &[(u32, u32)], root: u32) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    let mut frontier = vec![root];
    while let Some(parent) = frontier.pop() {
        for &(pid, ppid) in pairs {
            if ppid == parent && pid != root && !out.contains(&pid) {
                out.push(pid);
                frontier.push(pid);
            }
        }
    }
    out
}

/// Paires (pid, ppid) de tous les processus (snapshot Toolhelp32).
#[cfg(windows)]
fn process_pairs() -> Vec<(u32, u32)> {
    #[repr(C)]
    struct ProcessEntry32W {
        size: u32,
        usage: u32,
        pid: u32,
        default_heap_id: usize,
        module_id: u32,
        threads: u32,
        parent_pid: u32,
        pri_class_base: i32,
        flags: u32,
        exe_file: [u16; 260],
    }
    extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
        fn Process32FirstW(snapshot: isize, entry: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(snapshot: isize, entry: *mut ProcessEntry32W) -> i32;
        fn CloseHandle(handle: isize) -> i32;
    }
    const TH32CS_SNAPPROCESS: u32 = 0x2;
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == -1 {
        return Vec::new();
    }
    let mut pairs = Vec::new();
    let mut entry = ProcessEntry32W {
        size: std::mem::size_of::<ProcessEntry32W>() as u32,
        usage: 0,
        pid: 0,
        default_heap_id: 0,
        module_id: 0,
        threads: 0,
        parent_pid: 0,
        pri_class_base: 0,
        flags: 0,
        exe_file: [0; 260],
    };
    let mut ok = unsafe { Process32FirstW(snapshot, &mut entry) };
    while ok != 0 {
        pairs.push((entry.pid, entry.parent_pid));
        entry.size = std::mem::size_of::<ProcessEntry32W>() as u32;
        ok = unsafe { Process32NextW(snapshot, &mut entry) };
    }
    unsafe { CloseHandle(snapshot) };
    pairs
}

#[cfg(not(windows))]
fn process_pairs() -> Vec<(u32, u32)> {
    Vec::new()
}

/// Descendants vivants d'un pid, énumérés avant tout kill (après la
/// mort du parent, les liens ppid ne sont plus fiables).
fn descendants_of(root: u32) -> Vec<u32> {
    descendants_from_pairs(&process_pairs(), root)
}

/// Descendant épinglé par un handle ouvert dès l'énumération
/// (ronde 3) : le handle désigne le processus d'origine, son PID ne
/// peut pas être réutilisé par un étranger tant qu'il est ouvert —
/// `TerminateProcess` via le handle ne peut donc pas tuer un
/// innocent né après la mort du descendant pendant le `taskkill`.
struct PinnedDescendant {
    pid: u32,
    #[cfg(windows)]
    handle: isize,
}

#[cfg(windows)]
impl Drop for PinnedDescendant {
    fn drop(&mut self) {
        if self.handle != 0 {
            extern "system" {
                fn CloseHandle(handle: isize) -> i32;
            }
            unsafe { CloseHandle(self.handle) };
        }
    }
}

/// Ouvre (épingle) un handle `TERMINATE|SYNCHRONIZE` par descendant,
/// immédiatement après leur énumération. Handle 0 si le processus
/// est déjà mort ou inaccessible (le second `taskkill` borné du
/// repli reste le filet).
#[cfg(windows)]
fn pin_descendants(descendants: &[u32]) -> Vec<PinnedDescendant> {
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
    }
    const PROCESS_TERMINATE: u32 = 0x1;
    const PROCESS_SYNCHRONIZE: u32 = 0x0010_0000;
    descendants
        .iter()
        .map(|&pid| PinnedDescendant {
            pid,
            handle: unsafe { OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, pid) },
        })
        .collect()
}

#[cfg(not(windows))]
fn pin_descendants(descendants: &[u32]) -> Vec<PinnedDescendant> {
    descendants
        .iter()
        .map(|&pid| PinnedDescendant { pid })
        .collect()
}

/// Tue les descendants épinglés (feuilles d'abord : l'ordre DFS
/// préfixe inversé met chaque descendant avant son parent) via leur
/// handle, puis attend leur signalement, borné à 2 s au total : le
/// `.exit` 130 ne part pas pendant qu'un petit-fils écrit encore si
/// le repli peut l'éviter (ronde 2).
#[cfg(windows)]
fn kill_pinned(pinned: &[PinnedDescendant]) {
    extern "system" {
        fn TerminateProcess(handle: isize, code: u32) -> i32;
        fn WaitForSingleObject(handle: isize, timeout_ms: u32) -> u32;
    }
    for p in pinned.iter().rev() {
        if p.handle != 0 {
            unsafe { TerminateProcess(p.handle, 1) };
        }
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    for p in pinned {
        if p.handle == 0 {
            continue;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        unsafe { WaitForSingleObject(p.handle, remaining.as_millis() as u32) };
    }
}

#[cfg(not(windows))]
fn kill_pinned(_pinned: &[PinnedDescendant]) {}

/// Cibles du repli (ronde 3) : descendants initiaux (épinglés) plus
/// ré-énumération fraîche — descendants actuels de la racine et de
/// chaque descendant initial, ce qui couvre l'enfant/petit-fils né
/// après l'énumération initiale, racine déjà morte comprise. Pur,
/// testé.
fn fallback_descendant_targets(initial: &[u32], pairs: &[(u32, u32)], root: u32) -> Vec<u32> {
    let mut out: Vec<u32> = initial.to_vec();
    let mut add = |pids: Vec<u32>| {
        for pid in pids {
            if pid != root && !out.contains(&pid) {
                out.push(pid);
            }
        }
    };
    add(descendants_from_pairs(pairs, root));
    for &pid in initial {
        add(descendants_from_pairs(pairs, pid));
    }
    out
}

/// `taskkill /PID <pid> /T /F` borné ; vrai si l'arbre est tué.
fn taskkill_tree(pid: u32, timeout: Duration) -> bool {
    let mut cmd = Command::new("taskkill");
    cmd.args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    no_window(&mut cmd);
    match cmd.spawn() {
        Ok(mut taskkill) => {
            let deadline = Instant::now() + timeout;
            loop {
                match taskkill.try_wait() {
                    Ok(Some(status)) => break status.success(),
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    _ => {
                        let _ = taskkill.kill();
                        let _ = taskkill.wait();
                        break false;
                    }
                }
            }
        }
        Err(_) => false,
    }
}

/// Tue l'arbre de processus d'une commande : descendants énumérés
/// et épinglés (handles) d'abord, `taskkill /T /F` borné à 3 s. Si
/// taskkill échoue ou dépasse le délai (rondes 2-3) : repli
/// journalisé — ré-énumération (petit-fils né après l'énumération
/// couvert), épinglage des nouveaux venus puis intersection avec
/// une seconde énumération (un PID frais réutilisé entre-temps
/// n'est plus descendant et est écarté), kill via handles, second
/// taskkill borné (2 s), puis `child.kill()`.
/// Retourne vrai si taskkill a tué l'arbre sans repli.
fn kill_tree(child: &mut Child) -> bool {
    let pid = child.id();
    let descendants = descendants_of(pid);
    let pinned = pin_descendants(&descendants);
    if taskkill_tree(pid, Duration::from_secs(3)) {
        return true;
    }
    eprintln!(
        "Eve Run : taskkill /T pid={pid} en échec, repli descendants ({}) + second taskkill borné",
        descendants.len()
    );
    let targets = fallback_descendant_targets(&descendants, &process_pairs(), pid);
    let fresh: Vec<u32> = targets
        .into_iter()
        .filter(|p| !descendants.contains(p))
        .collect();
    let mut fresh_pinned = pin_descendants(&fresh);
    let confirmed = fallback_descendant_targets(&descendants, &process_pairs(), pid);
    fresh_pinned.retain(|p| confirmed.contains(&p.pid));
    kill_pinned(&fresh_pinned);
    kill_pinned(&pinned);
    if !taskkill_tree(pid, Duration::from_secs(2)) {
        let _ = child.kill();
    }
    false
}

/// Exécute une commande selon le contrat Eve Run : sortie UTF-8 dans
/// `results\<id>.txt`. Le `.exit` n'est pas écrit ici : l'appelant écrit
/// le `.meta` complet puis le `.exit`, dans cet ordre, pour qu'un lecteur
/// voyant le `.exit` trouve toujours le `.meta` (revue ticket 15a0).
/// `tick` est appelé pendant l'attente (heartbeat, contrôles UI) et à
/// chaque ligne de sortie (`Some(ligne)`). `stop` tue l'arbre de
/// processus (code 130).
pub fn run_command(
    base_dir: &Path,
    line: &CommandLine,
    stop: &AtomicBool,
    tick: &mut dyn FnMut(Option<&str>),
) -> RunOutcome {
    run_command_with_timeout(base_dir, line, stop, tick, COMMAND_TIMEOUT)
}

/// Script enfant : exécute la commande utilisateur dans un PowerShell
/// dédié dont stdout/stderr sont des fichiers (jamais un pipe de capture).
/// Un petit-fils qui hérite des handles ne peut donc pas bloquer la
/// complétion, qui devient « processus enfant sorti » (fix 21 Dec 2026).
const CHILD_SCRIPT_TEMPLATE: &str = r#"$ErrorActionPreference='Continue'
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
$OutputEncoding=[Text.UTF8Encoding]::new($false)
try { $host.UI.RawUI.BufferSize=New-Object Management.Automation.Host.Size(1000,300) } catch {}
$cmdText=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('__CMD_B64__'))
$cwdText=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('__CWD_B64__'))
try { if ($cwdText) { Set-Location -LiteralPath $cwdText }; Invoke-Expression $cmdText; $code=$LASTEXITCODE; if ($null -eq $code) { $code=0 } }
catch { Write-Output (($_ | Out-String -Width 1000).TrimEnd([char]13,[char]10)); $code=1 }
exit $code
"#;

/// Script wrapper : lance l'enfant via cmd /c (redirections fichier),
/// draine incrémentalement stdout/stderr vers le `.txt` et vers sa propre
/// sortie (tick live côté Rust), puis sort avec le code exact de l'enfant.
/// Start-Process -PassThru sans -Wait laisse ExitCode à $null sous
/// Windows PowerShell 5.1 (prouvé 21 Dec 2026) : d'où Process .NET + cmd.
const WRAPPER_SCRIPT_TEMPLATE: &str = r#"$ErrorActionPreference='Continue'
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
$childText=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('__CHILD_B64__'))
$outFile=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('__OUT_B64__'))
$utf8=[Text.UTF8Encoding]::new($false)
$utf8Bom=[Text.UTF8Encoding]::new($true)
$leaf=[IO.Path]::GetFileNameWithoutExtension($outFile) -replace '[^A-Za-z0-9._-]','_'
$tmpBase=[IO.Path]::Combine([IO.Path]::GetTempPath(),'eve-run-'+$leaf+'-'+$PID)
$cmdFile=$tmpBase+'.ps1'
$tmpOut=$tmpBase+'.out'
$tmpErr=$tmpBase+'.err'
[IO.File]::WriteAllText($cmdFile,$childText,$utf8Bom)
[IO.File]::WriteAllText($tmpOut,'',$utf8)
[IO.File]::WriteAllText($tmpErr,'',$utf8)
$offOut=0L
$offErr=0L
$pendOut=[Collections.Generic.List[byte]]::new()
$pendErr=[Collections.Generic.List[byte]]::new()
function Drain-Stream([string]$path,[ref]$off,[ref]$pend,[bool]$flush) {
  try {
    $fs=[IO.FileStream]::new($path,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::ReadWrite)
    try {
      if ($fs.Length -gt $off.Value) {
        [void]$fs.Seek($off.Value,[IO.SeekOrigin]::Begin)
        $buf=New-Object byte[] 65536
        while (($n=$fs.Read($buf,0,$buf.Length)) -gt 0) {
          if ($n -eq $buf.Length) { $pend.Value.AddRange($buf) } else { $pend.Value.AddRange([byte[]]$buf[0..($n-1)]) }
          $off.Value += $n
        }
      }
    } finally { $fs.Dispose() }
  } catch { return }
  if ($pend.Value.Count -eq 0) { return }
  $take=$pend.Value.Count
  if (-not $flush) {
    $lastLf=$pend.Value.LastIndexOf([byte]10)
    if ($lastLf -lt 0) { return }
    $take=$lastLf+1
  }
  $bytes=$pend.Value.GetRange(0,$take).ToArray()
  $pend.Value.RemoveRange(0,$take)
  $text=[Text.Encoding]::UTF8.GetString($bytes)
  $lines=$text -split "`n"
  $count=$lines.Count
  if ($text.EndsWith("`n")) { $count-- }
  for ($i=0; $i -lt $count; $i++) {
    $line=$lines[$i].TrimEnd([char]13)
    [IO.File]::AppendAllText($outFile,$line+[Environment]::NewLine,$utf8)
    Write-Output $line
  }
}
try {
  $argLine='/c powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "'+$cmdFile+'" > "'+$tmpOut+'" 2> "'+$tmpErr+'"'
  $psi=[Diagnostics.ProcessStartInfo]::new('cmd.exe',$argLine)
  $psi.UseShellExecute=$false
  $psi.CreateNoWindow=$true
  $p=[Diagnostics.Process]::Start($psi)
} catch {
  $s=($_ | Out-String -Width 1000).TrimEnd([char]13,[char]10)
  [IO.File]::AppendAllText($outFile,$s+[Environment]::NewLine,$utf8)
  Write-Output $s
  exit 1
}
while (-not $p.HasExited) {
  Drain-Stream $tmpOut ([ref]$offOut) ([ref]$pendOut) $false
  Drain-Stream $tmpErr ([ref]$offErr) ([ref]$pendErr) $false
  Start-Sleep -Milliseconds 50
}
$p.WaitForExit()
Drain-Stream $tmpOut ([ref]$offOut) ([ref]$pendOut) $true
Drain-Stream $tmpErr ([ref]$offErr) ([ref]$pendErr) $true
$code=$p.ExitCode
Remove-Item $cmdFile,$tmpOut,$tmpErr -ErrorAction SilentlyContinue
exit $code
"#;

fn run_command_with_timeout(
    base_dir: &Path,
    line: &CommandLine,
    stop: &AtomicBool,
    tick: &mut dyn FnMut(Option<&str>),
    timeout: Duration,
) -> RunOutcome {
    let results_dir = base_dir.join("results");
    let _ = std::fs::create_dir_all(&results_dir);
    if !claim_command(&results_dir, &line.id) {
        return RunOutcome::Skipped;
    }
    let txt_path = results_dir.join(format!("{}.txt", line.id));
    let _ = std::fs::write(&txt_path, "");

    let cmd_b64 = base64_encode(line.cmd.as_bytes());
    let cwd_b64 = base64_encode(line.cwd.clone().unwrap_or_default().as_bytes());
    let child_script = CHILD_SCRIPT_TEMPLATE
        .replace("__CMD_B64__", &cmd_b64)
        .replace("__CWD_B64__", &cwd_b64);
    let child_b64 = base64_encode(child_script.as_bytes());
    let out_b64 = base64_encode(txt_path.to_string_lossy().as_bytes());
    let script = WRAPPER_SCRIPT_TEMPLATE
        .replace("__CHILD_B64__", &child_b64)
        .replace("__OUT_B64__", &out_b64);

    let (mut child, wrapper_path) = match spawn_powershell(&script) {
        Ok(pair) => pair,
        Err(e) => {
            let _ = std::fs::write(&txt_path, format!("powershell introuvable : {e}"));
            return RunOutcome::Completed(1);
        }
    };

    let wrapper_pid = child.id();
    let (line_tx, line_rx) = std::sync::mpsc::channel::<String>();
    if let Some(stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for l in reader.lines() {
                match l {
                    Ok(text) => {
                        if line_tx.send(text).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
    }
    if let Some(stderr) = child.stderr.take() {
        std::thread::spawn(move || {
            let reader = BufReader::new(stderr);
            for _ in reader.lines() {}
        });
    }

    let started = Instant::now();
    let mut stopped = false;
    let mut timed_out = false;
    let mut kill_at: Option<Instant> = None;
    let mut kill_fallback = false;
    let code = loop {
        while let Ok(text) = line_rx.try_recv() {
            tick(Some(&text));
        }
        tick(None);
        if stop.load(Ordering::SeqCst) && !stopped {
            stopped = true;
            kill_fallback = !kill_tree(&mut child);
            kill_at = Some(Instant::now());
        }
        if !stopped && !timed_out && started.elapsed() >= timeout {
            timed_out = true;
            kill_fallback = !kill_tree(&mut child);
            kill_at = Some(Instant::now());
        }
        // Enfant qui ne sort pas après le kill d'arbre : dernier repli
        // borné, le code d'arrêt est rendu sans hang infini.
        if let Some(at) = kill_at {
            if at.elapsed() >= Duration::from_secs(5) {
                let _ = child.kill();
                break if stopped { 130 } else { 124 };
            }
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                while let Ok(text) = line_rx.try_recv() {
                    tick(Some(&text));
                }
                break if stopped {
                    130
                } else if timed_out {
                    124
                } else {
                    status.code().unwrap_or(1)
                };
            }
            Ok(None) => std::thread::sleep(WAIT_TICK),
            Err(_) => {
                break if stopped {
                    130
                } else if timed_out {
                    124
                } else {
                    1
                }
            }
        }
    };
    let _ = std::fs::remove_file(&wrapper_path);
    // Fichiers temporaires du wrapper (base déterministe id + pid wrapper) :
    // supprimés ici aussi pour les chemins stop/timeout où le wrapper est
    // tué avant son propre nettoyage. Échec silencieux si un petit-fils
    // tient encore les handles.
    let leaf: String = line
        .id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    for ext in ["ps1", "out", "err"] {
        let _ = std::fs::remove_file(
            std::env::temp_dir().join(format!("eve-run-{leaf}-{wrapper_pid}.{ext}")),
        );
    }
    if kill_fallback {
        // Repli journalisé dans le résultat : taskkill a échoué, les
        // descendants énumérés ont été tués individuellement (ronde 2).
        let note =
            "[Eve Run] kill_tree : taskkill en échec, repli descendants tués individuellement";
        if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(&txt_path) {
            let _ = writeln!(f, "{note}");
        }
        tick(Some(note));
    }
    if timed_out {
        let note = format!(
            "[Eve Run] timeout {} s atteint : commande tuée (code 124)",
            timeout.as_secs()
        );
        if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(&txt_path) {
            let _ = writeln!(f, "{note}");
        }
        tick(Some(&note));
    }
    RunOutcome::Completed(code)
}

/// Le fichier est-il périmé (mtime plus vieux que `max_age` avant `now`) ?
pub fn lock_is_stale(lock_path: &Path, now: SystemTime, max_age: Duration) -> bool {
    match std::fs::metadata(lock_path).and_then(|m| m.modified()) {
        Ok(modified) => now
            .duration_since(modified)
            .map(|age| age > max_age)
            .unwrap_or(false),
        Err(_) => true,
    }
}

pub struct ExecLock {
    path: PathBuf,
    pid: u32,
}

fn write_lock(path: &Path, create_new: bool, pid: u32) -> bool {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true);
    if create_new {
        opts.create_new(true);
    } else {
        opts.create(true).truncate(true);
    }
    match opts.open(path) {
        Ok(mut f) => write!(f, "{pid}").is_ok(),
        Err(_) => false,
    }
}

/// Acquiert le verrou d'exécution. Reprise d'un verrou périmé atomique :
/// seul le gagnant du rename peut ensuite créer le nouveau verrou.
pub fn acquire_lock_at(base_dir: &Path, now: SystemTime, max_age: Duration) -> Option<ExecLock> {
    let path = base_dir.join("executor.lock");
    let pid = std::process::id();
    if write_lock(&path, true, pid) {
        return Some(ExecLock { path, pid });
    }
    if lock_is_stale(&path, now, max_age) {
        let trash = base_dir.join(format!("executor.lock.stale.{pid}"));
        if std::fs::rename(&path, &trash).is_ok() {
            let _ = std::fs::remove_file(&trash);
            if write_lock(&path, true, pid) {
                return Some(ExecLock { path, pid });
            }
        }
    }
    None
}

impl ExecLock {
    /// Faux si le battement échoue (verrou perdu : disque, suppression…).
    pub fn heartbeat(&self) -> bool {
        write_lock(&self.path, false, self.pid)
    }
}

impl Drop for ExecLock {
    fn drop(&mut self) {
        // Ne supprimer que son propre verrou (pas celui d'un repreneur).
        let mine = std::fs::read_to_string(&self.path)
            .map(|s| s.trim() == self.pid.to_string())
            .unwrap_or(false);
        if mine {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Détecte eve-run.ps1 dans une liste de processus `pid|ligne de commande`
/// (une par ligne). Le processus de détection lui-même (Get-CimInstance)
/// est exclu.
pub fn eve_run_detected_in(process_lines: &str) -> bool {
    process_lines.lines().any(|line| {
        let lower = line.to_lowercase();
        lower.contains("eve-run.ps1") && !lower.contains("get-ciminstance")
    })
}

/// Le battement de cœur du terminal eve-run est-il frais ? (seam testé)
pub fn eve_run_heartbeat_fresh(base_dir: &Path, now: SystemTime) -> bool {
    !lock_is_stale(
        &base_dir.join("eve-run.alive"),
        now,
        EVE_RUN_HEARTBEAT_MAX_AGE,
    )
}

fn detect_eve_run_cim() -> Option<bool> {
    // Le motif est construit dynamiquement pour que la ligne de commande
    // de ce processus de détection ne contienne pas la chaîne cherchée.
    let script = "$p='eve-run'+'.ps1'; Get-CimInstance Win32_Process -Filter \"Name='powershell.exe'\" | ForEach-Object { \"$($_.ProcessId)|$($_.CommandLine)\" } | Where-Object { $_ -like \"*$p*\" }";
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    no_window(&mut cmd);
    let mut child = cmd.spawn().ok()?;
    let deadline = Instant::now() + DETECT_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                let out = child.wait_with_output().ok()?;
                return Some(eve_run_detected_in(&String::from_utf8_lossy(&out.stdout)));
            }
            Ok(None) => {
                if Instant::now() > deadline {
                    let _ = child.kill();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return None,
        }
    }
}

/// eve-run est-il présent ? Battement de cœur frais, sinon détection CIM.
/// Échec de détection => présent (fail-closed : mieux vaut pauser que doubler).
pub fn detect_eve_run(base_dir: &Path) -> bool {
    if eve_run_heartbeat_fresh(base_dir, SystemTime::now()) {
        return true;
    }
    detect_eve_run_cim().unwrap_or(true)
}

// ---------------------------------------------------------------------------
// Thread exécuteur
// ---------------------------------------------------------------------------

/// Lance le thread exécuteur. Retourne (événements, contrôle,
/// poignée) : la poignée permet le join borné à la fermeture de
/// l'app après `Shutdown` (`.exit` 130 écrits avant la sortie).
pub fn spawn_executor(
    base_dir: PathBuf,
    ctx: eframe::egui::Context,
) -> (
    Receiver<ExecEvent>,
    Sender<ExecControl>,
    std::thread::JoinHandle<()>,
) {
    spawn_executor_with(
        base_dir,
        ctx,
        detect_eve_run,
        WatcherSetup::Real,
        cpu_total_pct,
    )
}

/// Variante testable : détection eve-run et watcher injectables.
/// Retourne (événements, contrôle, poignée du thread).
fn spawn_executor_with(
    base_dir: PathBuf,
    ctx: eframe::egui::Context,
    detect: fn(&Path) -> bool,
    watcher: WatcherSetup,
    cpu: fn() -> Option<f32>,
) -> (
    Receiver<ExecEvent>,
    Sender<ExecControl>,
    std::thread::JoinHandle<()>,
) {
    let (event_tx, event_rx) = std::sync::mpsc::channel::<ExecEvent>();
    let (control_tx, control_rx) = std::sync::mpsc::channel::<ExecControl>();
    let handle = std::thread::spawn(move || {
        executor_loop(base_dir, event_tx, control_rx, ctx, detect, watcher, cpu);
    });
    (event_rx, control_tx, handle)
}

/// Message interne de la boucle : contrôle UI, écriture sur
/// `commands.jsonl` signalée par le watcher, ou erreur runtime du watcher.
enum LoopMsg {
    Control(ExecControl),
    Fs,
    WatcherError(String),
    LaneDone(LaneDone),
}

/// Crée le watcher `notify` sur le dossier de base. Seules les écritures
/// sur `commands.jsonl` réveillent la boucle. Erreur de création => repli
/// documenté par l'appelant ; erreur runtime => `LoopMsg::WatcherError`
/// (jamais avalée : la boucle bascule alors en repli documenté).
/// Les événements Fs sont coalescés (`try_send` sur canal borné : un
/// réveil déjà en attente suffit), les erreurs passent en envoi bloquant.
fn setup_watcher(
    base_dir: &Path,
    msg_tx: SyncSender<LoopMsg>,
    mode: WatcherSetup,
) -> Result<notify::RecommendedWatcher, String> {
    #[cfg(test)]
    if mode == WatcherSetup::Failing {
        return Err("watcher simulé indisponible".to_string());
    }
    let silent = match mode {
        WatcherSetup::Real => false,
        #[cfg(test)]
        WatcherSetup::Silent => true,
        #[cfg(test)]
        WatcherSetup::Failing => false, // retour anticipé ci-dessus
        #[cfg(test)]
        WatcherSetup::ErroringRuntime => false,
    };
    let fs_tx = msg_tx.clone();
    let err_tx = msg_tx.clone();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if silent {
            return; // événement manqué simulé : le rattrapage doit suffire
        }
        match res {
            Ok(event) => {
                let concerned = event.paths.is_empty()
                    || event.paths.iter().any(|p| {
                        p.file_name()
                            .is_some_and(|n| n == "commands.jsonl" || n == "eve-run-lanes.txt")
                    });
                if concerned {
                    let _ = fs_tx.try_send(LoopMsg::Fs);
                }
            }
            Err(e) => {
                let _ = err_tx.send(LoopMsg::WatcherError(e.to_string()));
            }
        }
    })
    .map_err(|e| e.to_string())?;
    watcher
        .watch(base_dir, RecursiveMode::NonRecursive)
        .map_err(|e| e.to_string())?;
    #[cfg(test)]
    if mode == WatcherSetup::ErroringRuntime {
        let _ = msg_tx.send(LoopMsg::WatcherError(
            "erreur watcher simulée (test)".to_string(),
        ));
    }
    Ok(watcher)
}

/// Résultat de lecture de `commands.jsonl` (ronde 3) : lignes
/// complètes, échec transitoire (absent/verrouillé : réessai), ou
/// UTF-8 invalide avant le dernier `\n` — corruption permanente,
/// le `\n` déjà écrit prouve que ce n'est pas un append en cours :
/// file gelée et diagnostic une fois, jamais de retry silencieux.
#[derive(Debug, PartialEq)]
enum ReadLines {
    Lines(Vec<String>),
    Transient,
    InvalidUtf8 { offset: usize, complete_len: usize },
}

/// Diagnostic UTF-8 invalide signalé une fois par corruption
/// (empreinte offset+taille) ; une autre corruption, ou le retour
/// de la même après résolution, est re-signalé (ronde 3).
#[derive(Default)]
struct InvalidUtf8Alerter {
    noted: Option<(usize, usize)>,
}

impl InvalidUtf8Alerter {
    fn note(&mut self, offset: usize, complete_len: usize) -> bool {
        if self.noted == Some((offset, complete_len)) {
            false
        } else {
            self.noted = Some((offset, complete_len));
            true
        }
    }

    fn resolved(&mut self) -> bool {
        self.noted.take().is_some()
    }
}

/// Lignes complètes (terminées par `\n`) de `commands.jsonl`.
/// Une queue coupée en plein caractère UTF-8 après le dernier `\n`
/// (append en cours) n'invalide pas les lignes complètes qui la
/// précèdent ; l'appelant conserve le dernier état connu sur
/// `Transient`/`InvalidUtf8` (aucune purge sur lecture refusée).
fn read_complete_lines(path: &Path) -> ReadLines {
    let Ok(bytes) = std::fs::read(path) else {
        return ReadLines::Transient;
    };
    let complete = match bytes.iter().rposition(|b| *b == b'\n') {
        Some(idx) => &bytes[..=idx],
        None => &[][..],
    };
    match std::str::from_utf8(complete) {
        Ok(text) => ReadLines::Lines(text.lines().map(|l| l.to_string()).collect()),
        Err(e) => ReadLines::InvalidUtf8 {
            offset: e.valid_up_to(),
            complete_len: complete.len(),
        },
    }
}

/// Signale un gel UTF-8 (lanes.log + note UI) si c'est une nouvelle
/// corruption ; retourne vrai si signalé (ronde 3).
fn note_invalid_utf8(
    alerter: &mut InvalidUtf8Alerter,
    results_dir: &Path,
    event_tx: &Sender<ExecEvent>,
    offset: usize,
    complete_len: usize,
) -> bool {
    if !alerter.note(offset, complete_len) {
        return false;
    }
    append_lanes_log(
        results_dir,
        &format!("commands-utf8-invalide offset={offset} octets_complets={complete_len} gel-file"),
    );
    let _ = event_tx.send(ExecEvent::Note(format!(
        "Eve Run : commands.jsonl contient de l'UTF-8 invalide (octet {offset}) avant un retour ligne : nouvelles commandes gelées jusqu'à correction du fichier"
    )));
    true
}

/// Purge les attentes journalisées des ids qui ne sont plus ni en
/// attente ni en cours (expirés/disparus, ronde 2).
fn retain_logged_waits(logged: &mut HashSet<(String, String)>, alive: &HashSet<String>) {
    logged.retain(|(id, _)| alive.contains(id));
}

fn file_stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Une voie d'exécution : état planificateur + thread + arrêt propre.
struct LaneSlot {
    state: LaneState,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
    meta: Option<CommandMeta>,
    started: Option<Instant>,
    started_ts: Option<String>,
}

impl LaneSlot {
    fn new(index: usize) -> Self {
        LaneSlot {
            state: LaneState::free(index),
            stop: Arc::new(AtomicBool::new(false)),
            handle: None,
            meta: None,
            started: None,
            started_ts: None,
        }
    }
}

enum LaneOutcome {
    Completed(i32),
    Skipped,
}

/// Fin d'une commande de voie, remontée au planificateur.
struct LaneDone {
    lane: usize,
    id: String,
    outcome: LaneOutcome,
}

/// Rotation `lanes.log` -> `lanes.log.1` : l'ancien `.1` est retiré
/// (absence tolérée), puis renommage. Toute autre erreur remonte à
/// l'appelant (signalée une fois, source intacte).
fn rotate_lanes_log(path: &Path, rotated: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(rotated) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    std::fs::rename(path, rotated)
}

/// Journal des décisions du planificateur : `results\\lanes.log`
/// (append, horodaté) — assignations, attentes mutex/CPU, fins,
/// bascules de configuration/rollback, voies mortes, arrêts.
/// Rotation bornée : à 1 Mio, `lanes.log` devient `lanes.log.1`
/// (l'ancien `.1` est remplacé). Retourne faux si l'écriture échoue ;
/// l'erreur IO est signalée une fois par processus (stderr), jamais
/// avalée en boucle.
fn append_lanes_log(results_dir: &Path, msg: &str) -> bool {
    const MAX_LOG_BYTES: u64 = 1_048_576;
    static LOG_ERROR_NOTED: AtomicBool = AtomicBool::new(false);
    let path = results_dir.join("lanes.log");
    if std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) >= MAX_LOG_BYTES {
        let rotated = results_dir.join("lanes.log.1");
        if let Err(e) = rotate_lanes_log(&path, &rotated) {
            // Échec remove/rename signalé une fois par processus
            // (ronde 2), jamais avalé en boucle ; l'append continue
            // sur le fichier non roté, aucune ligne perdue.
            static ROTATION_ERROR_NOTED: AtomicBool = AtomicBool::new(false);
            if !ROTATION_ERROR_NOTED.swap(true, Ordering::SeqCst) {
                eprintln!("Eve Run : rotation lanes.log impossible : {e}");
            }
        }
    }
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut f| writeln!(f, "{} {msg}", now_rfc3339()));
    match written {
        Ok(()) => true,
        Err(e) => {
            if !LOG_ERROR_NOTED.swap(true, Ordering::SeqCst) {
                eprintln!("Eve Run : écriture lanes.log impossible : {e}");
            }
            false
        }
    }
}

/// Cache de la config rollback `eve-run-lanes.txt` (revue 15a) :
/// relecture seulement si le stamp (mtime, taille) change ; absent =
/// défaut sans erreur ; illisible/trop gros (> 64 Kio)/UTF-8 invalide =
/// erreur distinguée et dernière config conservée — un rollback posé
/// ne devient jamais silencieusement inactif.
#[derive(Default)]
struct LaneConfigCache {
    stamp: Option<Option<(SystemTime, u64)>>,
    config: LaneConfig,
    error: Option<String>,
}

impl LaneConfigCache {
    fn refresh(&mut self, base_dir: &Path) -> (LaneConfig, Option<String>) {
        const MAX_CONFIG_BYTES: u64 = 65_536;
        let path = base_dir.join("eve-run-lanes.txt");
        let stamp = file_stamp(&path);
        if self.stamp == Some(stamp) {
            return (self.config, self.error.clone());
        }
        self.stamp = Some(stamp);
        match std::fs::metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.config = LaneConfig::default();
                self.error = None;
            }
            Err(e) => {
                self.error = Some(format!("eve-run-lanes.txt illisible : {e}"));
            }
            Ok(meta) if meta.len() > MAX_CONFIG_BYTES => {
                self.error = Some(format!(
                    "eve-run-lanes.txt trop gros ({} octets > {MAX_CONFIG_BYTES})",
                    meta.len()
                ));
            }
            Ok(_) => match std::fs::read(&path) {
                Ok(bytes) => match String::from_utf8(bytes) {
                    Ok(text) => {
                        self.config = parse_lane_config(&text);
                        self.error = None;
                    }
                    Err(_) => {
                        self.error = Some("eve-run-lanes.txt non UTF-8".to_string());
                    }
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    self.config = LaneConfig::default();
                    self.error = None;
                }
                Err(e) => {
                    self.error = Some(format!("eve-run-lanes.txt illisible : {e}"));
                }
            },
        }
        (self.config, self.error.clone())
    }
}

/// File reconstruite depuis `commands.jsonl` (ticket 15a) : valides
/// sans `.exit`, non expirées, non claimées, ordre d'arrivée, ids
/// dédupliqués. `invalid`/`expired`/`claimed` sont des deltas depuis le
/// rebuild précédent (signalés une fois, sans sets de notes croissants).
pub struct RebuiltQueue {
    pub pending: Vec<CommandLine>,
    pub invalid: Vec<(usize, String)>,
    pub expired: Vec<String>,
    pub claimed: Vec<String>,
}

/// Rebuild incrémental (revue 15a échelle : `commands.jsonl` réel
/// 1266 lignes / 955 Kio en croissance) : lignes parsées en cache
/// (append = seules les nouvelles lignes parsées), ids terminaux et
/// expirés en cache (aucun accès disque ni re-note pour l'historique),
/// accès `.exit`/`.claim` seulement pour les candidates récentes.
/// La boucle ne rebuild que sur stamp, fin de voie ou garde-fou 5 s.
#[derive(Default)]
struct QueueRebuilder {
    parsed: Vec<Option<Result<CommandLine, String>>>,
    terminal: HashSet<String>,
    expired_ids: HashSet<String>,
    claimed_prev: HashSet<String>,
    invalid_reported: HashSet<usize>,
}

impl QueueRebuilder {
    /// Met à jour les lignes ; `append_from = Some(n)` si les `n`
    /// premières lignes sont inchangées (append pur), sinon reparse
    /// complet (troncature/rotation) avec purge des caches aux ids
    /// encore présents.
    fn set_lines(&mut self, lines: &[String], append_from: Option<usize>) {
        let parse = |raw: &String| {
            if raw.trim().is_empty() {
                None
            } else {
                Some(parse_command_line(raw))
            }
        };
        match append_from {
            Some(n) if n <= self.parsed.len() && n <= lines.len() => {
                self.parsed.truncate(n);
                self.invalid_reported.retain(|i| *i < n);
                self.parsed.extend(lines[n..].iter().map(parse));
            }
            _ => {
                self.parsed = lines.iter().map(parse).collect();
                self.invalid_reported.clear();
                self.claimed_prev.clear();
            }
        }
        // Ids terminaux/expirés purgés dès qu'ils quittent le fichier
        // (reparse complet, rotation, troncature — ronde 2) : un id
        // réutilisé ensuite n'est pas filtré par l'ancien cache.
        let present: HashSet<&str> = self
            .parsed
            .iter()
            .filter_map(|p| p.as_ref().and_then(|r| r.as_ref().ok()))
            .map(|c| c.id.as_str())
            .collect();
        self.terminal.retain(|id| present.contains(id.as_str()));
        self.expired_ids.retain(|id| present.contains(id.as_str()));
    }

    fn rebuild(
        &mut self,
        results_dir: &Path,
        now: chrono::DateTime<chrono::Utc>,
        startup: bool,
    ) -> RebuiltQueue {
        let mut out = RebuiltQueue {
            pending: Vec::new(),
            invalid: Vec::new(),
            expired: Vec::new(),
            claimed: Vec::new(),
        };
        let mut seen: HashSet<String> = HashSet::new();
        let mut claimed_now: HashSet<String> = HashSet::new();
        for (i, entry) in self.parsed.iter().enumerate() {
            let parsed = match entry {
                None => continue,
                Some(Err(e)) => {
                    if self.invalid_reported.insert(i) {
                        out.invalid.push((i, e.clone()));
                    }
                    continue;
                }
                Some(Ok(c)) => c,
            };
            if !seen.insert(parsed.id.clone()) {
                continue;
            }
            if self.terminal.contains(&parsed.id) || self.expired_ids.contains(&parsed.id) {
                continue;
            }
            if results_dir.join(format!("{}.exit", parsed.id)).exists() {
                self.terminal.insert(parsed.id.clone());
                continue;
            }
            let expired = parsed
                .ts
                .map(|ts| {
                    now.signed_duration_since(ts.with_timezone(&chrono::Utc))
                        .num_seconds()
                        > COMMAND_EXPIRY.as_secs() as i64
                })
                .unwrap_or(false);
            if expired {
                self.expired_ids.insert(parsed.id.clone());
                out.expired.push(parsed.id.clone());
                continue;
            }
            if results_dir.join(format!("{}.claim", parsed.id)).exists() {
                // Au démarrage seulement : claim orphelin (propriétaire
                // mort ou pid de cette incarnation) libéré ; claim d'un
                // pid vivant = une autre instance s'en occupe.
                let orphan = startup
                    && match claim_pid(results_dir, &parsed.id) {
                        Some(pid) => pid == std::process::id() || !pid_alive(pid),
                        None => false,
                    };
                if orphan {
                    let _ = std::fs::remove_file(results_dir.join(format!("{}.claim", parsed.id)));
                } else {
                    claimed_now.insert(parsed.id.clone());
                    if !self.claimed_prev.contains(&parsed.id) {
                        out.claimed.push(parsed.id.clone());
                    }
                    continue;
                }
            }
            out.pending.push(parsed.clone());
        }
        self.claimed_prev = claimed_now;
        out
    }
}

#[cfg(test)]
fn rebuild_queue(
    lines: &[String],
    results_dir: &Path,
    now: chrono::DateTime<chrono::Utc>,
    startup: bool,
) -> RebuiltQueue {
    let mut rebuilder = QueueRebuilder::default();
    rebuilder.set_lines(lines, None);
    rebuilder.rebuild(results_dir, now, startup)
}

/// Voie morte : thread terminé sans `.exit` (panique, PowerShell mort).
/// Écrit `.meta` + `.exit` 1 avec note, journalise, libère la voie et
/// ses mutex. Retourne la note à afficher, si la voie était occupée.
fn reap_dead_lane(results_dir: &Path, slot: &mut LaneSlot) -> Option<String> {
    let running = slot.state.running.take()?;
    if let Some(handle) = slot.handle.take() {
        let _ = handle.join();
    }
    // Course reap/done : `.exit` déjà écrit = fin normale dont le
    // LaneDone est encore en vol — libérer sans note parasite ni
    // écrasement du code (le done tardif sera ignoré, id différent).
    if results_dir.join(format!("{}.exit", running.id)).exists() {
        let _ = std::fs::remove_file(results_dir.join(format!("{}.claim", running.id)));
        slot.meta = None;
        slot.started = None;
        slot.started_ts = None;
        return None;
    }
    let note = format!(
        "Commande {} interrompue : voie {} morte sans résultat (code 1)",
        running.id, slot.state.index
    );
    let txt_path = results_dir.join(format!("{}.txt", running.id));
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&txt_path)
    {
        let _ = writeln!(
            f,
            "[Eve Run] voie interrompue : thread de voie terminé sans résultat (code 1)"
        );
    }
    if let Some(mut meta) = slot.meta.take() {
        meta.end_ts = now_rfc3339();
        if meta.start_ts.is_empty() {
            meta.start_ts = meta.end_ts.clone();
        }
        let _ = write_meta(results_dir, &running.id, &meta);
    }
    if write_exit(results_dir, &running.id, 1) {
        // Critère 4 : claim retiré après .meta + .exit écrits.
        let _ = std::fs::remove_file(results_dir.join(format!("{}.claim", running.id)));
    }
    append_lanes_log(
        results_dir,
        &format!("dead-lane {} lane={} code=1", running.id, slot.state.index),
    );
    slot.started = None;
    slot.started_ts = None;
    Some(note)
}

/// Repo à inscrire au `.meta` : tag `git:<repo>` ou repo déduit du cwd
/// pour une commande git non taguée.
fn meta_repo(cmd: &CommandLine) -> Option<String> {
    if let Some(repo) = crate::data::git_repo_tag(cmd) {
        return Some(repo.to_string());
    }
    if crate::data::is_git(cmd) {
        return crate::data::repo_key_from_cwd(cmd.cwd.as_deref())
            .map(|root| root.rsplit('\\').next().unwrap_or(&root).to_string());
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn executor_loop(
    base_dir: PathBuf,
    event_tx: Sender<ExecEvent>,
    control_rx: Receiver<ExecControl>,
    ctx: eframe::egui::Context,
    detect: fn(&Path) -> bool,
    watcher: WatcherSetup,
    cpu: fn() -> Option<f32>,
) {
    let results_dir = base_dir.join("results");
    let _ = std::fs::create_dir_all(&results_dir);
    let cmd_file = base_dir.join("commands.jsonl");

    // Canal fusionné borné : contrôles UI, événements watcher et fins de
    // voies réveillent la même attente (prise en charge événementielle
    // 15a0 conservée). Fs coalescés par try_send ; le reste en envoi
    // bloquant (jamais perdu).
    let (msg_tx, msg_rx) = std::sync::mpsc::sync_channel::<LoopMsg>(64);
    {
        let fwd_tx = msg_tx.clone();
        std::thread::spawn(move || {
            while let Ok(control) = control_rx.recv() {
                if fwd_tx.send(LoopMsg::Control(control)).is_err() {
                    break;
                }
            }
        });
    }
    let (watcher_guard, mut fallback) = match setup_watcher(&base_dir, msg_tx.clone(), watcher) {
        Ok(guard) => (Some(guard), false),
        Err(e) => {
            let _ = event_tx.send(ExecEvent::Note(format!(
                "Watcher commands.jsonl indisponible ({e}) : repli polling lent ({} s) actif",
                FALLBACK_POLL_INTERVAL.as_secs()
            )));
            ctx.request_repaint();
            (None, true)
        }
    };
    let _watcher_guard = watcher_guard;

    let (swept, sweep_failed) = sweep_temp_dir(&std::env::temp_dir(), &pid_alive_strict);
    if swept > 0 || !sweep_failed.is_empty() {
        let _ = event_tx.send(ExecEvent::Note(format!(
            "Balayage temporaires Eve Run : {swept} supprimé(s), {} échec(s)",
            sweep_failed.len()
        )));
        ctx.request_repaint();
    }

    // Amorçage CPU : premier échantillon, puis mesure réelle au 1er plan.
    let _ = cpu();
    std::thread::sleep(Duration::from_millis(260));

    let mut enabled = true;
    let mut lock: Option<ExecLock> = None;
    let mut last_status_sent: Option<ExecStatus> = None;
    let mut last_snapshot_sent: Option<LanesSnapshot> = None;
    let mut last_heartbeat = Instant::now() - Duration::from_secs(60);
    let mut last_detect = Instant::now() - Duration::from_secs(60);
    let mut eve_run_present = false;
    let mut shutdown = false;
    let mut slots: Vec<LaneSlot> = (0..MAX_LANES).map(LaneSlot::new).collect();
    let mut config_cache = LaneConfigCache::default();
    let (mut config, mut config_error) = config_cache.refresh(&base_dir);
    append_lanes_log(
        &results_dir,
        &format!(
            "config lanes={} single_queue={} effective={}",
            config.lanes,
            config.single_queue,
            config.effective_lanes()
        ),
    );
    if let Some(error) = &config_error {
        append_lanes_log(&results_dir, &format!("config-error {error}"));
        let _ = event_tx.send(ExecEvent::Note(format!(
            "Eve Run : {error} ; config par défaut appliquée"
        )));
        ctx.request_repaint();
    }

    // Reprise au démarrage : reconstruction incrémentale de la file,
    // claims orphelins libérés, aucun rejeu (ticket 15a). Ensuite le
    // rebuild ne tourne que sur stamp, fin de voie ou garde-fou 5 s
    // (expiration/claim externe) — jamais à chaque tour.
    let mut utf8_alerter = InvalidUtf8Alerter::default();
    let (mut lines_cache, mut read_retry) = match read_complete_lines(&cmd_file) {
        ReadLines::Lines(lines) => (lines, false),
        ReadLines::Transient => (Vec::new(), true),
        ReadLines::InvalidUtf8 {
            offset,
            complete_len,
        } => {
            note_invalid_utf8(
                &mut utf8_alerter,
                &results_dir,
                &event_tx,
                offset,
                complete_len,
            );
            ctx.request_repaint();
            (Vec::new(), true)
        }
    };
    let mut last_stamp = file_stamp(&cmd_file);
    let mut rebuilder = QueueRebuilder::default();
    rebuilder.set_lines(&lines_cache, None);
    let mut rebuilt = rebuilder.rebuild(&results_dir, chrono::Utc::now(), true);
    let mut notes_fresh = true;
    let mut rebuild_needed = false;
    let mut last_rebuild = Instant::now();
    let mut metas: HashMap<String, CommandMeta> = HashMap::new();
    let mut logged_waits: HashSet<(String, String)> = HashSet::new();
    let mut facts_cache: HashMap<String, CmdFacts> = HashMap::new();

    loop {
        // Messages : contrôles, fins de voies, watcher.
        let mut dones: Vec<LaneDone> = Vec::new();
        while let Ok(msg) = msg_rx.try_recv() {
            handle_msg(
                msg,
                &mut enabled,
                &mut slots,
                &mut shutdown,
                &mut fallback,
                &results_dir,
                &event_tx,
                &ctx,
                &mut dones,
            );
        }
        let mut progressed = !dones.is_empty();
        if progressed {
            rebuild_needed = true;
        }
        process_dones(
            dones,
            &results_dir,
            &mut slots,
            &mut metas,
            &mut logged_waits,
            &mut rebuilder,
            &event_tx,
            &ctx,
        );
        // Re-drain avant reap : un LaneDone arrivé pendant le
        // traitement ne doit pas être confondu avec une voie morte.
        let mut late_dones: Vec<LaneDone> = Vec::new();
        while let Ok(msg) = msg_rx.try_recv() {
            handle_msg(
                msg,
                &mut enabled,
                &mut slots,
                &mut shutdown,
                &mut fallback,
                &results_dir,
                &event_tx,
                &ctx,
                &mut late_dones,
            );
        }
        if !late_dones.is_empty() {
            progressed = true;
            rebuild_needed = true;
            process_dones(
                late_dones,
                &results_dir,
                &mut slots,
                &mut metas,
                &mut logged_waits,
                &mut rebuilder,
                &event_tx,
                &ctx,
            );
        }
        // Voies mortes sans .exit + jointure des threads terminés.
        for slot in slots.iter_mut() {
            let finished = slot
                .handle
                .as_ref()
                .map(|h| h.is_finished())
                .unwrap_or(false);
            if finished && slot.state.running.is_some() {
                if let Some(note) = reap_dead_lane(&results_dir, slot) {
                    let _ = event_tx.send(ExecEvent::Note(note));
                    ctx.request_repaint();
                    progressed = true;
                    rebuild_needed = true;
                }
            } else if finished {
                if let Some(handle) = slot.handle.take() {
                    let _ = handle.join();
                }
            }
        }
        let any_running = slots.iter().any(|s| s.state.running.is_some());
        if shutdown && !any_running {
            break;
        }

        if !enabled && lock.is_some() {
            lock = None;
        }
        if enabled {
            if lock.is_none() {
                lock = acquire_lock_at(&base_dir, SystemTime::now(), LOCK_MAX_AGE);
            } else if last_heartbeat.elapsed() >= HEARTBEAT_INTERVAL {
                let ok = lock.as_ref().map(|l| l.heartbeat()).unwrap_or(false);
                if !ok {
                    lock = None;
                    let _ = event_tx.send(ExecEvent::Note(
                        "Verrou d'exécution perdu (écriture impossible)".to_string(),
                    ));
                }
                last_heartbeat = Instant::now();
            }
        }
        if last_detect.elapsed() >= DETECT_CACHE {
            eve_run_present = detect(&base_dir);
            last_detect = Instant::now();
        }

        // Config rollback : cache sur stamp, bascule sans redéploiement ;
        // illisible distingué de l'absence, dernière config conservée.
        let (new_config, new_error) = config_cache.refresh(&base_dir);
        if new_error != config_error {
            match &new_error {
                Some(error) => {
                    append_lanes_log(&results_dir, &format!("config-error {error}"));
                    let _ = event_tx.send(ExecEvent::Note(format!(
                        "Eve Run : {error} ; dernière config conservée (lanes={}, single_queue={})",
                        config.lanes, config.single_queue
                    )));
                }
                None => {
                    append_lanes_log(&results_dir, "config-error résolue");
                }
            }
            config_error = new_error;
            ctx.request_repaint();
            progressed = true;
        }
        if new_config != config {
            config = new_config;
            append_lanes_log(
                &results_dir,
                &format!(
                    "config-change lanes={} single_queue={} effective={}",
                    config.lanes,
                    config.single_queue,
                    config.effective_lanes()
                ),
            );
            let _ = event_tx.send(ExecEvent::Note(if config.single_queue {
                "Eve Run : rollback file unique actif (single_queue)".to_string()
            } else {
                format!("Eve Run : {} voie(s) active(s)", config.effective_lanes())
            }));
            ctx.request_repaint();
            progressed = true;
        }

        let base_status = exec_state(enabled, lock.is_some(), eve_run_present);
        let status = if base_status == ExecStatus::Ready {
            match slots.iter().find_map(|s| s.state.running.as_ref()) {
                Some(running) => ExecStatus::Running {
                    id: running.id.clone(),
                    cmd: running.cmd.clone(),
                },
                None => ExecStatus::Ready,
            }
        } else {
            base_status
        };
        if last_status_sent.as_ref() != Some(&status) {
            last_status_sent = Some(status.clone());
            // L'UI efface le snapshot périmé hors état actif :
            // forcer le renvoi au prochain tour, même inchangé.
            last_snapshot_sent = None;
            let _ = event_tx.send(ExecEvent::Status(status.clone()));
            ctx.request_repaint();
        }

        let stamp = file_stamp(&cmd_file);
        if stamp != last_stamp || read_retry {
            match read_complete_lines(&cmd_file) {
                ReadLines::Lines(new_lines) => {
                    if utf8_alerter.resolved() {
                        append_lanes_log(&results_dir, "commands-utf8-invalide résolu");
                        let _ = event_tx.send(ExecEvent::Note(
                            "Eve Run : commands.jsonl de nouveau valide, gel UTF-8 résolu"
                                .to_string(),
                        ));
                        ctx.request_repaint();
                    }
                    last_stamp = stamp;
                    read_retry = false;
                    let append_from = if new_lines.len() >= lines_cache.len()
                        && new_lines[..lines_cache.len()] == lines_cache[..]
                    {
                        Some(lines_cache.len())
                    } else {
                        None
                    };
                    rebuilder.set_lines(&new_lines, append_from);
                    lines_cache = new_lines;
                    rebuild_needed = true;
                }
                // Lecture transitoire impossible (ronde 2) : dernier
                // état conservé, réessai borné au tour suivant
                // (attente 500 ms ci-dessous, pas de spin).
                ReadLines::Transient => read_retry = true,
                // UTF-8 invalide permanent (ronde 3) : file gelée,
                // diagnostic lanes.log + UI une fois par corruption,
                // réessai sur correction du fichier.
                ReadLines::InvalidUtf8 {
                    offset,
                    complete_len,
                } => {
                    read_retry = true;
                    if note_invalid_utf8(
                        &mut utf8_alerter,
                        &results_dir,
                        &event_tx,
                        offset,
                        complete_len,
                    ) {
                        ctx.request_repaint();
                        progressed = true;
                    }
                }
            }
        }
        if rebuild_needed || last_rebuild.elapsed() >= Duration::from_secs(5) {
            rebuilt = rebuilder.rebuild(&results_dir, chrono::Utc::now(), false);
            notes_fresh = true;
            rebuild_needed = false;
            last_rebuild = Instant::now();
        }
        let running_ids: HashSet<String> = slots
            .iter()
            .filter_map(|s| s.state.running.as_ref().map(|r| r.id.clone()))
            .collect();
        if notes_fresh {
            notes_fresh = false;
            for (_, error) in &rebuilt.invalid {
                let _ = event_tx.send(ExecEvent::InvalidLine(error.clone()));
                ctx.request_repaint();
            }
            for id in &rebuilt.expired {
                let _ = event_tx.send(ExecEvent::Note(format!(
                    "Commande {id} expirée (sans résultat depuis plus de 10 min), ignorée"
                )));
                ctx.request_repaint();
            }
            for id in &rebuilt.claimed {
                if !running_ids.contains(id) {
                    let _ = event_tx.send(ExecEvent::Note(format!(
                        "Commande {id} déjà prise en charge (claim) : .meta non écrit par Eve Console"
                    )));
                    ctx.request_repaint();
                }
            }
        }
        let pending: Vec<CommandLine> = rebuilt
            .pending
            .iter()
            .filter(|c| !running_ids.contains(&c.id))
            .cloned()
            .collect();
        // Attentes journalisées purgées pour les différés expirés ou
        // disparus (ronde 2) ; seuls pending + running les conservent.
        let alive_ids: HashSet<String> = running_ids
            .iter()
            .cloned()
            .chain(pending.iter().map(|c| c.id.clone()))
            .collect();
        retain_logged_waits(&mut logged_waits, &alive_ids);

        // Métas d'enqueue (profondeur à l'arrivée, ticket 15a0).
        metas.retain(|id, _| running_ids.contains(id) || pending.iter().any(|p| &p.id == id));
        for cmd in &pending {
            if !metas.contains_key(&cmd.id) {
                let depth = metas.values().filter(|m| m.start_ts.is_empty()).count();
                metas.insert(cmd.id.clone(), enqueue_meta(depth));
            }
        }

        let cpu_pct = cpu();
        // Faits mémoïsés par id (clés mutex/détections), purgés aux ids
        // en attente ou en cours : aucun reparse par tour (échelle 15a).
        facts_cache.retain(|id, _| running_ids.contains(id) || pending.iter().any(|p| &p.id == id));
        for cmd in pending
            .iter()
            .chain(slots.iter().filter_map(|s| s.state.running.as_ref()))
        {
            facts_cache
                .entry(cmd.id.clone())
                .or_insert_with(|| facts_of(cmd));
        }
        let mut assignments = if status.is_active() && !shutdown {
            let states: Vec<LaneState> = slots.iter().map(|s| s.state.clone()).collect();
            plan_cached(&pending, &states, cpu_pct, &config, &facts_cache)
        } else {
            Vec::new()
        };
        // Anti-doublon eve-run revérifié juste avant chaque lancement,
        // fail-closed (spec T15) : les voies en cours se terminent.
        if !assignments.is_empty() && detect(&base_dir) {
            eve_run_present = true;
            last_detect = Instant::now();
            assignments.clear();
            append_lanes_log(&results_dir, "pause eve-run présent : lancements suspendus");
        }

        let assigned_ids: HashSet<String> = assignments
            .iter()
            .map(|a| pending[a.pending_index].id.clone())
            .collect();
        for assignment in &assignments {
            let cmd = pending[assignment.pending_index].clone();
            launch_lane(
                &base_dir,
                &results_dir,
                &mut slots[assignment.lane],
                cmd,
                &mut metas,
                &msg_tx,
                &event_tx,
                &ctx,
            );
            logged_waits.retain(|(id, _)| id != &pending[assignment.pending_index].id);
            progressed = true;
        }

        // Attentes mutex/CPU journalisées une fois par (id, raison) ;
        // la valeur CPU mesurée est rattachée à l'id dans lanes.log.
        let busy: Vec<BusyCmd> = slots
            .iter()
            .filter_map(|s| s.state.running.as_ref())
            .map(|running| BusyCmd {
                id: running.id.clone(),
                worker: running.lane.clone(),
                facts: facts_cache
                    .get(&running.id)
                    .cloned()
                    .unwrap_or_else(|| facts_of(running)),
            })
            .collect();
        let mut deferred: Vec<DeferredInfo> = Vec::new();
        if status.is_active() {
            for cmd in &pending {
                if assigned_ids.contains(&cmd.id) {
                    continue;
                }
                let facts = facts_cache
                    .get(&cmd.id)
                    .cloned()
                    .unwrap_or_else(|| facts_of(cmd));
                if let Some(reason) = wait_reason_facts(&facts, &busy, cpu_pct) {
                    if logged_waits.insert((cmd.id.clone(), reason.clone())) {
                        let measured = if reason.starts_with("cpu") {
                            match cpu_pct {
                                Some(pct) => format!(" cpu={pct:.0}%"),
                                None => " cpu=inconnu".to_string(),
                            }
                        } else {
                            String::new()
                        };
                        append_lanes_log(
                            &results_dir,
                            &format!("wait {} {reason}{measured}", cmd.id),
                        );
                    }
                    deferred.push(DeferredInfo {
                        id: cmd.id.clone(),
                        reason,
                        cmd: cmd.cmd.chars().take(120).collect(),
                        worker: cmd.lane.clone(),
                    });
                }
            }
        }

        // Instantané voies pour l'UI (15c), seulement sur changement.
        let snapshot = lanes_snapshot(&slots, &config, pending.len(), cpu_pct, deferred);
        if last_snapshot_sent.as_ref() != Some(&snapshot) {
            last_snapshot_sent = Some(snapshot.clone());
            let _ = event_tx.send(ExecEvent::Lanes(snapshot));
            ctx.request_repaint();
        }

        // Attente événementielle : watcher, contrôle ou fin de voie
        // réveillent immédiatement ; garde-fous bornés (détection,
        // heartbeat, repli watcher, réévaluation CPU/voie morte).
        let wake_now = file_stamp(&cmd_file) != last_stamp && !read_retry;
        if !progressed && !wake_now {
            let mut wait = DETECT_CACHE.saturating_sub(last_detect.elapsed());
            if lock.is_some() {
                wait = wait.min(HEARTBEAT_INTERVAL.saturating_sub(last_heartbeat.elapsed()));
            } else if enabled {
                wait = wait.min(LOCK_RETRY_INTERVAL);
            }
            if fallback {
                wait = wait.min(FALLBACK_POLL_INTERVAL);
            }
            if any_running || !pending.is_empty() || read_retry {
                wait = wait.min(Duration::from_millis(500));
            }
            match msg_rx.recv_timeout(wait) {
                Ok(msg) => {
                    let mut dones = Vec::new();
                    handle_msg(
                        msg,
                        &mut enabled,
                        &mut slots,
                        &mut shutdown,
                        &mut fallback,
                        &results_dir,
                        &event_tx,
                        &ctx,
                        &mut dones,
                    );
                    if !dones.is_empty() {
                        // Même règle qu'en tête de boucle : une fin de
                        // voie invalide le pending reconstruit, sinon
                        // la commande terminée est réassignée puis
                        // skip claim en boucle jusqu'au garde-fou 5 s.
                        rebuild_needed = true;
                    }
                    process_dones(
                        dones,
                        &results_dir,
                        &mut slots,
                        &mut metas,
                        &mut logged_waits,
                        &mut rebuilder,
                        &event_tx,
                        &ctx,
                    );
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    shutdown = true;
                    for slot in slots.iter_mut() {
                        slot.stop.store(true, Ordering::SeqCst);
                    }
                }
            }
        }
    }
}

/// Méta d'enqueue partagée (boucle + lancement) : enqueue = instant
/// de première vue de la ligne par l'exécuteur (horloge PC,
/// amendement 2 spec T15), profondeur = attente devant à l'arrivée.
/// Le ts payload (créé côté VM avant l'append SSH, ~2,25 s de
/// transit) ne sert plus qu'à l'expiration : une commande retardée
/// plus de 600 s en transit expire avant d'être vue — contrat
/// conservé, c'est aussi l'anti-rejeu des vieilles lignes au
/// démarrage.
fn enqueue_meta(queue_depth: usize) -> CommandMeta {
    CommandMeta {
        enqueue_ts: now_rfc3339(),
        start_ts: String::new(),
        end_ts: String::new(),
        queue_depth,
        lane: None,
        repo: None,
    }
}

/// Traitement partagé des fins de voies (drain haut de boucle et
/// réveil d'attente) : purge des attentes journalisées + libération.
#[allow(clippy::too_many_arguments)]
fn process_dones(
    dones: Vec<LaneDone>,
    results_dir: &Path,
    slots: &mut [LaneSlot],
    metas: &mut HashMap<String, CommandMeta>,
    logged_waits: &mut HashSet<(String, String)>,
    rebuilder: &mut QueueRebuilder,
    event_tx: &Sender<ExecEvent>,
    ctx: &eframe::egui::Context,
) {
    for done in dones {
        logged_waits.retain(|(id, _)| id != &done.id);
        // Terminée ici (.exit écrit par la voie) : terminale dans le
        // cache rebuild dès maintenant, même si le rebuild suivant
        // tarde — le pending périmé ne la ressuscite plus dès que le
        // filtre running tombe (boucle assign/skip lanes.log prod).
        if matches!(done.outcome, LaneOutcome::Completed(_)) {
            rebuilder.terminal.insert(done.id.clone());
        }
        finish_lane_done(results_dir, slots, metas, event_tx, ctx, done);
    }
}

/// Lance une commande sur une voie : claim/verrou/expiration inchangés
/// (dans `run_command`), thread dédié, `.meta` complet avant `.exit`.
#[allow(clippy::too_many_arguments)]
fn launch_lane(
    base_dir: &Path,
    results_dir: &Path,
    slot: &mut LaneSlot,
    cmd: CommandLine,
    metas: &mut HashMap<String, CommandMeta>,
    msg_tx: &SyncSender<LoopMsg>,
    event_tx: &Sender<ExecEvent>,
    ctx: &eframe::egui::Context,
) {
    let lane = slot.state.index;
    let depth_now = metas.values().filter(|m| m.start_ts.is_empty()).count();
    let meta = metas
        .entry(cmd.id.clone())
        .or_insert_with(|| enqueue_meta(depth_now));
    meta.start_ts = now_rfc3339();
    meta.lane = Some(lane);
    meta.repo = meta_repo(&cmd);
    let meta_clone = meta.clone();

    if cmd.lane.is_some() {
        slot.state.worker = cmd.lane.clone();
    }
    slot.state.running = Some(cmd.clone());
    slot.meta = Some(meta_clone.clone());
    slot.started = Some(Instant::now());
    slot.started_ts = Some(meta_clone.start_ts.clone());
    slot.stop.store(false, Ordering::SeqCst);
    append_lanes_log(
        results_dir,
        &format!(
            "assign {} lane={} worker={} tags={}",
            cmd.id,
            lane,
            cmd.lane.as_deref().unwrap_or("-"),
            if cmd.tags.is_empty() {
                "-".to_string()
            } else {
                cmd.tags.join(",")
            }
        ),
    );

    let base_dir = base_dir.to_path_buf();
    let results_dir = results_dir.to_path_buf();
    let stop = slot.stop.clone();
    let msg_tx = msg_tx.clone();
    let event_tx = event_tx.clone();
    let ctx = ctx.clone();
    slot.handle = Some(std::thread::spawn(move || {
        let id_for_output = cmd.id.clone();
        let tx = event_tx.clone();
        let ctx2 = ctx.clone();
        let mut tick = move |line_out: Option<&str>| {
            if line_out.is_some() {
                let _ = tx.send(ExecEvent::Output {
                    id: id_for_output.clone(),
                });
                ctx2.request_repaint();
            }
        };
        let outcome = run_command(&base_dir, &cmd, &stop, &mut tick);
        let done_outcome = match outcome {
            RunOutcome::Completed(code) => {
                // `.meta` complet AVANT le `.exit` (revue 15a0).
                let mut meta = meta_clone;
                meta.end_ts = now_rfc3339();
                if meta.start_ts.is_empty() {
                    meta.start_ts = meta.end_ts.clone();
                }
                if !write_meta(&results_dir, &cmd.id, &meta) {
                    let _ = event_tx.send(ExecEvent::Note(format!(
                        "Écriture du .meta impossible pour {}",
                        cmd.id
                    )));
                    ctx.request_repaint();
                }
                let exit_ok = write_exit(&results_dir, &cmd.id, code)
                    || std::fs::write(
                        results_dir.join(format!("{}.exit", cmd.id)),
                        code.to_string(),
                    )
                    .is_ok();
                if !exit_ok {
                    let _ = event_tx.send(ExecEvent::Note(format!(
                        "Écriture du .exit difficile pour {}",
                        cmd.id
                    )));
                    ctx.request_repaint();
                } else {
                    // Critère 4 : claim retiré après .meta + .exit.
                    let _ = std::fs::remove_file(results_dir.join(format!("{}.claim", cmd.id)));
                }
                LaneOutcome::Completed(code)
            }
            RunOutcome::Skipped => LaneOutcome::Skipped,
        };
        let _ = msg_tx.send(LoopMsg::LaneDone(LaneDone {
            lane,
            id: cmd.id.clone(),
            outcome: done_outcome,
        }));
    }));
}

/// Fin de voie remontée : note, journal, libération (worker d'affinité
/// conservé pour la stabilité, sauf réassignation par `plan`).
fn finish_lane_done(
    results_dir: &Path,
    slots: &mut [LaneSlot],
    metas: &mut HashMap<String, CommandMeta>,
    event_tx: &Sender<ExecEvent>,
    ctx: &eframe::egui::Context,
    done: LaneDone,
) {
    let Some(slot) = slots.get_mut(done.lane) else {
        return;
    };
    if slot.state.running.as_ref().map(|r| &r.id) != Some(&done.id) {
        return;
    }
    let duration_ms = slot.started.map(|t| t.elapsed().as_millis()).unwrap_or(0);
    match done.outcome {
        LaneOutcome::Completed(code) => {
            append_lanes_log(
                results_dir,
                &format!(
                    "finish {} lane={} code={} duration_ms={}",
                    done.id, done.lane, code, duration_ms
                ),
            );
            let note = if code == 124 {
                format!(
                    "Commande {} interrompue : timeout {} s (code 124)",
                    done.id,
                    COMMAND_TIMEOUT.as_secs()
                )
            } else {
                format!(
                    "Commande {} terminée (code {code}, voie {})",
                    done.id, done.lane
                )
            };
            let _ = event_tx.send(ExecEvent::Note(note));
        }
        LaneOutcome::Skipped => {
            append_lanes_log(
                results_dir,
                &format!("skip {} lane={} claim", done.id, done.lane),
            );
            metas.remove(&done.id);
            let _ = event_tx.send(ExecEvent::Note(format!(
                "Commande {} déjà prise en charge (claim) : .meta non écrit par Eve Console",
                done.id
            )));
        }
    }
    ctx.request_repaint();
    slot.state.running = None;
    slot.meta = None;
    slot.started = None;
    slot.started_ts = None;
}

fn lanes_snapshot(
    slots: &[LaneSlot],
    config: &LaneConfig,
    pending_count: usize,
    cpu_pct: Option<f32>,
    deferred: Vec<DeferredInfo>,
) -> LanesSnapshot {
    let effective = config.effective_lanes();
    let lanes = slots
        .iter()
        .filter(|s| s.state.index < effective || s.state.running.is_some())
        .map(|s| LaneStatus {
            index: s.state.index,
            worker: s.state.running.as_ref().and_then(|r| r.lane.clone()),
            affinity: s.state.worker.clone(),
            running_id: s.state.running.as_ref().map(|r| r.id.clone()),
            cmd: s.state.running.as_ref().map(|r| r.cmd.clone()),
            tags: s
                .state
                .running
                .as_ref()
                .map(|r| r.tags.clone())
                .unwrap_or_default(),
            started_ts: s.started_ts.clone(),
            latency_ms: s.meta.as_ref().and_then(|m| {
                let start = chrono::DateTime::parse_from_rfc3339(&m.start_ts).ok()?;
                let enqueue = chrono::DateTime::parse_from_rfc3339(&m.enqueue_ts).ok()?;
                let ms = start.signed_duration_since(enqueue).num_milliseconds();
                (0..=7 * 24 * 3600 * 1000).contains(&ms).then_some(ms)
            }),
            queue_depth: s.meta.as_ref().map(|m| m.queue_depth),
        })
        .collect();
    LanesSnapshot {
        lanes,
        single_queue: config.single_queue,
        effective_lanes: effective,
        pending_count,
        cpu_pct: cpu_pct.map(|pct| (pct / 5.0).round() as u32 * 5),
        deferred,
    }
}

/// Applique un contrôle. `StopLane`/`StopAll` posent le drapeau d'arrêt
/// des voies visées (code 130, arbre tué dans `run_command`).
fn apply_control(
    control: ExecControl,
    enabled: &mut bool,
    slots: &mut [LaneSlot],
    shutdown: &mut bool,
    results_dir: &Path,
) {
    match control {
        ExecControl::SetEnabled(on) => *enabled = on,
        ExecControl::StopLane(lane) => {
            if let Some(slot) = slots.get_mut(lane) {
                if slot.state.running.is_some() {
                    slot.stop.store(true, Ordering::SeqCst);
                    append_lanes_log(results_dir, &format!("stop lane={lane}"));
                }
            }
        }
        ExecControl::StopAll => {
            for slot in slots.iter_mut() {
                if slot.state.running.is_some() {
                    slot.stop.store(true, Ordering::SeqCst);
                }
            }
            append_lanes_log(results_dir, "stop all");
        }
        ExecControl::Shutdown => {
            for slot in slots.iter_mut() {
                slot.stop.store(true, Ordering::SeqCst);
            }
            *shutdown = true;
        }
    }
}

/// Bascule en repli polling lent après une erreur runtime du watcher,
/// signalée par une note explicite (une seule fois).
fn apply_watcher_error(
    error: &str,
    fallback: &mut bool,
    event_tx: &Sender<ExecEvent>,
    ctx: &eframe::egui::Context,
) {
    if *fallback {
        return;
    }
    *fallback = true;
    let _ = event_tx.send(ExecEvent::Note(format!(
        "Watcher commands.jsonl en erreur ({error}) : repli polling lent ({} s) actif",
        FALLBACK_POLL_INTERVAL.as_secs()
    )));
    ctx.request_repaint();
}

/// Traite un message de boucle ; les fins de voies sont collectées.
#[allow(clippy::too_many_arguments)]
fn handle_msg(
    msg: LoopMsg,
    enabled: &mut bool,
    slots: &mut [LaneSlot],
    shutdown: &mut bool,
    fallback: &mut bool,
    results_dir: &Path,
    event_tx: &Sender<ExecEvent>,
    ctx: &eframe::egui::Context,
    dones: &mut Vec<LaneDone>,
) {
    match msg {
        LoopMsg::Control(control) => apply_control(control, enabled, slots, shutdown, results_dir),
        // Réveil watcher : le stamp commands.jsonl est revérifié
        // en tête du tour suivant, rien à mémoriser ici.
        LoopMsg::Fs => {}
        LoopMsg::WatcherError(e) => apply_watcher_error(&e, fallback, event_tx, ctx),
        LoopMsg::LaneDone(done) => dones.push(done),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    fn tmpdir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("eve-console-exec-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("results")).unwrap();
        dir
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir);
    }

    fn line(id: &str, cmd: &str, cwd: Option<&str>) -> CommandLine {
        CommandLine {
            id: id.to_string(),
            ts: None,
            cmd: cmd.to_string(),
            cwd: cwd.map(|c| c.to_string()),
            lane: None,
            tags: Vec::new(),
        }
    }

    #[test]
    fn base64_vecteurs_connus() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode("héllo".as_bytes()), "aMOpbGxv");
    }

    #[test]
    fn exec_state_decisions() {
        assert_eq!(exec_state(true, true, false), ExecStatus::Ready);
        assert_eq!(exec_state(true, true, true), ExecStatus::PausedEveRun);
        assert_eq!(exec_state(true, false, false), ExecStatus::HeldByOther);
        assert_eq!(exec_state(true, false, true), ExecStatus::HeldByOther);
        assert_eq!(exec_state(false, true, false), ExecStatus::Disabled);
        assert_eq!(exec_state(false, false, true), ExecStatus::Disabled);
    }

    #[test]
    fn heartbeat_eve_run_frais_ou_perime() {
        let dir = tmpdir("heartbeat");
        let now = SystemTime::now();
        assert!(!eve_run_heartbeat_fresh(&dir, now));
        std::fs::write(dir.join("eve-run.alive"), "123").unwrap();
        assert!(eve_run_heartbeat_fresh(&dir, now));
        assert!(!eve_run_heartbeat_fresh(
            &dir,
            now + Duration::from_secs(30)
        ));
        cleanup(&dir);
    }

    #[test]
    fn claim_premier_ok_second_refuse() {
        let dir = tmpdir("claim");
        let results = dir.join("results");
        assert!(claim_command(&results, "42"));
        assert!(!claim_command(&results, "42"));
        assert_eq!(claim_pid(&results, "42"), Some(std::process::id()));
        std::fs::write(results.join("43.exit"), "0").unwrap();
        assert!(!claim_command(&results, "43"));
        cleanup(&dir);
    }

    #[test]
    fn pid_alive_parse_tasklist() {
        let out = "powershell.exe  23804 Console  1  12 345 K\nCode.exe  11800 Console";
        assert!(pid_alive_in(out, 23804));
        assert!(!pid_alive_in(out, 99999));
        assert!(!pid_alive_in("", 1));
    }

    #[test]
    fn balayage_temporaires_pid_mort_supprimes_pid_vivant_conserves() {
        let dir = tmpdir("sweep");
        let alive_pid = std::process::id();
        let dead_pid = alive_pid.wrapping_add(1_000_000);
        let dead_files = [
            format!("eve-run-999-{dead_pid}.out"),
            format!("eve-run-999-{dead_pid}.err"),
            format!("eve-run-999-{dead_pid}.ps1"),
            format!("eve-wrapper-{dead_pid}-1.ps1"),
        ];
        let kept_files = [
            format!("eve-run-999-{alive_pid}.out"),
            format!("eve-wrapper-{alive_pid}-7.ps1"),
            "eve-run-sans-pid.out".to_string(),
            "autre.txt".to_string(),
        ];
        for name in dead_files.iter().chain(kept_files.iter()) {
            std::fs::write(dir.join(name), "x").unwrap();
        }
        let alive = |pid: u32| pid == alive_pid;
        let (removed, failed) = sweep_temp_dir(&dir, &alive);
        assert_eq!(removed, dead_files.len(), "suppressions: {removed}");
        assert!(failed.is_empty(), "echecs: {failed:?}");
        for name in &dead_files {
            assert!(!dir.join(name).exists(), "residu {name}");
        }
        for name in &kept_files {
            assert!(
                dir.join(name).exists(),
                "fichier a conserver supprime: {name}"
            );
        }
        cleanup(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn run_command_ecrit_txt_et_exit_0() {
        let dir = tmpdir("run-ok");
        let stop = AtomicBool::new(false);
        let mut lines_seen: Vec<String> = Vec::new();
        let out = run_command(
            &dir,
            &line("100", "Write-Host 'hello-v3'", None),
            &stop,
            &mut |l| {
                if let Some(text) = l {
                    lines_seen.push(text.to_string());
                }
            },
        );
        assert_eq!(out, RunOutcome::Completed(0));
        let txt = std::fs::read_to_string(dir.join("results").join("100.txt")).unwrap();
        assert!(txt.contains("hello-v3"), "sortie: {txt}");
        assert!(lines_seen.iter().any(|l| l.contains("hello-v3")));
        // Le .exit est écrit par l'appelant (après le .meta, revue 15a0).
        assert!(write_exit(&dir.join("results"), "100", 0));
        let exit = std::fs::read_to_string(dir.join("results").join("100.exit")).unwrap();
        assert_eq!(exit.trim(), "0");
        cleanup(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn run_command_code_echec_conserve() {
        let dir = tmpdir("run-fail");
        let stop = AtomicBool::new(false);
        let out = run_command(
            &dir,
            &line("101", "cmd /c exit 3", None),
            &stop,
            &mut |_| {},
        );
        assert_eq!(out, RunOutcome::Completed(3));
        assert!(write_exit(&dir.join("results"), "101", 3));
        let exit = std::fs::read_to_string(dir.join("results").join("101.exit")).unwrap();
        assert_eq!(exit.trim(), "3");
        cleanup(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn run_command_honore_cwd() {
        let dir = tmpdir("run-cwd");
        let stop = AtomicBool::new(false);
        let cwd = dir.to_string_lossy().to_string();
        let out = run_command(
            &dir,
            &line("102", "(Get-Location).Path", Some(&cwd)),
            &stop,
            &mut |_| {},
        );
        assert_eq!(out, RunOutcome::Completed(0));
        let txt = std::fs::read_to_string(dir.join("results").join("102.txt")).unwrap();
        assert!(txt.contains("eve-console-exec-run-cwd"), "sortie: {txt}");
        cleanup(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn run_command_stop_code_130_rapide() {
        let dir = tmpdir("run-stop");
        let stop = AtomicBool::new(false);
        let started = Instant::now();
        let mut ticks = 0usize;
        let out = run_command(
            &dir,
            &line("103", "Start-Sleep -Seconds 30", None),
            &stop,
            &mut |_| {
                ticks += 1;
                if ticks >= 6 {
                    stop.store(true, Ordering::SeqCst);
                }
            },
        );
        assert_eq!(out, RunOutcome::Completed(130));
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "arrêt trop lent : {:?}",
            started.elapsed()
        );
        cleanup(&dir);
    }

    #[test]
    fn lock_frais_refuse_perime_repris() {
        let dir = tmpdir("lock");
        let now = SystemTime::now();
        let lock = acquire_lock_at(&dir, now, Duration::from_secs(15)).expect("premier verrou");
        assert!(acquire_lock_at(&dir, now, Duration::from_secs(15)).is_none());
        let later = now + Duration::from_secs(60);
        assert!(acquire_lock_at(&dir, later, Duration::from_secs(15)).is_some());
        drop(lock);
        cleanup(&dir);
    }

    #[test]
    fn detection_eve_run_parse() {
        let lines = "1234|powershell.exe -File C:\\Users\\Public\\eve-chat\\eve-run.ps1\n\
                     2345|powershell.exe -Command Get-CimInstance Win32_Process eve-run.ps1\n\
                     3456|Code.exe";
        assert!(eve_run_detected_in(lines));
        let lines2 = "2345|powershell.exe -Command Get-CimInstance Win32_Process\n3456|Code.exe";
        assert!(!eve_run_detected_in(lines2));
        assert!(!eve_run_detected_in(""));
    }
    #[cfg(windows)]
    #[test]
    fn repro_deux_couches_pipe_bloque_run_command() {
        let dir = tmpdir("repro-pipe2");
        let stop = AtomicBool::new(false);
        let inner = dir.join("inner.ps1");
        let inner_text = format!(
            "$p=Start-Process -FilePath powershell -ArgumentList '-NoProfile','-Command','Start-Sleep -Seconds 25' -WindowStyle Hidden -RedirectStandardOutput '{}' -RedirectStandardError '{}' -PassThru\n$p.Id | Out-File -Encoding ascii '{}'\nWrite-Output 'DONE'\n",
            dir.join("grandchild.log").display(),
            dir.join("grandchild.err.log").display(),
            dir.join("grandchild.pid").display()
        );
        std::fs::write(&inner, inner_text).unwrap();
        let cmd = format!(
            "powershell -NoProfile -ExecutionPolicy Bypass -File '{}'",
            inner.display()
        );
        // Id unique par processus de test : les temporaires du wrapper
        // vivent dans le temp systeme (eve-run-<id>-<pid wrapper>), un id
        // fixe "901" fait echouer le balayage des qu'une autre suite
        // concurrente execute ce meme test (fichiers de l'autre instance
        // comptes comme residus, prouve le 25 Dec 2026).
        let id = format!("901-{}", std::process::id());
        let started = Instant::now();
        let out = run_command(&dir, &line(&id, &cmd, None), &stop, &mut |_| {});
        let elapsed = started.elapsed();
        let exit_exists = dir.join("results").join(format!("{id}.exit")).exists();
        println!("REPRO2 elapsed={elapsed:?} outcome={out:?} exit_exists={exit_exists}");
        assert_eq!(out, RunOutcome::Completed(0));
        // Le .exit est écrit par l'appelant après le .meta (revue 15a0) :
        // run_command seul ne le produit plus.
        assert!(
            !exit_exists,
            ".exit écrit par run_command (ordre meta/exit)"
        );
        assert!(write_exit(&dir.join("results"), &id, 0));
        let txt = std::fs::read_to_string(dir.join("results").join(format!("{id}.txt"))).unwrap();
        assert!(txt.contains("DONE"), "sortie: {txt}");
        assert!(
            elapsed < Duration::from_secs(12),
            "run_command bloque {elapsed:?} par le petit-fils heritant du pipe de capture"
        );
        // Le petit-fils detache tient les handles .out/.err : les temporaires
        // 901 subsistent apres run_command. Une fois le petit-fils tue, le
        // balayage (critere PID mort) doit les faire disparaitre.
        let grandchild_pid: u32 = std::fs::read_to_string(dir.join("grandchild.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let mut kill = Command::new("taskkill");
        kill.args(["/PID", &grandchild_pid.to_string(), "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        no_window(&mut kill);
        let _ = kill.status();
        let deadline = Instant::now() + Duration::from_secs(5);
        while pid_alive(grandchild_pid) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            !pid_alive(grandchild_pid),
            "petit-fils {grandchild_pid} encore vivant"
        );
        // Balayage borne a 5 s : la liberation des handles par le
        // petit-fils tue n'est pas synchronisee avec sa disparition de
        // tasklist ; on reessaie, assertion inchangee ensuite. Le prefixe
        // est celui de cette execution (id unique), jamais celui d'une
        // suite concurrente.
        let prefix = format!("eve-run-{id}-");
        let sweep_deadline = Instant::now() + Duration::from_secs(5);
        let (residus, failed) = loop {
            let (_removed, failed) = sweep_temp_dir(&std::env::temp_dir(), &pid_alive_strict);
            let residus: Vec<String> = std::fs::read_dir(std::env::temp_dir())
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| n.starts_with(&prefix))
                .collect();
            if residus.is_empty() || Instant::now() >= sweep_deadline {
                break (residus, failed);
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        assert!(
            residus.is_empty(),
            "residus {id} apres balayage: {residus:?} (echecs balayage: {failed:?})"
        );
        cleanup(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn run_command_timeout_tue_arbre() {
        let dir = tmpdir("run-timeout");
        let stop = AtomicBool::new(false);
        let pid_file = dir.join("child.pid");
        let cmd = format!(
            "$PID | Out-File -Encoding ascii '{}'; Start-Sleep -Seconds 30",
            pid_file.display()
        );
        let started = Instant::now();
        let out = run_command_with_timeout(
            &dir,
            &line("104", &cmd, None),
            &stop,
            &mut |_| {},
            Duration::from_secs(2),
        );
        let elapsed = started.elapsed();
        assert_eq!(out, RunOutcome::Completed(124));
        assert!(
            elapsed < Duration::from_secs(8),
            "timeout trop lent : {elapsed:?}"
        );
        assert!(write_exit(&dir.join("results"), "104", 124));
        let exit = std::fs::read_to_string(dir.join("results").join("104.exit")).unwrap();
        assert_eq!(exit.trim(), "124");
        let txt = std::fs::read_to_string(dir.join("results").join("104.txt")).unwrap();
        assert!(txt.contains("timeout"), "sortie: {txt}");
        let child_pid: u32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while pid_alive(child_pid) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            !pid_alive(child_pid),
            "processus enfant {child_pid} encore vivant"
        );
        cleanup(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn run_command_stderr_et_utf8_dans_txt() {
        // stdout et stderr vivent dans deux fichiers temporaires drainés
        // incrémentalement : les deux flux arrivent dans le .txt, sans
        // garantie d'entrelacement exact entre flux.
        let dir = tmpdir("run-stderr");
        let stop = AtomicBool::new(false);
        let out = run_command(
            &dir,
            &line(
                "105",
                "Write-Output 'sortie-héllo'; Write-Error 'erreur-été'; Write-Host 'host-été'",
                None,
            ),
            &stop,
            &mut |_| {},
        );
        assert_eq!(out, RunOutcome::Completed(0));
        let txt = std::fs::read_to_string(dir.join("results").join("105.txt")).unwrap();
        assert!(txt.contains("sortie-héllo"), "sortie: {txt}");
        assert!(txt.contains("erreur-été"), "sortie: {txt}");
        assert!(txt.contains("host-été"), "sortie: {txt}");
        cleanup(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn run_command_sortie_live_pendant_execution() {
        let dir = tmpdir("run-live");
        let stop = AtomicBool::new(false);
        let txt_path = dir.join("results").join("106.txt");
        let mut live_seen = false;
        let out = run_command(
            &dir,
            &line(
                "106",
                "Write-Output 'live-1'; Start-Sleep -Seconds 3; Write-Output 'live-2'",
                None,
            ),
            &stop,
            &mut |l| {
                if let Some(text) = l {
                    if text.contains("live-1") {
                        live_seen = std::fs::read_to_string(&txt_path)
                            .map(|t| t.contains("live-1"))
                            .unwrap_or(false);
                    }
                }
            },
        );
        assert_eq!(out, RunOutcome::Completed(0));
        assert!(live_seen, "live-1 absent du .txt pendant l'exécution");
        let txt = std::fs::read_to_string(&txt_path).unwrap();
        assert!(txt.contains("live-2"), "sortie: {txt}");
        cleanup(&dir);
    }

    // --- Ticket 15a0 : prise en charge événementielle + `.meta` ---

    fn append_json_line(dir: &Path, obj: &serde_json::Value) {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("commands.jsonl"))
            .unwrap();
        writeln!(f, "{obj}").unwrap();
    }

    fn append_command_ts(dir: &Path, id: &str, cmd: &str, ts: chrono::DateTime<chrono::Utc>) {
        append_json_line(
            dir,
            &serde_json::json!({
                "id": id,
                "ts": ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                "cmd": cmd,
            }),
        );
    }

    fn append_command(dir: &Path, id: &str, cmd: &str) {
        append_command_ts(dir, id, cmd, chrono::Utc::now());
    }

    fn spawn_test_loop(
        dir: &Path,
        watcher: WatcherSetup,
    ) -> (
        Receiver<ExecEvent>,
        Sender<ExecControl>,
        std::thread::JoinHandle<()>,
    ) {
        spawn_executor_with(
            dir.to_path_buf(),
            eframe::egui::Context::default(),
            |_| false,
            watcher,
            || Some(0.0),
        )
    }

    fn stop_loop(control: &Sender<ExecControl>, handle: std::thread::JoinHandle<()>) {
        let _ = control.send(ExecControl::Shutdown);
        // Join borné : une boucle bloquée fait échouer le test au lieu de
        // le suspendre indéfiniment.
        let deadline = Instant::now() + Duration::from_secs(15);
        while !handle.is_finished() {
            assert!(
                Instant::now() < deadline,
                "boucle exécuteur toujours vivante 15 s après Shutdown"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
        let _ = handle.join();
    }

    /// Draine les notes d'exécuteur reçues pendant `dur`.
    fn collect_notes(rx: &Receiver<ExecEvent>, dur: Duration) -> Vec<String> {
        let mut notes = Vec::new();
        let deadline = Instant::now() + dur;
        while Instant::now() < deadline {
            if let Ok(ExecEvent::Note(note)) = rx.recv_timeout(Duration::from_millis(50)) {
                notes.push(note);
            }
        }
        notes
    }

    /// Sérialise les tests sensibles à la latence : la borne ≤ 1 s de la
    /// spec devenait fragile sous charge parallèle (revue ticket 15a0).
    static TIMING_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn timing_guard() -> std::sync::MutexGuard<'static, ()> {
        TIMING_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wait_ready(rx: &Receiver<ExecEvent>) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Ok(ExecEvent::Status(ExecStatus::Ready)) =
                rx.recv_timeout(Duration::from_millis(200))
            {
                return;
            }
        }
        panic!("exécuteur pas Ready sous 10 s");
    }

    fn wait_note(rx: &Receiver<ExecEvent>, needle: &str, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Ok(ExecEvent::Note(note)) = rx.recv_timeout(Duration::from_millis(200)) {
                if note.contains(needle) {
                    return true;
                }
            }
        }
        false
    }

    fn wait_file(path: &Path, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if path.exists() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        path.exists()
    }

    fn meta_of(dir: &Path, id: &str) -> CommandMeta {
        let text = std::fs::read_to_string(dir.join("results").join(format!("{id}.meta"))).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn ts_ms(s: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(s)
            .unwrap()
            .timestamp_millis()
    }

    #[cfg(windows)]
    #[test]
    fn prise_en_charge_evenementielle() {
        let _timing = timing_guard();
        // Phase 1 : watcher réel, début d'exécution <= 1 s après l'append.
        let dir = tmpdir("evt-fast");
        let (events, control, handle) = spawn_test_loop(&dir, WatcherSetup::Real);
        wait_ready(&events);
        append_command(&dir, "evt1", "Write-Output 'evt-ok'");
        let got = wait_file(
            &dir.join("results").join("evt1.meta"),
            Duration::from_secs(10),
        );
        let meta = if got {
            Some(meta_of(&dir, "evt1"))
        } else {
            None
        };
        stop_loop(&control, handle);
        let meta = meta.expect(".meta absent après 10 s");
        let latency = ts_ms(&meta.start_ts) - ts_ms(&meta.enqueue_ts);
        assert!(
            latency <= 1000,
            "prise en charge {latency} ms > 1000 ms (polling ?)"
        );
        cleanup(&dir);

        // Phase 2 : événement manqué (watcher muet) -> rattrapage borné
        // d'entretien, aucune perte. Discriminant : le rattrapage n'est
        // pas le repli — aucune note « repli polling » ne doit paraître.
        let dir = tmpdir("evt-missed");
        let (events, control, handle) = spawn_test_loop(&dir, WatcherSetup::Silent);
        wait_ready(&events);
        append_command(&dir, "evt2", "Write-Output 'rattrape'");
        let got_exit = wait_file(
            &dir.join("results").join("evt2.exit"),
            Duration::from_secs(12),
        );
        let got_meta = wait_file(
            &dir.join("results").join("evt2.meta"),
            Duration::from_secs(5),
        );
        let notes = collect_notes(&events, Duration::from_millis(500));
        stop_loop(&control, handle);
        assert!(got_exit, "commande perdue sans événement watcher");
        assert!(got_meta, ".meta absent après rattrapage");
        assert!(
            !notes.iter().any(|n| n.contains("repli polling")),
            "rattrapage confondu avec le repli : {notes:?}"
        );
        cleanup(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn append_pendant_execution_pris_en_charge_sans_attente() {
        // Must (revue ticket 15a0) : une commande appendée pendant un run
        // doit démarrer ≤ 1 s après la fin du run en cours, sans attendre
        // le prochain réveil d'entretien (≤ 3 s).
        let _timing = timing_guard();
        let dir = tmpdir("evt-append-run");
        let (events, control, handle) = spawn_test_loop(&dir, WatcherSetup::Real);
        wait_ready(&events);
        let gate = dir.join("gate.txt");
        let gate_cmd = format!(
            "while (-not (Test-Path '{}')) {{ Start-Sleep -Milliseconds 50 }}; Write-Output 'gate-ok'",
            gate.display()
        );
        append_command(&dir, "gate1", &gate_cmd);
        let claimed = wait_file(
            &dir.join("results").join("gate1.claim"),
            Duration::from_secs(10),
        );
        assert!(claimed, "gate1 jamais démarrée");
        std::thread::sleep(Duration::from_millis(300));
        append_command(&dir, "fast2", "Write-Output 'fast-ok'");
        // Laisser l'événement watcher arriver pendant le run.
        std::thread::sleep(Duration::from_millis(300));
        std::fs::write(&gate, "go").unwrap();
        // 15a : fast2 part en parallèle de gate1 et peut finir avant ;
        // attendre les deux .meta avant de les lire.
        let got = wait_file(
            &dir.join("results").join("fast2.meta"),
            Duration::from_secs(15),
        ) && wait_file(
            &dir.join("results").join("gate1.meta"),
            Duration::from_secs(15),
        );
        let metas = if got {
            Some((meta_of(&dir, "gate1"), meta_of(&dir, "fast2")))
        } else {
            None
        };
        stop_loop(&control, handle);
        let (m1, m2) = metas.expect("fast2.meta absent après 15 s");
        let latency = ts_ms(&m2.start_ts) - ts_ms(&m1.end_ts);
        assert!(
            latency <= 1000,
            "prise en charge après run {latency} ms > 1000 ms (événement drainé puis attente ?)"
        );
        assert_eq!(
            m2.queue_depth, 0,
            "fast2 derrière un run en cours : profondeur 0 attendue"
        );
        cleanup(&dir);
    }

    #[test]
    fn enqueue_meta_ignore_ts_payload() {
        // Amendement 2 (déploiement T15) : enqueue = ligne vue par
        // l'exécuteur (horloge PC), pas le ts payload créé côté VM
        // avant l'append SSH (~2,25 s de transit comptés à tort).
        // ts payload d'il y a 120 s : enqueue_meta ne le prend plus
        // en paramètre, il ne peut plus le recopier.
        let payload_ms = (chrono::Utc::now() - chrono::Duration::seconds(120)).timestamp_millis();
        let before = chrono::Utc::now().timestamp_millis();
        let meta = enqueue_meta(3);
        let after = chrono::Utc::now().timestamp_millis();
        let enqueue = ts_ms(&meta.enqueue_ts);
        assert!(
            (before..=after).contains(&enqueue),
            "enqueue_ts {} hors fenêtre première vue [{before}, {after}] (ts payload repris ?)",
            meta.enqueue_ts
        );
        assert!(
            enqueue > payload_ms + 60_000,
            "enqueue proche du ts payload"
        );
        assert_eq!(meta.queue_depth, 3);
    }

    #[cfg(windows)]
    #[test]
    fn commande_courte_terminee_pas_reassignee() {
        // Anomalie lanes.log prod (déploiement T15) : après finish
        // d'une commande courte, réassignations + skip claim en
        // boucle ~0,4 s jusqu'au garde-fou rebuild 5 s.
        let _timing = timing_guard();
        let dir = tmpdir("no-reassign");
        let (events, control, handle) = spawn_test_loop(&dir, WatcherSetup::Real);
        wait_ready(&events);
        append_command(&dir, "court1", "Write-Output 'court-ok'");
        let got_exit = wait_file(
            &dir.join("results").join("court1.exit"),
            Duration::from_secs(15),
        );
        // Laisser passer la fenêtre du garde-fou rebuild (5 s) :
        // toute réassignation parasite y apparaît.
        std::thread::sleep(Duration::from_secs(6));
        stop_loop(&control, handle);
        assert!(got_exit, "court1.exit absent");
        let log =
            std::fs::read_to_string(dir.join("results").join("lanes.log")).unwrap_or_default();
        let assigns = log.matches("assign court1 ").count();
        let skips = log.matches("skip court1 ").count();
        assert_eq!(assigns, 1, "assignations de court1: {assigns}\n{log}");
        assert_eq!(skips, 0, "skip claim de court1: {skips}\n{log}");
        cleanup(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn meta_ecrit_complet() {
        let dir = tmpdir("meta-complet");
        let (events, control, handle) = spawn_test_loop(&dir, WatcherSetup::Real);
        wait_ready(&events);
        append_command(&dir, "mc1", "Write-Output 'meta-ok'");
        // Ordre garanti (revue 15a0) : dès que le .exit est visible, le
        // .meta complet doit déjà exister.
        let exit_path = dir.join("results").join("mc1.exit");
        let meta_path = dir.join("results").join("mc1.meta");
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut order_ok = false;
        while Instant::now() < deadline {
            if exit_path.exists() {
                order_ok = meta_path.exists();
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(order_ok, ".exit visible avant le .meta (ordre non garanti)");
        let got_meta = meta_path.exists();
        let got_exit = exit_path.exists();
        stop_loop(&control, handle);
        assert!(got_exit, ".exit absent");
        assert!(got_meta, ".meta absent");
        let raw = std::fs::read_to_string(dir.join("results").join("mc1.meta")).unwrap();
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let obj = value.as_object().unwrap();
        // 15a : lane remplie, repo absent hors commande git.
        assert_eq!(obj.len(), 5, "champs .meta inattendus : {raw}");
        assert!(obj.contains_key("enqueue_ts"), "{raw}");
        assert!(obj.contains_key("start_ts"), "{raw}");
        assert!(obj.contains_key("end_ts"), "{raw}");
        assert!(obj.contains_key("queue_depth"), "{raw}");
        assert_eq!(obj["lane"], serde_json::json!(0), "{raw}");
        assert!(!obj.contains_key("repo"), "repo sans git : {raw}");
        let meta = meta_of(&dir, "mc1");
        assert_eq!(meta.queue_depth, 0);
        assert!(
            ts_ms(&meta.end_ts) >= ts_ms(&meta.start_ts)
                && ts_ms(&meta.start_ts) >= ts_ms(&meta.enqueue_ts),
            "ordre temporel incohérent : {meta:?}"
        );
        let exit = std::fs::read_to_string(dir.join("results").join("mc1.exit")).unwrap();
        assert_eq!(exit.trim(), "0");
        let txt = std::fs::read_to_string(dir.join("results").join("mc1.txt")).unwrap();
        assert!(txt.contains("meta-ok"), "sortie: {txt}");
        cleanup(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn meta_profondeur_file() {
        let dir = tmpdir("meta-depth");
        // 3 commandes en attente avant le démarrage : profondeurs 0, 1, 2.
        append_command(&dir, "p1", "Write-Output 'p1'");
        append_command(&dir, "p2", "Write-Output 'p2'");
        append_command(&dir, "p3", "Write-Output 'p3'");
        let (_events, control, handle) = spawn_test_loop(&dir, WatcherSetup::Real);
        let mut metas: Vec<Option<CommandMeta>> = Vec::new();
        for id in ["p1", "p2", "p3"] {
            let got = wait_file(
                &dir.join("results").join(format!("{id}.meta")),
                Duration::from_secs(15),
            );
            metas.push(if got { Some(meta_of(&dir, id)) } else { None });
        }
        stop_loop(&control, handle);
        let depths: Vec<usize> = metas
            .iter()
            .map(|m| m.as_ref().expect(".meta absent").queue_depth)
            .collect();
        assert_eq!(depths, vec![0, 1, 2], "profondeurs à l'enqueue");
        cleanup(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn watcher_en_echec_repli_documente() {
        let _timing = timing_guard();
        let dir = tmpdir("watcher-fail");
        let (events, control, handle) = spawn_test_loop(&dir, WatcherSetup::Failing);
        let noted = wait_note(&events, "repli polling", Duration::from_secs(5));
        append_command(&dir, "fb1", "Write-Output 'repli-ok'");
        let got_exit = wait_file(
            &dir.join("results").join("fb1.exit"),
            Duration::from_secs(10),
        );
        let got_meta = wait_file(
            &dir.join("results").join("fb1.meta"),
            Duration::from_secs(5),
        );
        let meta = if got_meta {
            Some(meta_of(&dir, "fb1"))
        } else {
            None
        };
        stop_loop(&control, handle);
        assert!(noted, "note d'exécuteur du repli absente");
        assert!(got_exit, "repli polling inactif : .exit absent");
        let meta = meta.expect(".meta absent en mode repli");
        // Cadence du repli (2 s), distincte du rattrapage d'entretien.
        let latency = ts_ms(&meta.start_ts) - ts_ms(&meta.enqueue_ts);
        assert!(
            latency <= 2500,
            "prise en charge en repli {latency} ms > 2500 ms (cadence 2 s non respectée)"
        );
        cleanup(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn watcher_erreur_runtime_repli_documente() {
        // Revue 15a0 : une erreur watcher après le setup ne doit pas être
        // avalée — note explicite + bascule en repli polling lent.
        let _timing = timing_guard();
        let dir = tmpdir("watcher-runtime-err");
        let (events, control, handle) = spawn_test_loop(&dir, WatcherSetup::ErroringRuntime);
        let noted = wait_note(&events, "repli polling", Duration::from_secs(5));
        append_command(&dir, "rt1", "Write-Output 'runtime-ok'");
        let got_exit = wait_file(
            &dir.join("results").join("rt1.exit"),
            Duration::from_secs(10),
        );
        let got_meta = wait_file(
            &dir.join("results").join("rt1.meta"),
            Duration::from_secs(5),
        );
        let meta = if got_meta {
            Some(meta_of(&dir, "rt1"))
        } else {
            None
        };
        stop_loop(&control, handle);
        assert!(
            noted,
            "erreur runtime watcher avalée : note de repli absente"
        );
        assert!(got_exit, "repli runtime inactif : .exit absent");
        let meta = meta.expect(".meta absent après erreur runtime");
        let latency = ts_ms(&meta.start_ts) - ts_ms(&meta.enqueue_ts);
        assert!(
            latency <= 2500,
            "prise en charge après erreur runtime {latency} ms > 2500 ms"
        );
        cleanup(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn meta_profondeur_purge_perimes() {
        // Revue 15a0 : un méta périmé (commande terminée ailleurs) ne doit
        // pas gonfler la profondeur de file des commandes suivantes.
        let dir = tmpdir("meta-purge");
        let (events, control, handle) = spawn_test_loop(&dir, WatcherSetup::Real);
        wait_ready(&events);
        let _ = control.send(ExecControl::SetEnabled(false));
        std::thread::sleep(Duration::from_millis(300));
        append_command(&dir, "a1", "Write-Output 'a1'");
        // Laisser l'enqueue de a1 se faire (méta en attente, pas d'exécution).
        std::thread::sleep(Duration::from_millis(800));
        // a1 terminée par un autre exécuteur : son méta devient périmé.
        std::fs::write(dir.join("results").join("a1.exit"), "0").unwrap();
        append_command(&dir, "a2", "Write-Output 'a2'");
        std::thread::sleep(Duration::from_millis(800));
        let _ = control.send(ExecControl::SetEnabled(true));
        let got = wait_file(
            &dir.join("results").join("a2.meta"),
            Duration::from_secs(15),
        );
        let meta = if got { Some(meta_of(&dir, "a2")) } else { None };
        stop_loop(&control, handle);
        let meta = meta.expect("a2.meta absent après 15 s");
        assert_eq!(
            meta.queue_depth, 0,
            "profondeur gonflée par le méta périmé de a1"
        );
        cleanup(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn regression_file_unique() {
        // Phase A : séquentiel strict, codes conservés, claim respecté.
        let dir = tmpdir("regression");
        // Rollback single_queue (15a) : séquentiel strict historique.
        std::fs::write(dir.join("eve-run-lanes.txt"), "single_queue=true\n").unwrap();
        let (events, control, handle) = spawn_test_loop(&dir, WatcherSetup::Real);
        wait_ready(&events);
        // Claim déjà posé (pid vivant) : cl1 doit être sautée, sans .exit.
        std::fs::write(
            dir.join("results").join("cl1.claim"),
            std::process::id().to_string(),
        )
        .unwrap();
        append_command(&dir, "s1", "Start-Sleep -Seconds 2; Write-Output 'un'");
        append_command(&dir, "cl1", "Write-Output 'jamais'");
        append_command(&dir, "s2", "Write-Output 'deux'");
        append_command(&dir, "s3", "cmd /c exit 3");
        let got_s3 = wait_file(
            &dir.join("results").join("s3.meta"),
            Duration::from_secs(20),
        );
        std::thread::sleep(Duration::from_millis(500));
        let cl1_exit = dir.join("results").join("cl1.exit").exists();
        let metas: Vec<Option<CommandMeta>> = ["s1", "s2", "s3"]
            .iter()
            .map(|id| {
                if dir.join("results").join(format!("{id}.meta")).exists() {
                    Some(meta_of(&dir, id))
                } else {
                    None
                }
            })
            .collect();
        // Revue 15a0 : le saut de cl1 (claim) est signalé, pas silencieux.
        let notes = collect_notes(&events, Duration::from_millis(500));
        stop_loop(&control, handle);
        assert!(got_s3, "s3.meta absent : file bloquée");
        assert!(!cl1_exit, "cl1 claimée a produit un .exit");
        assert!(
            notes
                .iter()
                .any(|n| n.contains("cl1") && n.contains("prise en charge (claim)")),
            "saut de cl1 non signalé : {notes:?}"
        );
        let read = |name: &str| std::fs::read_to_string(dir.join("results").join(name)).unwrap();
        assert!(read("s1.txt").contains("un"), "s1: {}", read("s1.txt"));
        assert!(read("s2.txt").contains("deux"), "s2: {}", read("s2.txt"));
        assert_eq!(read("s1.exit").trim(), "0");
        assert_eq!(read("s2.exit").trim(), "0");
        assert_eq!(read("s3.exit").trim(), "3");
        let m1 = metas[0].as_ref().expect("s1.meta absent");
        let m2 = metas[1].as_ref().expect("s2.meta absent");
        let m3 = metas[2].as_ref().expect("s3.meta absent");
        assert!(
            ts_ms(&m2.start_ts) >= ts_ms(&m1.end_ts),
            "s2 démarrée avant la fin de s1 (non séquentiel)"
        );
        assert!(
            ts_ms(&m3.start_ts) >= ts_ms(&m2.end_ts),
            "s3 démarrée avant la fin de s2 (non séquentiel)"
        );
        cleanup(&dir);

        // Phase B : expiration au démarrage inchangée.
        let dir = tmpdir("regression-expire");
        append_command_ts(
            &dir,
            "exp1",
            "Write-Output 'trop-tard'",
            chrono::Utc::now() - chrono::Duration::seconds(660),
        );
        append_command(&dir, "ok1", "Write-Output 'a-temps'");
        let (events, control, handle) = spawn_test_loop(&dir, WatcherSetup::Real);
        let noted = wait_note(&events, "expirée", Duration::from_secs(10));
        let got_ok = wait_file(
            &dir.join("results").join("ok1.exit"),
            Duration::from_secs(10),
        );
        stop_loop(&control, handle);
        assert!(noted, "note d'expiration absente");
        assert!(got_ok, "commande valide bloquée par l'expirée");
        assert!(
            !dir.join("results").join("exp1.exit").exists(),
            "commande expirée exécutée"
        );
        cleanup(&dir);
    }

    // --- Ticket 15a : planificateur multi-voies ---

    fn pline(
        id: &str,
        cmd: &str,
        lane: Option<&str>,
        tags: &[&str],
        cwd: Option<&str>,
    ) -> CommandLine {
        CommandLine {
            id: id.to_string(),
            ts: None,
            cmd: cmd.to_string(),
            cwd: cwd.map(|c| c.to_string()),
            lane: lane.map(|l| l.to_string()),
            tags: tags.iter().map(|t| t.to_string()).collect(),
        }
    }

    fn free_lanes(n: usize) -> Vec<LaneState> {
        (0..n).map(LaneState::free).collect()
    }

    fn pairs(assignments: &[Assignment]) -> Vec<(usize, usize)> {
        assignments
            .iter()
            .map(|a| (a.pending_index, a.lane))
            .collect()
    }

    fn cfg(lanes: usize) -> LaneConfig {
        LaneConfig {
            lanes,
            single_queue: false,
        }
    }

    #[test]
    fn plan_trois_voies_trois_commandes() {
        let pending = vec![
            pline("1", "echo 1", None, &[], None),
            pline("2", "echo 2", None, &[], None),
            pline("3", "echo 3", None, &[], None),
        ];
        let a = plan(&pending, &free_lanes(3), 10.0, &cfg(3));
        assert_eq!(pairs(&a), vec![(0, 0), (1, 1), (2, 2)]);
    }

    #[test]
    fn plan_plafond_voies() {
        let pending: Vec<_> = (0..5)
            .map(|i| pline(&i.to_string(), "echo", None, &[], None))
            .collect();
        let a = plan(&pending, &free_lanes(3), 10.0, &cfg(3));
        assert_eq!(a.len(), 3);
        // Tour suivant : une voie libérée, les restantes partent FIFO.
        let mut lanes = free_lanes(3);
        lanes[0].running = Some(pending[0].clone());
        lanes[1].running = Some(pending[1].clone());
        let rest = &pending[3..];
        let a2 = plan(rest, &lanes, 10.0, &cfg(3));
        assert_eq!(pairs(&a2), vec![(0, 2)]);
    }

    #[test]
    fn plan_fifo_parmi_eligibles() {
        let pending = vec![
            pline("a", "echo a", None, &[], None),
            pline("b", "echo b", None, &[], None),
        ];
        let mut lanes = free_lanes(3);
        lanes[0].running = Some(pline("x", "sleep", None, &[], None));
        lanes[2].running = Some(pline("y", "sleep", None, &[], None));
        let a = plan(&pending, &lanes, 10.0, &cfg(3));
        assert_eq!(pairs(&a), vec![(0, 1)], "la plus ancienne éligible d'abord");
    }

    #[test]
    fn plan_mutex_git_meme_repo() {
        let pending = vec![
            pline("a2", "git status", None, &["git:A"], None),
            pline("b1", "git status", None, &["git:B"], None),
        ];
        let mut lanes = free_lanes(3);
        lanes[0].running = Some(pline("a1", "git merge", None, &["git:A"], None));
        let a = plan(&pending, &lanes, 10.0, &cfg(3));
        assert_eq!(pairs(&a), vec![(1, 1)], "git:A bloqué, git:B éligible");
    }

    #[test]
    fn plan_mutex_git_libere_a_la_fin() {
        let pending = vec![pline("a2", "git status", None, &["git:A"], None)];
        let a = plan(&pending, &free_lanes(3), 10.0, &cfg(3));
        assert_eq!(a.len(), 1, "mutex libre après la fin du git:A précédent");
    }

    #[test]
    fn plan_git_non_tague_serialise_cwd() {
        let cwd_a = r"C:\DEV\RepoA";
        let cwd_b = r"C:\DEV\RepoB";
        let mut lanes = free_lanes(3);
        lanes[0].running = Some(pline("g1", "git status", None, &[], Some(cwd_a)));
        let pending = vec![
            pline("g2", "git push", None, &[], Some(cwd_a)),
            pline("g3", "git push", None, &[], Some(cwd_b)),
        ];
        let a = plan(&pending, &lanes, 10.0, &cfg(3));
        assert_eq!(
            pairs(&a),
            vec![(1, 1)],
            "même cwd sérialisé, autre repo parallèle"
        );
    }

    #[test]
    fn plan_mutex_git_croise_tague_non_tague() {
        // Repo réel temporaire : racine .git + sous-dossier.
        let root = std::env::temp_dir().join(format!("eve-cross-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let tag = format!(
            "git:{}",
            root.file_name().unwrap().to_string_lossy().to_uppercase()
        );
        let root_s = root.to_string_lossy().to_string();
        let sub_s = root.join("sub").to_string_lossy().to_string();
        // Tagué en cours -> non tagué cwd=racine et cwd=sous-dossier
        // sérialisés ; autre repo éligible.
        let mut lanes = free_lanes(3);
        lanes[0].running = Some(pline("t1", "git merge", None, &[&tag], None));
        let pending = vec![
            pline("u1", "git status", None, &[], Some(&root_s)),
            pline("u2", "git status", None, &[], Some(&sub_s)),
            pline("u3", "git status", None, &["git:Autre"], None),
        ];
        let a = plan(&pending, &lanes, 10.0, &cfg(3));
        // Sens inverse : non tagué en cours (sous-dossier), tagué en attente.
        let mut lanes2 = free_lanes(3);
        lanes2[0].running = Some(pline("u0", "git merge", None, &[], Some(&sub_s)));
        let pending2 = vec![
            pline("t2", "git status", None, &[&tag.to_lowercase()], None),
            pline("t3", "git status", None, &["git:Autre"], None),
        ];
        let a2 = plan(&pending2, &lanes2, 10.0, &cfg(3));
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(pairs(&a), vec![(2, 1)], "croisé tagué/non-tagué: {a:?}");
        assert_eq!(pairs(&a2), vec![(1, 1)], "croisé inverse: {a2:?}");
        // Git sans cible (mutex global) bloque tout git, pas les non-git.
        let mut lanes3 = free_lanes(3);
        lanes3[0].running = Some(pline("g0", "git status", None, &[], None));
        let pending3 = vec![
            pline("g1", "git status", None, &["git:Eve"], None),
            pline("n1", "echo ok", None, &[], None),
        ];
        let a3 = plan(&pending3, &lanes3, 10.0, &cfg(3));
        assert_eq!(pairs(&a3), vec![(1, 1)], "mutex global: {a3:?}");
    }

    #[test]
    fn plan_gh_mutex() {
        let mut lanes = free_lanes(3);
        lanes[0].running = Some(pline("h1", "gh pr list", None, &[], None));
        let pending = vec![
            pline(
                "h2",
                "& 'C:\\Users\\Public\\gh\\bin\\gh.exe' pr merge 1",
                None,
                &[],
                None,
            ),
            pline("n1", "echo ok", None, &[], None),
        ];
        let a = plan(&pending, &lanes, 10.0, &cfg(3));
        assert_eq!(
            pairs(&a),
            vec![(1, 1)],
            "gh bloqué partout, non-gh éligible"
        );
    }

    #[test]
    fn plan_rollback_file_unique() {
        let pending = vec![
            pline("1", "echo 1", None, &[], None),
            pline("2", "echo 2", None, &[], None),
            pline("3", "echo 3", None, &[], None),
        ];
        let rollback = LaneConfig {
            lanes: 3,
            single_queue: true,
        };
        let a = plan(&pending, &free_lanes(3), 10.0, &rollback);
        assert_eq!(pairs(&a), vec![(0, 0)], "FIFO strict : une assignation");
        // En cours : rien d'autre ne part, même sur voie libre.
        let mut lanes = free_lanes(3);
        lanes[0].running = Some(pending[0].clone());
        let a2 = plan(&pending[1..], &lanes, 10.0, &rollback);
        assert!(a2.is_empty());
        // Tête inéligible (heavy + CPU) : pas de dépassement en rollback.
        let heavy_head = vec![
            pline("h", "cargo test", None, &["heavy"], None),
            pline("l", "echo", None, &[], None),
        ];
        assert!(plan(&heavy_head, &free_lanes(3), 90.0, &rollback).is_empty());
    }

    #[test]
    fn plan_cpu_differe_heavy() {
        let pending = vec![
            pline("h", "cargo test", None, &["heavy"], None),
            pline("l", "echo", None, &[], None),
        ];
        let a = plan(&pending, &free_lanes(3), 90.0, &cfg(3));
        assert_eq!(pairs(&a), vec![(1, 0)], "heavy différée, légère assignée");
        let a2 = plan(&pending, &free_lanes(3), 50.0, &cfg(3));
        assert_eq!(a2.len(), 2, "CPU 50 % : heavy assignée");
        let a3 = plan(&pending, &free_lanes(3), 85.0, &cfg(3));
        assert_eq!(pairs(&a3), vec![(1, 0)], "seuil inclusif >= 85 %");
    }

    #[test]
    fn plan_cpu_ne_tue_jamais() {
        let mut lanes = free_lanes(3);
        lanes[0].running = Some(pline("h", "cargo test", None, &["heavy"], None));
        let pending = vec![pline("l", "echo", None, &[], None)];
        let a = plan(&pending, &lanes, 99.0, &cfg(3));
        assert_eq!(
            pairs(&a),
            vec![(0, 1)],
            "le plan ne contient que des lancements"
        );
    }

    #[test]
    fn plan_affinite_lane() {
        let mut lanes = free_lanes(3);
        lanes[1].worker = Some("W1".to_string());
        let pending = vec![
            pline("w1a", "echo a", Some("W1"), &[], None),
            pline("w1b", "echo b", Some("W1"), &[], None),
            pline("x", "echo x", None, &[], None),
        ];
        let a = plan(&pending, &lanes, 10.0, &cfg(3));
        // W1 seulement sur sa voie (1), ordre intra-worker : w1b attend.
        assert!(
            a.iter().any(|x| x.pending_index == 0 && x.lane == 1),
            "{a:?}"
        );
        assert!(!a.iter().any(|x| x.pending_index == 1), "{a:?}");
        // Voie de W1 occupée : W1 attend, les autres partent.
        lanes[1].running = Some(pline("w1a", "sleep", Some("W1"), &[], None));
        let a2 = plan(&pending[1..], &lanes, 10.0, &cfg(3));
        assert_eq!(pairs(&a2), vec![(1, 0)]);
    }

    #[test]
    fn plan_sans_lane_premiere_libre() {
        let mut lanes = free_lanes(3);
        lanes[0].running = Some(pline("x", "sleep", None, &[], None));
        let pending = vec![pline("a", "echo", None, &[], None)];
        assert_eq!(pairs(&plan(&pending, &lanes, 10.0, &cfg(3))), vec![(0, 1)]);
        // Voie 0 préférée aux net quand il y a contention, sans famine :
        // net en attente + une seule autre voie libre -> le non-net ne
        // prend pas la voie 0 si le net peut y partir.
        let pending2 = vec![
            pline("build", "cargo build", None, &[], None),
            pline("merge", "gh pr merge 1", None, &["net"], None),
        ];
        let a = plan(&pending2, &free_lanes(3), 10.0, &cfg(3));
        assert!(
            a.iter().any(|x| x.pending_index == 1 && x.lane == 0),
            "{a:?}"
        );
    }

    #[test]
    fn plan_pas_de_famine() {
        let mut lanes = free_lanes(3);
        lanes[0].running = Some(pline("a1", "git merge", None, &["git:A"], None));
        let pending = vec![
            pline("a2", "git status", None, &["git:A"], None),
            pline("b", "echo b", None, &[], None),
            pline("c", "echo c", None, &[], None),
        ];
        let a = plan(&pending, &lanes, 10.0, &cfg(3));
        assert_eq!(
            pairs(&a),
            vec![(1, 1), (2, 2)],
            "inéligible en tête ne bloque pas"
        );
    }

    #[test]
    fn plan_voies_bornees() {
        assert_eq!(cfg(0).effective_lanes(), 1);
        assert_eq!(cfg(99).effective_lanes(), 8);
        assert_eq!(cfg(3).effective_lanes(), 3);
        assert_eq!(
            LaneConfig {
                lanes: 8,
                single_queue: true
            }
            .effective_lanes(),
            1
        );
        let pending: Vec<_> = (0..10)
            .map(|i| pline(&i.to_string(), "echo", None, &[], None))
            .collect();
        assert_eq!(plan(&pending, &free_lanes(8), 10.0, &cfg(99)).len(), 8);
        assert_eq!(plan(&pending, &free_lanes(8), 10.0, &cfg(0)).len(), 1);
    }

    #[test]
    fn plan_config_reduite_drain() {
        // lanes 3 -> 1 pendant que la voie 2 tourne (worker W1) :
        // aucun refill, plafond effectif respecté en drain.
        let mut lanes = free_lanes(3);
        lanes[2].worker = Some("W1".to_string());
        lanes[2].running = Some(pline("w1a", "sleep", Some("W1"), &[], None));
        let pending = vec![
            pline("a", "echo a", None, &[], None),
            pline("w1b", "echo b", Some("W1"), &[], None),
        ];
        assert!(
            plan(&pending, &lanes, 10.0, &cfg(1)).is_empty(),
            "lanes=1 en drain : pas de refill"
        );
        // lanes=2, voies 0 et 2 occupées : capacité pleine, voie 1 libre
        // mais aucun lancement au-delà du plafond effectif.
        lanes[0].running = Some(pline("x", "sleep", None, &[], None));
        assert!(
            plan(&pending, &lanes, 10.0, &cfg(2)).is_empty(),
            "plafond effectif en drain"
        );
        // lanes=2, seule la voie 2 (W1) occupée : pas de parallélisme
        // même worker, une autre commande remplit la capacité restante.
        lanes[0].running = None;
        let a = plan(&pending, &lanes, 10.0, &cfg(2));
        assert_eq!(
            pairs(&a),
            vec![(0, 0)],
            "W1 pas en parallèle de lui-même: {a:?}"
        );
    }

    #[test]
    fn plan_lanes1_fifo_strict() {
        // lanes=1 seul (sans single_queue) = FIFO strict tête-de-file.
        let pending = vec![
            pline("h", "cargo test", None, &["heavy"], None),
            pline("l", "echo", None, &[], None),
        ];
        assert!(
            plan(&pending, &free_lanes(3), 90.0, &cfg(1)).is_empty(),
            "tête heavy différée bloque la file en lanes=1"
        );
        assert_eq!(
            pairs(&plan(&pending, &free_lanes(3), 10.0, &cfg(1))),
            vec![(0, 0)],
            "une seule assignation, tête de file"
        );
        let mut lanes = free_lanes(3);
        lanes[2].running = Some(pline("x", "sleep", None, &[], None));
        assert!(
            plan(&pending, &lanes, 10.0, &cfg(1)).is_empty(),
            "une commande en cours (voie 2) bloque lanes=1"
        );
    }

    #[test]
    fn plan_cpu_inconnu_differe_heavy() {
        // Mesure CPU impossible après amorçage : fail-safe, heavy différée,
        // légère assignée (pas de fail-open silencieux).
        let pending = vec![
            pline("h", "cargo test", None, &["heavy"], None),
            pline("l", "echo", None, &[], None),
        ];
        let a = plan_with_cpu(&pending, &free_lanes(3), None, &cfg(3));
        assert_eq!(pairs(&a), vec![(1, 0)], "heavy différée si CPU inconnu");
    }

    #[cfg(windows)]
    #[test]
    fn launch_lane_conserve_affinite_sans_lane() {
        // Une commande sans lane ne doit pas effacer l'affinité worker
        // de la voie (revue Ponytail executor.rs:1854).
        let dir = tmpdir("affinite-launch");
        let results = dir.join("results");
        std::fs::create_dir_all(&results).unwrap();
        let (msg_tx, msg_rx) = std::sync::mpsc::sync_channel::<LoopMsg>(64);
        let (event_tx, _event_rx) = std::sync::mpsc::channel::<ExecEvent>();
        let ctx = eframe::egui::Context::default();
        let mut metas: HashMap<String, CommandMeta> = HashMap::new();
        let mut slot = LaneSlot::new(1);
        slot.state.worker = Some("W1".to_string());
        launch_lane(
            &dir,
            &results,
            &mut slot,
            pline("aff1", "Write-Output 'ok'", None, &[], None),
            &mut metas,
            &msg_tx,
            &event_tx,
            &ctx,
        );
        assert_eq!(
            slot.state.worker.as_deref(),
            Some("W1"),
            "affinité effacée par une commande sans lane"
        );
        let _ = msg_rx.recv_timeout(Duration::from_secs(15));
        if let Some(h) = slot.handle.take() {
            let _ = h.join();
        }
        cleanup(&dir);
    }

    #[test]
    fn config_voies_parse_rollback() {
        assert_eq!(parse_lane_config(""), LaneConfig::default());
        assert_eq!(parse_lane_config("lanes=5\n"), cfg(5));
        assert_eq!(
            parse_lane_config("# rollback\nsingle_queue=true\n"),
            LaneConfig {
                lanes: 3,
                single_queue: true
            }
        );
        assert_eq!(
            parse_lane_config("lanes = 1\nsingle_queue = false\ninconnu=x\n"),
            cfg(1)
        );
        // Valeurs invalides ignorées, défaut conservé.
        assert_eq!(parse_lane_config("lanes=abc\n"), LaneConfig::default());
        assert_eq!(parse_lane_config("lanes=0\n").effective_lanes(), 1);
    }

    #[test]
    fn config_bom_borne_absent_illisible_cache() {
        // BOM UTF-8 toléré, synonymes booléens réduits à true/false.
        assert_eq!(parse_lane_config("\u{feff}lanes=5\n"), cfg(5));
        assert!(!parse_lane_config("single_queue=yes\n").single_queue);
        assert!(!parse_lane_config("single_queue=1\n").single_queue);
        assert!(parse_lane_config("single_queue=TRUE\n").single_queue);

        let dir = tmpdir("config-cache");
        let mut cache = LaneConfigCache::default();
        // Absent : défaut, pas d'erreur.
        let (config, error) = cache.refresh(&dir);
        assert_eq!(config, LaneConfig::default());
        assert_eq!(error, None);
        // Rollback posé puis fichier illisible (dossier à la place) :
        // erreur signalée, dernière config conservée (jamais rollback
        // silencieusement inactif).
        let path = dir.join("eve-run-lanes.txt");
        std::fs::write(&path, "single_queue=true\n").unwrap();
        let (config, error) = cache.refresh(&dir);
        assert!(config.single_queue && error.is_none());
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        let (config, error) = cache.refresh(&dir);
        assert!(config.single_queue, "rollback perdu sur config illisible");
        assert!(error.is_some(), "illisible non distingué de l'absence");
        std::fs::remove_dir(&path).unwrap();
        // Borne taille ~64 Kio : refusée, config conservée.
        std::fs::write(&path, "x".repeat(70_000)).unwrap();
        let (config, error) = cache.refresh(&dir);
        assert!(config.single_queue && error.is_some(), "borne taille");
        // Cache sur stamp : même taille + même mtime = pas de relecture.
        std::fs::write(&path, "lanes=2\n").unwrap();
        let (config, _) = cache.refresh(&dir);
        assert_eq!(config.lanes, 2);
        let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::write(&path, "lanes=5\n").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        let (config, _) = cache.refresh(&dir);
        assert_eq!(config.lanes, 2, "cache stamp non respecté");
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(mtime + Duration::from_secs(2))
            .unwrap();
        let (config, _) = cache.refresh(&dir);
        assert_eq!(config.lanes, 5, "stamp changé non relu");
        cleanup(&dir);
    }

    #[test]
    fn lanes_log_rotation_et_erreur_io() {
        let dir = tmpdir("lanes-log");
        let results = dir.join("results");
        std::fs::create_dir_all(&results).unwrap();
        std::fs::write(results.join("lanes.log"), "x".repeat(1_100_000)).unwrap();
        assert!(append_lanes_log(&results, "assign test1 lane=0"));
        let rotated = std::fs::metadata(results.join("lanes.log.1")).unwrap();
        assert!(rotated.len() >= 1_048_576, "rotation 1 Mio absente");
        let current = std::fs::read_to_string(results.join("lanes.log")).unwrap();
        assert!(current.contains("assign test1"), "{current}");
        assert!(current.len() < 4096);
        // Erreur IO signalée par le retour (dossier résultats = fichier).
        let not_dir = dir.join("fichier");
        std::fs::write(&not_dir, "x").unwrap();
        assert!(!append_lanes_log(&not_dir, "assign test2"));
        cleanup(&dir);
    }

    #[test]
    fn lecture_append_partiel_utf8_et_transitoire() {
        // Ronde 2 : une ligne coupée en plein caractère UTF-8 (append
        // en cours) ne fait pas échouer la lecture des lignes
        // complètes ; une lecture impossible rend None (l'appelant
        // conserve le dernier état, caches et pending intacts).
        let dir = tmpdir("lecture-partielle");
        let file = dir.join("commands.jsonl");
        let mut bytes =
            b"{\"id\":\"a1\",\"cmd\":\"echo ok\"}\n{\"id\":\"a2\",\"cmd\":\"echo caf".to_vec();
        bytes.push(0xC3); // premier octet de é, second pas encore écrit
        std::fs::write(&file, &bytes).unwrap();
        assert_eq!(
            read_complete_lines(&file),
            ReadLines::Lines(vec![r#"{"id":"a1","cmd":"echo ok"}"#.to_string()]),
            "ligne complète conservée malgré la queue UTF-8 coupée"
        );
        // UTF-8 invalide avant un retour ligne : corruption permanente
        // distinguée du transitoire (ronde 3, gel signalé une fois).
        std::fs::write(&file, [0xFF, b'\n']).unwrap();
        assert_eq!(
            read_complete_lines(&file),
            ReadLines::InvalidUtf8 {
                offset: 0,
                complete_len: 2
            }
        );
        // Fichier absent / illisible transitoire : Transient, pas vide.
        assert_eq!(
            read_complete_lines(&dir.join("absent.jsonl")),
            ReadLines::Transient
        );
        assert_eq!(read_complete_lines(&dir), ReadLines::Transient);
        // Fichier vide ou sans ligne complète : Lines(vide), distinct.
        std::fs::write(&file, "").unwrap();
        assert_eq!(read_complete_lines(&file), ReadLines::Lines(Vec::new()));
        std::fs::write(&file, "{\"id\":\"a3\"").unwrap();
        assert_eq!(read_complete_lines(&file), ReadLines::Lines(Vec::new()));
        cleanup(&dir);
    }

    #[test]
    fn utf8_invalide_signale_une_fois_puis_resolu() {
        // Ronde 3 : même corruption = un seul diagnostic ; corruption
        // différente ou retour après résolution = nouveau diagnostic.
        let mut alerter = InvalidUtf8Alerter::default();
        assert!(alerter.note(0, 2));
        assert!(!alerter.note(0, 2), "répétition silencieuse attendue");
        assert!(alerter.note(5, 9), "autre corruption non signalée");
        assert!(alerter.resolved());
        assert!(!alerter.resolved());
        assert!(alerter.note(5, 9), "retour après résolution non signalé");
    }

    #[cfg(windows)]
    #[test]
    fn gel_append_utf8_invalide_note_log_puis_reprise() {
        // Ronde 3 : UTF-8 invalide permanent avant \n = note UI +
        // lanes.log une fois (pas de retry silencieux éternel), file
        // gelée ; correction du fichier = reprise signalée et la
        // commande part.
        let _timing = timing_guard();
        let dir = tmpdir("gel-utf8");
        std::fs::write(dir.join("commands.jsonl"), [0xFF, b'\n']).unwrap();
        let (events, control, handle) = spawn_test_loop(&dir, WatcherSetup::Real);
        assert!(
            wait_note(&events, "UTF-8 invalide", Duration::from_secs(10)),
            "gel UTF-8 non signalé à l'UI"
        );
        let extra = collect_notes(&events, Duration::from_millis(1200));
        assert_eq!(
            extra
                .iter()
                .filter(|n| n.contains("UTF-8 invalide"))
                .count(),
            0,
            "diagnostic répété en boucle : {extra:?}"
        );
        let log =
            std::fs::read_to_string(dir.join("results").join("lanes.log")).unwrap_or_default();
        assert_eq!(
            log.matches("commands-utf8-invalide").count(),
            1,
            "lanes.log: {log}"
        );
        // Correction : fichier valide, la commande est prise en charge.
        std::fs::write(dir.join("commands.jsonl"), "").unwrap();
        append_command(&dir, "gel1", "Write-Output 'degel-ok'");
        let done = wait_file(
            &dir.join("results").join("gel1.exit"),
            Duration::from_secs(10),
        );
        let notes = collect_notes(&events, Duration::from_millis(500));
        stop_loop(&control, handle);
        assert!(done, "commande toujours gelée après correction");
        assert!(
            notes.iter().any(|n| n.contains("résolu")),
            "reprise non signalée : {notes:?}"
        );
        cleanup(&dir);
    }

    #[test]
    fn logged_waits_purges_expires_disparus() {
        // Ronde 2 : les attentes journalisées des différés expirés ou
        // disparus sont purgées (pas de croissance ni de suppression
        // d'une future journalisation du même id).
        let mut logged: HashSet<(String, String)> = [
            ("p1".to_string(), "cpu".to_string()),
            ("exp1".to_string(), "cpu".to_string()),
            ("gone1".to_string(), "mutex".to_string()),
            ("run1".to_string(), "mutex".to_string()),
        ]
        .into_iter()
        .collect();
        let alive: HashSet<String> = ["p1".to_string(), "run1".to_string()].into_iter().collect();
        retain_logged_waits(&mut logged, &alive);
        assert_eq!(logged.len(), 2);
        assert!(logged.iter().all(|(id, _)| alive.contains(id)));
    }

    #[test]
    fn rotation_lanes_log_echec_signale_source_intacte() {
        // Ronde 2 : échec remove/rename de rotation = erreur remontée
        // (signalée une fois par l'appelant), source jamais perdue.
        let dir = tmpdir("rotation-echec");
        let results = dir.join("results");
        std::fs::create_dir_all(results.join("lanes.log.1")).unwrap();
        std::fs::write(results.join("lanes.log"), "x".repeat(1_100_000)).unwrap();
        let err = rotate_lanes_log(&results.join("lanes.log"), &results.join("lanes.log.1"));
        assert!(err.is_err(), "rotation vers un dossier doit échouer");
        assert!(
            std::fs::metadata(results.join("lanes.log")).unwrap().len() >= 1_048_576,
            "source perdue après échec de rotation"
        );
        // L'append continue malgré l'échec de rotation.
        assert!(append_lanes_log(&results, "assign apres-echec-rotation"));
        cleanup(&dir);
    }

    #[test]
    fn reparse_complet_purge_ids_terminaux_expires() {
        // Ronde 2 : rotation/reparse complet sans les anciens ids =
        // caches terminal/expiré purgés ; un id réutilisé dans le
        // nouveau fichier n'est pas supprimé par l'ancien cache.
        let dir = tmpdir("reparse-purge");
        let results = dir.join("results");
        std::fs::write(results.join("done1.exit"), "0").unwrap();
        let now_ts = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let old_ts = (chrono::Utc::now() - chrono::Duration::seconds(660))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let lines = vec![
            format!(r#"{{"id":"done1","ts":"{now_ts}","cmd":"echo done"}}"#),
            format!(r#"{{"id":"exp1","ts":"{old_ts}","cmd":"echo tard"}}"#),
        ];
        let mut rebuilder = QueueRebuilder::default();
        rebuilder.set_lines(&lines, None);
        let first = rebuilder.rebuild(&results, chrono::Utc::now(), false);
        assert!(first.pending.is_empty());
        assert_eq!(first.expired, vec!["exp1".to_string()]);
        // Rotation : nouveau fichier sans ces ids, .exit retiré.
        std::fs::remove_file(results.join("done1.exit")).unwrap();
        rebuilder.set_lines(&[], None);
        let _ = rebuilder.rebuild(&results, chrono::Utc::now(), false);
        // Ids réutilisés avec ts frais : pending, pas filtrés par cache.
        let lines2 = vec![
            format!(r#"{{"id":"done1","ts":"{now_ts}","cmd":"echo nouveau"}}"#),
            format!(r#"{{"id":"exp1","ts":"{now_ts}","cmd":"echo nouveau2"}}"#),
        ];
        rebuilder.set_lines(&lines2, None);
        let third = rebuilder.rebuild(&results, chrono::Utc::now(), false);
        let ids: Vec<&str> = third.pending.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["done1", "exp1"], "caches non purgés au reparse");
        cleanup(&dir);
    }

    #[test]
    fn rebuild_incremental_cache_terminal_delta() {
        let dir = tmpdir("rebuild-cache");
        let results = dir.join("results");
        std::fs::write(results.join("done1.exit"), "0").unwrap();
        let now_ts = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let old_ts = (chrono::Utc::now() - chrono::Duration::seconds(660))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let mut lines = vec![
            format!(r#"{{"id":"done1","ts":"{now_ts}","cmd":"echo done"}}"#),
            format!(r#"{{"id":"exp1","ts":"{old_ts}","cmd":"echo tard"}}"#),
            "pas du json".to_string(),
            format!(r#"{{"id":"p1","ts":"{now_ts}","cmd":"echo p1"}}"#),
        ];
        let mut rebuilder = QueueRebuilder::default();
        rebuilder.set_lines(&lines, None);
        let first = rebuilder.rebuild(&results, chrono::Utc::now(), false);
        assert_eq!(first.pending.len(), 1);
        assert_eq!(first.expired, vec!["exp1".to_string()]);
        assert_eq!(first.invalid.len(), 1);
        // Deuxième rebuild sans changement : deltas vides (pas de re-note),
        // terminal toujours exclu même si le .exit disparaît (cache).
        std::fs::remove_file(results.join("done1.exit")).unwrap();
        let second = rebuilder.rebuild(&results, chrono::Utc::now(), false);
        assert_eq!(second.pending.len(), 1, "done1 rejouée depuis le cache");
        assert!(second.expired.is_empty() && second.invalid.is_empty());
        // Append incrémental : seules les nouvelles lignes sont parsées,
        // l'invalide ajoutée est signalée, l'ancienne non répétée.
        lines.push(format!(r#"{{"id":"p2","ts":"{now_ts}","cmd":"echo p2"}}"#));
        lines.push("encore pas du json".to_string());
        rebuilder.set_lines(&lines, Some(4));
        let third = rebuilder.rebuild(&results, chrono::Utc::now(), false);
        let ids: Vec<&str> = third.pending.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["p1", "p2"]);
        assert_eq!(third.invalid.len(), 1);
        assert_eq!(third.invalid[0].0, 5);
        cleanup(&dir);
    }

    #[test]
    fn cpu_pct_depuis_echantillons() {
        // idle/kernel/user en unités 100 ns ; kernel inclut idle.
        let prev = (100u64, 200u64, 100u64);
        let cur = (150u64, 300u64, 200u64);
        // total = (300-200)+(200-100)=200, idle=50 -> 75 % occupé.
        assert!((cpu_pct_from_samples(prev, cur).unwrap() - 75.0).abs() < 0.01);
        // Aucun temps écoulé mesurable : inconnu, jamais 0.0 caché.
        assert_eq!(cpu_pct_from_samples(cur, cur), None);
    }

    #[test]
    fn snapshot_cpu_inconnu_option_pas_zero() {
        // Ronde 3 : CPU inconnu représenté comme inconnu (None),
        // jamais 0 — 15c affichera honnêtement ; 0 mesuré reste 0.
        let slots = vec![LaneSlot::new(0)];
        let config = LaneConfig::default();
        let unknown = lanes_snapshot(&slots, &config, 0, None, Vec::new());
        assert_eq!(unknown.cpu_pct, None);
        let measured = lanes_snapshot(&slots, &config, 0, Some(42.0), Vec::new());
        assert_eq!(measured.cpu_pct, Some(40));
        let zero = lanes_snapshot(&slots, &config, 0, Some(0.0), Vec::new());
        assert_eq!(zero.cpu_pct, Some(0));
        assert_ne!(unknown, zero);
    }

    #[test]
    fn cpu_meter_fail_safe_amorcage_et_echec() {
        // Ronde 2 : premier GetSystemTimes en échec ou amorçage sans
        // mesure réelle = CPU inconnu (heavy différée), jamais 0.0.
        let t0 = Instant::now();
        let mut meter = CpuMeter::default();
        assert_eq!(meter.update(None, t0), None, "échec premier");
        // Amorçage réessayé au tour suivant : premier échantillon réel,
        // toujours pas de mesure (un seul point).
        assert_eq!(meter.update(Some((100, 200, 100)), t0), None);
        // Relecture immédiate (< 250 ms) : inconnu, pas le 0.0 d'amorçage.
        assert_eq!(
            meter.update(Some((110, 220, 110)), t0 + Duration::from_millis(50)),
            None
        );
        // Après la fenêtre : mesure réelle 75 %.
        let pct = meter
            .update(Some((150, 300, 200)), t0 + Duration::from_millis(300))
            .expect("mesure réelle après amorçage");
        assert!((pct - 75.0).abs() < 0.01, "{pct}");
        // Cache 250 ms : même valeur réelle, pas un recalcul.
        assert_eq!(
            meter.update(Some((999, 999, 999)), t0 + Duration::from_millis(400)),
            Some(pct)
        );
        // Échec transitoire après mesure : inconnu (fail-safe), puis
        // reprise sur l'échantillon suivant sans repasser par 0.0.
        assert_eq!(meter.update(None, t0 + Duration::from_millis(600)), None);
        let pct2 = meter
            .update(Some((200, 400, 300)), t0 + Duration::from_millis(700))
            .expect("reprise après échec transitoire");
        assert!((pct2 - 75.0).abs() < 0.01, "{pct2}");
    }

    fn append_full(dir: &Path, id: &str, cmd: &str, lane: Option<&str>, tags: &[&str]) {
        let mut obj = serde_json::json!({
            "id": id,
            "ts": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            "cmd": cmd,
        });
        if let Some(l) = lane {
            obj["lane"] = serde_json::json!(l);
        }
        if !tags.is_empty() {
            obj["tags"] = serde_json::json!(tags);
        }
        append_json_line(dir, &obj);
    }

    #[cfg(windows)]
    #[test]
    fn voies_paralleles_reelles() {
        let _timing = timing_guard();
        let dir = tmpdir("voies-paralleles");
        let (events, control, handle) = spawn_test_loop(&dir, WatcherSetup::Real);
        wait_ready(&events);
        let started = Instant::now();
        for id in ["v1", "v2", "v3"] {
            append_full(
                &dir,
                id,
                "Start-Sleep -Seconds 2; Write-Output 'ok'",
                None,
                &[],
            );
        }
        let mut all = true;
        for id in ["v1", "v2", "v3"] {
            all &= wait_file(
                &dir.join("results").join(format!("{id}.exit")),
                Duration::from_secs(15),
            );
        }
        let elapsed = started.elapsed();
        let metas: Vec<Option<CommandMeta>> = ["v1", "v2", "v3"]
            .iter()
            .map(|id| {
                if dir.join("results").join(format!("{id}.meta")).exists() {
                    Some(meta_of(&dir, id))
                } else {
                    None
                }
            })
            .collect();
        let log =
            std::fs::read_to_string(dir.join("results").join("lanes.log")).unwrap_or_default();
        stop_loop(&control, handle);
        assert!(all, "exits absents");
        // Preuve de parallélisme insensible à la lenteur du runner CI :
        // les intervalles [start_ts, end_ts] des .meta se chevauchent
        // (en séquentiel, chaque start serait >= au end précédent), et
        // le total reste sous le plancher séquentiel (3 x 2 s de sleep,
        // hors spawns PowerShell). L'ancien seuil de 4 s supposait un
        // runner rapide : la CI a mesuré 5,18 s en parallèle réel.
        let mut intervals: Vec<(i64, i64)> = metas
            .iter()
            .map(|m| {
                let m = m.as_ref().expect(".meta absent");
                (ts_ms(&m.start_ts), ts_ms(&m.end_ts))
            })
            .collect();
        intervals.sort_unstable();
        for pair in intervals.windows(2) {
            assert!(
                pair[1].0 < pair[0].1,
                "intervalles disjoints (séquentiel ?) : {intervals:?}"
            );
        }
        assert!(
            elapsed < Duration::from_secs(6),
            "3x sleep 2 s en {elapsed:?} : pas parallèle (plancher séquentiel 6 s + spawns)"
        );
        let mut lanes_seen: Vec<usize> = metas
            .iter()
            .map(|m| {
                m.as_ref()
                    .expect(".meta absent")
                    .lane
                    .expect("lane absente du .meta")
            })
            .collect();
        lanes_seen.sort_unstable();
        assert_eq!(lanes_seen, vec![0, 1, 2], "une voie par commande");
        for id in ["v1", "v2", "v3"] {
            let exit =
                std::fs::read_to_string(dir.join("results").join(format!("{id}.exit"))).unwrap();
            assert_eq!(exit.trim(), "0");
            assert!(log.contains(&format!("assign {id}")), "lanes.log: {log}");
        }
        cleanup(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn arret_par_voie() {
        let _timing = timing_guard();
        let dir = tmpdir("arret-voie");
        let (events, control, handle) = spawn_test_loop(&dir, WatcherSetup::Real);
        wait_ready(&events);
        append_full(
            &dir,
            "court",
            "Start-Sleep -Seconds 2; Write-Output 'court-ok'",
            None,
            &[],
        );
        assert!(wait_file(
            &dir.join("results").join("court.claim"),
            Duration::from_secs(10)
        ));
        append_full(&dir, "long", "Start-Sleep -Seconds 30", None, &[]);
        assert!(wait_file(
            &dir.join("results").join("long.claim"),
            Duration::from_secs(10)
        ));
        // court = voie 0 (première libre), long = voie 1.
        let _ = control.send(ExecControl::StopLane(1));
        let got_long = wait_file(
            &dir.join("results").join("long.exit"),
            Duration::from_secs(15),
        );
        let got_court = wait_file(
            &dir.join("results").join("court.exit"),
            Duration::from_secs(15),
        );
        stop_loop(&control, handle);
        assert!(got_long && got_court, "exits absents");
        let long_exit = std::fs::read_to_string(dir.join("results").join("long.exit")).unwrap();
        let court_exit = std::fs::read_to_string(dir.join("results").join("court.exit")).unwrap();
        assert_eq!(long_exit.trim(), "130", "voie arrêtée");
        assert_eq!(court_exit.trim(), "0", "autre voie intacte");
        assert_eq!(meta_of(&dir, "long").lane, Some(1));
        assert_eq!(meta_of(&dir, "court").lane, Some(0));
        cleanup(&dir);
    }

    #[test]
    fn voie_morte_sans_exit() {
        let dir = tmpdir("voie-morte");
        let results = dir.join("results");
        let mut slot = LaneSlot::new(2);
        slot.state.running = Some(pline("mort1", "git status", None, &["git:A"], None));
        slot.meta = Some(CommandMeta {
            enqueue_ts: now_rfc3339(),
            start_ts: now_rfc3339(),
            end_ts: String::new(),
            queue_depth: 0,
            lane: Some(2),
            repo: Some("A".to_string()),
        });
        std::fs::write(results.join("mort1.claim"), "123").unwrap();
        slot.handle = Some(std::thread::spawn(|| panic!("voie simulée morte")));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !slot.handle.as_ref().unwrap().is_finished() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        let note = reap_dead_lane(&results, &mut slot).expect("note de voie morte absente");
        assert!(note.contains("mort1"), "{note}");
        assert!(slot.state.running.is_none(), "voie non libérée");
        let exit = std::fs::read_to_string(results.join("mort1.exit")).unwrap();
        assert_eq!(exit.trim(), "1");
        let txt = std::fs::read_to_string(results.join("mort1.txt")).unwrap();
        assert!(txt.contains("voie interrompue"), "{txt}");
        assert!(
            !results.join("mort1.claim").exists(),
            "claim non retiré après .exit+.meta (critère 4)"
        );
        let meta = meta_of(&dir, "mort1");
        assert_eq!(meta.lane, Some(2));
        assert!(!meta.end_ts.is_empty());
        // Mutex relâché : un git:A en attente redevient éligible.
        let lanes = vec![slot.state.clone()];
        let pending = vec![pline("a2", "git status", None, &["git:A"], None)];
        assert_eq!(plan(&pending, &lanes, 10.0, &cfg(3)).len(), 1);
        cleanup(&dir);
    }

    #[test]
    fn reprise_reconstruit_la_file() {
        let dir = tmpdir("reprise");
        let results = dir.join("results");
        std::fs::write(results.join("done1.exit"), "0").unwrap();
        // Claim orphelin (pid mort) sur p1 : libéré à la reprise.
        std::fs::write(results.join("p1.claim"), "999999999").unwrap();
        let old_ts = (chrono::Utc::now() - chrono::Duration::seconds(660))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let now_ts = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let lines = vec![
            format!(r#"{{"id":"done1","ts":"{now_ts}","cmd":"echo done"}}"#),
            format!(r#"{{"id":"exp1","ts":"{old_ts}","cmd":"echo tard"}}"#),
            format!(r#"{{"id":"p1","ts":"{now_ts}","cmd":"echo p1"}}"#),
            format!(r#"{{"id":"p2","ts":"{now_ts}","cmd":"echo p2","lane":"W1"}}"#),
            "pas du json".to_string(),
        ];
        let rebuilt = rebuild_queue(&lines, &results, chrono::Utc::now(), true);
        let ids: Vec<&str> = rebuilt.pending.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["p1", "p2"], "seules les en attente, aucun rejeu");
        assert_eq!(rebuilt.expired, vec!["exp1".to_string()]);
        assert_eq!(rebuilt.invalid.len(), 1);
        assert!(
            !results.join("p1.claim").exists(),
            "claim orphelin non libéré"
        );
        cleanup(&dir);
    }

    #[test]
    fn reap_exit_existant_pas_de_note_parasite() {
        // Course reap/done : le thread a fini normalement (.exit écrit)
        // mais le LaneDone n'est pas encore traité — pas de note
        // parasite, pas d'écrasement du code, voie libérée.
        let dir = tmpdir("reap-done");
        let results = dir.join("results");
        std::fs::write(results.join("ok1.exit"), "0").unwrap();
        std::fs::write(results.join("ok1.txt"), "ok\n").unwrap();
        std::fs::write(results.join("ok1.claim"), "123").unwrap();
        let mut slot = LaneSlot::new(0);
        slot.state.running = Some(pline("ok1", "echo ok", None, &[], None));
        slot.handle = Some(std::thread::spawn(|| {}));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !slot.handle.as_ref().unwrap().is_finished() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        let note = reap_dead_lane(&results, &mut slot);
        assert!(
            note.is_none(),
            "note parasite sur commande terminée: {note:?}"
        );
        assert!(slot.state.running.is_none());
        assert_eq!(
            std::fs::read_to_string(results.join("ok1.exit"))
                .unwrap()
                .trim(),
            "0"
        );
        assert_eq!(
            std::fs::read_to_string(results.join("ok1.txt")).unwrap(),
            "ok\n"
        );
        assert!(!results.join("ok1.claim").exists(), "claim non retiré");
        cleanup(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn kill_tree_borne() {
        let (mut child, wrapper) =
            spawn_powershell("Start-Sleep -Seconds 30").expect("spawn powershell");
        let started = Instant::now();
        kill_tree(&mut child);
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "kill_tree non borné: {:?}",
            started.elapsed()
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                _ => {
                    assert!(Instant::now() < deadline, "enfant toujours vivant");
                    std::thread::sleep(Duration::from_millis(25));
                }
            }
        }
        let _ = std::fs::remove_file(wrapper);
    }

    #[test]
    fn descendants_depuis_paires_pid_ppid() {
        // Arbre 10 -> 11 -> 13, 10 -> 12 ; 99 sans rapport ; cycle 20<->21
        // borné (pas de boucle infinie).
        let pairs = vec![
            (10, 1),
            (11, 10),
            (12, 10),
            (13, 11),
            (99, 1),
            (20, 21),
            (21, 20),
        ];
        let mut got = descendants_from_pairs(&pairs, 10);
        got.sort_unstable();
        assert_eq!(got, vec![11, 12, 13]);
        assert!(descendants_from_pairs(&pairs, 99).is_empty());
        let cycle = descendants_from_pairs(&pairs, 20);
        assert_eq!(cycle, vec![21], "cycle borné: {cycle:?}");
    }

    #[test]
    fn repli_descendants_reenumeres_petit_fils_ne_apres() {
        // Ronde 3 : au repli, ré-énumération — l'enfant (12) et le
        // petit-fils (13) nés après l'énumération initiale sont
        // couverts, l'étranger (99, 14) jamais.
        let initial = vec![11];
        let fresh = vec![(11, 10), (12, 10), (13, 11), (99, 1), (14, 99)];
        let targets = fallback_descendant_targets(&initial, &fresh, 10);
        assert!(
            targets.contains(&11) && targets.contains(&12) && targets.contains(&13),
            "{targets:?}"
        );
        assert!(
            !targets.contains(&99) && !targets.contains(&14),
            "{targets:?}"
        );
        // Racine déjà morte (ppid du descendant périmé) : le petit-fils
        // né après l'énumération reste atteint via le descendant connu.
        let orphan = vec![(11, 1), (13, 11), (99, 1)];
        let targets = fallback_descendant_targets(&initial, &orphan, 10);
        assert!(
            targets.contains(&11) && targets.contains(&13),
            "{targets:?}"
        );
        assert!(!targets.contains(&99), "{targets:?}");
    }

    #[cfg(windows)]
    #[test]
    fn kill_tree_repli_descendants_tues() {
        // Repli ronde 2 : si taskkill /T échoue, les descendants
        // énumérés avant le kill sont tués individuellement — le
        // petit-fils ne survit pas en écrivant après le .exit 130.
        let dir = tmpdir("kill-repli");
        let pid_file = dir.join("grandchild.pid");
        let script = format!(
            "$p=Start-Process -FilePath powershell -ArgumentList '-NoProfile','-Command','Start-Sleep -Seconds 30' -WindowStyle Hidden -PassThru; $p.Id | Out-File -Encoding ascii '{}'; Start-Sleep -Seconds 30",
            pid_file.display()
        );
        let (mut child, wrapper) = spawn_powershell(&script).expect("spawn powershell");
        let deadline = Instant::now() + Duration::from_secs(10);
        let grandchild_pid: u32 = loop {
            if let Ok(text) = std::fs::read_to_string(&pid_file) {
                if let Ok(pid) = text.trim().parse() {
                    break pid;
                }
            }
            assert!(Instant::now() < deadline, "pid petit-fils absent");
            std::thread::sleep(Duration::from_millis(50));
        };
        let descendants = descendants_of(child.id());
        assert!(
            descendants.contains(&grandchild_pid),
            "petit-fils {grandchild_pid} absent des descendants {descendants:?}"
        );
        let pinned = pin_descendants(&descendants);
        assert_eq!(
            pinned.iter().map(|p| p.pid).collect::<Vec<_>>(),
            descendants,
            "handles épinglés dès l'énumération"
        );
        kill_pinned(&pinned);
        let deadline = Instant::now() + Duration::from_secs(5);
        while pid_alive(grandchild_pid) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            !pid_alive(grandchild_pid),
            "petit-fils {grandchild_pid} vivant après repli"
        );
        kill_tree(&mut child);
        let _ = child.wait();
        let _ = std::fs::remove_file(wrapper);
        cleanup(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn fermeture_shutdown_exit_130() {
        // Fermeture app (spec Q7) : Shutdown tue les voies par arbre,
        // .exit 130 + .meta écrits avant la fin du thread exécuteur,
        // borné (pas de hang), claims retirés.
        let _timing = timing_guard();
        let dir = tmpdir("fermeture-130");
        let (events, control, handle) = spawn_test_loop(&dir, WatcherSetup::Real);
        wait_ready(&events);
        for id in ["f1", "f2"] {
            append_full(&dir, id, "Start-Sleep -Seconds 30", None, &[]);
            assert!(wait_file(
                &dir.join("results").join(format!("{id}.claim")),
                Duration::from_secs(10)
            ));
        }
        let started = Instant::now();
        let _ = control.send(ExecControl::Shutdown);
        let deadline = Instant::now() + Duration::from_secs(15);
        while !handle.is_finished() {
            assert!(
                Instant::now() < deadline,
                "thread exécuteur toujours vivant 15 s après Shutdown"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
        let _ = handle.join();
        assert!(started.elapsed() < Duration::from_secs(15));
        for id in ["f1", "f2"] {
            let exit =
                std::fs::read_to_string(dir.join("results").join(format!("{id}.exit"))).unwrap();
            assert_eq!(exit.trim(), "130", "{id} pas en 130 à la fermeture");
            assert!(!meta_of(&dir, id).end_ts.is_empty(), "{id} .meta incomplet");
            assert!(
                !dir.join("results").join(format!("{id}.claim")).exists(),
                "{id} claim non retiré"
            );
        }
        cleanup(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn claim_inchange() {
        // Sémantique claim inchangée en multi-voies : une commande déjà
        // claimée n'est jamais exécutée ni rejouée, les autres partent.
        let dir = tmpdir("claim-inchange");
        let (events, control, handle) = spawn_test_loop(&dir, WatcherSetup::Real);
        wait_ready(&events);
        std::fs::write(
            dir.join("results").join("cl9.claim"),
            std::process::id().to_string(),
        )
        .unwrap();
        append_full(&dir, "cl9", "Write-Output 'jamais'", None, &[]);
        append_full(&dir, "ok9", "Write-Output 'ok9'", None, &[]);
        let got_ok = wait_file(
            &dir.join("results").join("ok9.exit"),
            Duration::from_secs(15),
        );
        std::thread::sleep(Duration::from_millis(500));
        let cl_exit = dir.join("results").join("cl9.exit").exists();
        let notes = collect_notes(&events, Duration::from_millis(500));
        stop_loop(&control, handle);
        assert!(got_ok, "ok9 bloquée par le claim de cl9");
        assert!(!cl_exit, "cl9 claimée a produit un .exit");
        assert!(
            notes
                .iter()
                .any(|n| n.contains("cl9") && n.contains("claim")),
            "saut de cl9 non signalé : {notes:?}"
        );
        assert!(
            !dir.join("results").join("ok9.claim").exists(),
            "claim de ok9 non retiré après complétion"
        );
        assert!(
            dir.join("results").join("cl9.claim").exists(),
            "claim étranger de cl9 supprimé à tort"
        );
        cleanup(&dir);
    }
}
