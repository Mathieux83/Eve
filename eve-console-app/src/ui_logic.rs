//! Logique pure de l'UI v4 : regroupement par worker, troncature,
//! durées honnêtes, côtés de bulles. Testée unitairement (spec-ui-v4).

use std::time::Duration;

use chrono::{DateTime, FixedOffset, Local, TimeZone, Utc};

use crate::data::{
    elapsed_label, presence, relative_time, Agent, AgentStatus, CmdState, CommandRun, Presence,
    RunMeta, Snapshot, TaskItem,
};
use crate::executor::{DeferredInfo, ExecStatus, LaneStatus, LanesSnapshot};

/// Largeur de troncature de l'avancement affiché (une ligne).
pub(crate) const PROGRESS_TRUNCATE_CHARS: usize = 90;

/// Largeur de troncature de la commande affichée (une ligne).
pub(crate) const CMD_TRUNCATE_CHARS: usize = 180;

/// Contexte d'une frame : horloge, pulsation des badges, temps d'animation
/// et réglage reduced-motion Windows (T05 M5).
#[derive(Debug, Clone, Copy)]
pub(crate) struct FrameInfo {
    pub(crate) now: DateTime<Utc>,
    pub(crate) pulse: f32,
    pub(crate) time: f64,
    pub(crate) reduced_motion: bool,
}

/// Pulsation des badges « en cours » : oscillante dans [0.1, 1.0], figée
/// à `PULSE_STATIC` en reduced-motion (aucun mouvement, le badge texte
/// reste la source de vérité de l'état).
pub(crate) fn pulse_at(time: f64, reduced_motion: bool) -> f32 {
    if reduced_motion {
        crate::theme::PULSE_STATIC
    } else {
        crate::theme::PULSE_BASE
            + crate::theme::PULSE_AMP * (time * crate::theme::PULSE_FREQ as f64).sin() as f32
    }
}

/// Cadence de repeinture : 50 ms seulement quand quelque chose tourne
/// ET que le mouvement est autorisé ; 1 s sinon (tick horloge/durées,
/// aucun repaint permanent coûteux quand l'app est inactive).
pub(crate) fn repaint_interval(running: bool, reduced_motion: bool) -> Duration {
    if running && !reduced_motion {
        Duration::from_millis(50)
    } else {
        Duration::from_secs(1)
    }
}

/// Durée des transitions egui : instantanée en reduced-motion.
pub(crate) fn animation_time(reduced_motion: bool) -> f32 {
    if reduced_motion {
        0.0
    } else {
        crate::theme::ANIM_TIME
    }
}

/// Identité stable d'un agent pour l'état déplié : `ssh_id` quand il existe
/// (sessions parallèles homonymes distinguées), sinon nom + démarrage ;
/// jamais le rang d'affichage (l'ordre du snapshot peut changer).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct AgentKey {
    name: String,
    started: Option<i64>,
    ssh_id: Option<String>,
}

impl AgentKey {
    pub(crate) fn new(agent: &Agent) -> Self {
        AgentKey {
            name: agent.name.clone(),
            started: agent.started_at.map(|t| t.timestamp()),
            ssh_id: agent.ssh_id.clone(),
        }
    }
}

/// Identité typée d'une commande pour l'état d'interface (repli, copie).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct CmdKey {
    id: String,
}

impl CmdKey {
    pub(crate) fn new(run: &CommandRun) -> Self {
        CmdKey::from_id(&run.id)
    }

    pub(crate) fn from_id(id: &str) -> Self {
        CmdKey { id: id.to_string() }
    }
}

/// Largeur de troncature du résumé d'une session SSH (une ligne).
pub(crate) const SSH_SUMMARY_CHARS: usize = 90;

/// Section « Sous-Agent X » : un worker, son numéro et ses sessions SSH.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WorkerGroup<'a> {
    pub(crate) number: usize,
    pub(crate) agent: &'a Agent,
    pub(crate) ssh: Vec<&'a Agent>,
}

/// Regroupement du snapshot : sections workers + sessions SSH orphelines.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AgentGroups<'a> {
    pub(crate) workers: Vec<WorkerGroup<'a>>,
    pub(crate) orphan_ssh: Vec<&'a Agent>,
}

/// Groupe les agents : les workers sont numérotés selon l'ordre du snapshot ;
/// une session SSH rejoint la section de son parent (par nom), sinon elle est
/// orpheline (parent absent ou inconnu — jamais perdue).
pub(crate) fn group_agents<'a>(agents: &'a [Agent]) -> AgentGroups<'a> {
    let mut workers: Vec<WorkerGroup<'a>> = Vec::new();
    for agent in agents.iter().filter(|a| !a.kind.is_ssh()) {
        workers.push(WorkerGroup {
            number: workers.len() + 1,
            agent,
            ssh: Vec::new(),
        });
    }
    let mut orphan_ssh: Vec<&'a Agent> = Vec::new();
    for agent in agents.iter().filter(|a| a.kind.is_ssh()) {
        let parent = agent
            .parent
            .as_deref()
            .and_then(|name| workers.iter_mut().find(|w| w.agent.name == name));
        match parent {
            Some(group) => group.ssh.push(agent),
            None => orphan_ssh.push(agent),
        }
    }
    AgentGroups {
        workers,
        orphan_ssh,
    }
}

/// Filtre par statut de la rubrique Sous-Agents (T11 F2). `All` garde
/// tout, y compris les statuts inconnus ; chaque autre filtre ne garde
/// que son statut exact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum AgentFilter {
    #[default]
    All,
    Running,
    Failed,
    Blocked,
    Done,
}

impl AgentFilter {
    /// Les cinq filtres dans l'ordre d'affichage de la rangée.
    pub(crate) const ALL: [AgentFilter; 5] = [
        AgentFilter::All,
        AgentFilter::Running,
        AgentFilter::Failed,
        AgentFilter::Blocked,
        AgentFilter::Done,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            AgentFilter::All => "Tous",
            AgentFilter::Running => "En cours",
            AgentFilter::Failed => "Échecs",
            AgentFilter::Blocked => "Bloqués",
            AgentFilter::Done => "Terminés",
        }
    }

    pub(crate) fn matches(self, status: &AgentStatus) -> bool {
        match self {
            AgentFilter::All => true,
            AgentFilter::Running => matches!(status, AgentStatus::Running),
            AgentFilter::Failed => matches!(status, AgentStatus::Failed),
            AgentFilter::Blocked => matches!(status, AgentStatus::Blocked),
            AgentFilter::Done => matches!(status, AgentStatus::Done),
        }
    }
}

/// État de vue de la rubrique Sous-Agents, conservé pendant la session
/// (T11 F2) : filtre statut, recherche texte, bascule SSH, historique.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentsViewState {
    pub(crate) filter: AgentFilter,
    pub(crate) query: String,
    pub(crate) show_ssh: bool,
    pub(crate) history_open: bool,
}

impl Default for AgentsViewState {
    fn default() -> Self {
        AgentsViewState {
            filter: AgentFilter::All,
            query: String::new(),
            show_ssh: true,
            history_open: history_default_open(),
        }
    }
}

impl AgentsViewState {
    /// Réinitialisation complète (bouton de l'état vide) : vue Tous,
    /// recherche effacée, sessions SSH affichées, historique replié.
    pub(crate) fn reset(&mut self) {
        *self = AgentsViewState::default();
    }
}

/// État initial injecté pour les captures de preuve sans souris
/// (T11, dev uniquement — lu par `main` sous `debug_assertions`
/// depuis `EVE_T11_CAPTURE_STATE`, jamais en release).
/// Format : `filter=all|running|failed|blocked|done;query=<texte>;
/// ssh=0|1;history=0|1`. Toute clé inconnue ou valeur invalide est
/// ignorée (défauts conservés) : un état de capture ne peut jamais
/// casser le démarrage.
#[cfg(debug_assertions)]
pub(crate) fn agents_view_from_capture_spec(spec: &str) -> AgentsViewState {
    let mut view = AgentsViewState::default();
    for part in spec.split(';') {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        match (key.trim(), value.trim()) {
            ("filter", "all") => view.filter = AgentFilter::All,
            ("filter", "running") => view.filter = AgentFilter::Running,
            ("filter", "failed") => view.filter = AgentFilter::Failed,
            ("filter", "blocked") => view.filter = AgentFilter::Blocked,
            ("filter", "done") => view.filter = AgentFilter::Done,
            ("query", q) => view.query = q.to_string(),
            ("ssh", "0") => view.show_ssh = false,
            ("ssh", "1") => view.show_ssh = true,
            ("history", "0") => view.history_open = false,
            ("history", "1") => view.history_open = true,
            _ => {}
        }
    }
    view
}

/// Recherche texte (T11 F2) : insensible à la casse, sur nom, tâche,
/// avancement et commande SSH. Requête vide ou blanche = tout garder.
/// Fonction pure sur quelques dizaines d'agents : coût par frame
/// négligeable (comparaisons de chaînes courtes, aucun accès disque).
pub(crate) fn agent_matches(agent: &Agent, query: &str) -> bool {
    let query_lc = query.trim().to_lowercase();
    if query_lc.is_empty() {
        return true;
    }
    agent.name.to_lowercase().contains(&query_lc)
        || agent.task.to_lowercase().contains(&query_lc)
        || agent.progress.to_lowercase().contains(&query_lc)
        || agent
            .command
            .as_deref()
            .is_some_and(|c| c.to_lowercase().contains(&query_lc))
}

/// Un groupe worker correspond à la recherche si le worker ou l'une de
/// ses sessions SSH rattachées correspond (la commande SSH garde donc
/// son worker visible).
fn group_matches(group: &WorkerGroup, query: &str) -> bool {
    agent_matches(group.agent, query) || group.ssh.iter().any(|s| agent_matches(s, query))
}

/// Filtrage pur de la rubrique (T11 F2) : statut + recherche sur les
/// workers, bascule SSH sur les sessions. Les sessions rattachées
/// suivent leur worker (contexte) ; les orphelines subissent aussi le
/// filtre statut et la recherche. Bascule masquée = aucune session,
/// agents intacts.
pub(crate) fn filter_agents<'a>(
    agents: &'a [Agent],
    filter: AgentFilter,
    show_ssh: bool,
    query: &str,
) -> AgentGroups<'a> {
    let groups = group_agents(agents);
    let workers = groups
        .workers
        .into_iter()
        .filter(|g| filter.matches(&g.agent.status) && group_matches(g, query))
        .map(|mut g| {
            if !show_ssh {
                g.ssh.clear();
            }
            g
        })
        .collect();
    let orphan_ssh = if show_ssh {
        groups
            .orphan_ssh
            .into_iter()
            .filter(|a| filter.matches(&a.status) && agent_matches(a, query))
            .collect()
    } else {
        Vec::new()
    };
    AgentGroups {
        workers,
        orphan_ssh,
    }
}

/// Compteurs par filtre (T11 F2). Les compteurs agents sont calculés
/// sur l'univers de la recherche courante : le compteur d'un filtre
/// égale la longueur de la liste filtrée correspondante. Le compteur
/// SSH, lui, suit le filtre courant (+ recherche) : sessions
/// rattachées aux groupes du filtre + orphelines du filtre, soit
/// exactement les sessions visibles/révélables dans la liste affichée.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct FilterCounts {
    pub(crate) all: usize,
    pub(crate) running: usize,
    pub(crate) failed: usize,
    pub(crate) blocked: usize,
    pub(crate) done: usize,
    pub(crate) ssh: usize,
}

impl FilterCounts {
    pub(crate) fn for_filter(&self, filter: AgentFilter) -> usize {
        match filter {
            AgentFilter::All => self.all,
            AgentFilter::Running => self.running,
            AgentFilter::Failed => self.failed,
            AgentFilter::Blocked => self.blocked,
            AgentFilter::Done => self.done,
        }
    }
}

pub(crate) fn filter_counts(agents: &[Agent], filter: AgentFilter, query: &str) -> FilterCounts {
    let groups = group_agents(agents);
    let mut counts = FilterCounts::default();
    for group in &groups.workers {
        if !group_matches(group, query) {
            continue;
        }
        counts.all += 1;
        match group.agent.status {
            AgentStatus::Running => counts.running += 1,
            AgentStatus::Failed => counts.failed += 1,
            AgentStatus::Blocked => counts.blocked += 1,
            AgentStatus::Done => counts.done += 1,
            AgentStatus::Unknown(_) => {}
        }
        if filter.matches(&group.agent.status) {
            counts.ssh += group.ssh.len();
        }
    }
    counts.ssh += groups
        .orphan_ssh
        .iter()
        .filter(|a| filter.matches(&a.status) && agent_matches(a, query))
        .count();
    counts
}

/// Libellé d'un bouton filtre avec son compteur (« Échecs · 2 »).
pub(crate) fn filter_button_label(filter: AgentFilter, count: usize) -> String {
    format!("{} · {}", filter.label(), count)
}

/// Libellé de la bascule sessions SSH avec son compteur.
pub(crate) fn ssh_toggle_label(count: usize) -> String {
    format!("Sessions SSH · {count}")
}

/// Regroupement v5 (T11 F2) : « Actifs et échecs » (tout sauf les
/// terminés — un échec n'est jamais dans l'historique) puis
/// « Historique » (terminés). Chaque groupe est trié par `started_at`
/// décroissant, sans-date en dernier, ordre du snapshot stable.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AgentGroupsV5<'a> {
    pub(crate) actifs: Vec<WorkerGroup<'a>>,
    pub(crate) historique: Vec<WorkerGroup<'a>>,
    pub(crate) orphan_ssh: Vec<&'a Agent>,
}

fn sort_started_desc<T>(items: &mut [T], started: impl Fn(&T) -> Option<DateTime<FixedOffset>>) {
    // Tri stable : à horodatage égal (ou sans date), l'ordre du
    // snapshot est conservé.
    items.sort_by(|a, b| match (started(a), started(b)) {
        (Some(x), Some(y)) => y.cmp(&x),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
}

pub(crate) fn group_agents_v5<'a>(groups: AgentGroups<'a>) -> AgentGroupsV5<'a> {
    let (mut actifs, mut historique): (Vec<_>, Vec<_>) = groups
        .workers
        .into_iter()
        .partition(|g| !matches!(g.agent.status, AgentStatus::Done));
    sort_started_desc(&mut actifs, |g| g.agent.started_at);
    sort_started_desc(&mut historique, |g| g.agent.started_at);
    let mut orphan_ssh = groups.orphan_ssh;
    sort_started_desc(&mut orphan_ssh, |a| a.started_at);
    AgentGroupsV5 {
        actifs,
        historique,
        orphan_ssh,
    }
}

/// L'historique est replié par défaut en vue Tous (T11 F2).
pub(crate) fn history_default_open() -> bool {
    false
}

/// En-tête du groupe historique (« Historique (3 terminés) »).
pub(crate) fn history_header_label(count: usize) -> String {
    if count <= 1 {
        format!("Historique ({count} terminé)")
    } else {
        format!("Historique ({count} terminés)")
    }
}

/// En-tête du groupe actifs (« Actifs et échecs (4) »).
pub(crate) fn actifs_header_label(count: usize) -> String {
    format!("Actifs et échecs ({count})")
}

/// Message d'état vide par filtre (T11 F2) : la recherche prime, puis
/// le filtre statut ; jamais de nombre nu ni de message générique.
pub(crate) fn empty_state_label(filter: AgentFilter, query: &str, show_ssh: bool) -> String {
    let query = query.trim();
    if !query.is_empty() {
        return format!("Aucun résultat pour « {query} ».");
    }
    match filter {
        AgentFilter::All => {
            if show_ssh {
                "Aucun sous-agent dans le snapshot.".to_string()
            } else {
                "Aucun agent ; sessions SSH masquées.".to_string()
            }
        }
        AgentFilter::Running => "Aucun agent en cours.".to_string(),
        AgentFilter::Failed => "Aucun agent en échec.".to_string(),
        AgentFilter::Blocked => "Aucun agent bloqué.".to_string(),
        AgentFilter::Done => "Aucun agent terminé.".to_string(),
    }
}

/// « N session(s) SSH » : nombre de sessions rattachées, libellé
/// (jamais un nombre nu, S4/S11).
pub(crate) fn ssh_sessions_label(count: usize) -> String {
    if count <= 1 {
        format!("{count} session SSH")
    } else {
        format!("{count} sessions SSH")
    }
}

/// Méta riche d'une carte worker (T11 F2) : « Sous-Agent N »,
/// démarrage HH:MM, durée/depuis (worker_meta_label T06), parent si
/// connu, et « N sessions SSH » quand au moins une session est
/// rattachée (affichée). Aucun temps inventé sans horodatage.
pub(crate) fn agent_card_meta(
    number: usize,
    agent: &Agent,
    ssh_count: usize,
    now: DateTime<Utc>,
) -> String {
    let mut meta = worker_meta_label(number, agent, now);
    if let Some(parent) = agent
        .parent
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        meta.push_str(&format!(" · parent {parent}"));
    }
    if ssh_count > 0 {
        meta.push_str(&format!(" · {}", ssh_sessions_label(ssh_count)));
    }
    meta
}

/// Résumé d'une session SSH : commande tronquée sur une ligne, repli tâche.
pub(crate) fn ssh_summary(agent: &Agent) -> String {
    let source = agent
        .command
        .as_deref()
        .filter(|c| !c.trim().is_empty())
        .unwrap_or(&agent.task);
    truncate_one_line(source, SSH_SUMMARY_CHARS)
}

/// Formate une durée en secondes (mêmes formats que `elapsed_label`).
pub(crate) fn format_duration_secs(secs: u64) -> String {
    let start = DateTime::<Utc>::from_timestamp(0, 0).unwrap_or_default();
    elapsed_label(
        start.fixed_offset(),
        start + chrono::Duration::seconds(secs as i64),
    )
}

/// Durée honnête d'une session SSH : en cours = écoulé depuis le départ ;
/// terminée = `duration_s` si présent ; sinon None.
pub(crate) fn ssh_duration_label(agent: &Agent, now: DateTime<Utc>) -> Option<String> {
    match agent.status {
        AgentStatus::Running => agent
            .started_at
            .map(|started| format!("depuis {}", elapsed_label(started, now))),
        AgentStatus::Done | AgentStatus::Failed => agent.duration_s.map(format_duration_secs),
        _ => None,
    }
}

/// Puces d'une session SSH : worktree et branche si connus, machine cible.
pub(crate) fn ssh_chips(agent: &Agent) -> Vec<String> {
    let mut chips: Vec<String> = Vec::new();
    if let Some(worktree) = &agent.worktree {
        let worktree = worktree.trim();
        if !worktree.is_empty() {
            chips.push(format!("worktree {worktree}"));
        }
    }
    if let Some(branch) = &agent.branch {
        let branch = branch.trim();
        if !branch.is_empty() {
            chips.push(format!("branche {branch}"));
        }
    }
    if let Some(machine) = &agent.machine {
        let machine = machine.trim();
        if !machine.is_empty() {
            chips.push(machine.to_string());
        }
    }
    chips
}

/// Métadonnées d'une session SSH : départ, durée, code de sortie.
pub(crate) fn ssh_meta_label(agent: &Agent, now: DateTime<Utc>) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(started) = agent.started_at {
        parts.push(format!("démarré {}", hhmm(started)));
    }
    match agent.status {
        AgentStatus::Running => {
            if let Some(duration) = ssh_duration_label(agent, now) {
                parts.push(duration);
            }
        }
        AgentStatus::Done | AgentStatus::Failed => {
            if let Some(duration) = ssh_duration_label(agent, now) {
                parts.push(format!("durée {duration}"));
            }
        }
        _ => {}
    }
    if let Some(code) = agent.exit_code {
        parts.push(format!("code {code}"));
    }
    parts.join(" · ")
}
/// Première ligne non vide d'un texte, tronquée à `max_chars` avec
/// ellipsis si le texte continue ou dépasse.
pub(crate) fn truncate_one_line(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let first = lines.next().unwrap_or("");
    let more = lines.next().is_some();
    if !more && first.chars().count() <= max_chars {
        return first.to_string();
    }
    let mut out: String = first.chars().take(max_chars - 1).collect();
    out.push('\u{2026}');
    out
}

/// Les Détails n'ont de sens que si l'avancement est tronqué à l'écran.
pub(crate) fn needs_details(progress: &str) -> bool {
    let mut lines = progress.lines().filter(|l| !l.trim().is_empty());
    match lines.next() {
        None => false,
        Some(first) => lines.next().is_some() || first.chars().count() > PROGRESS_TRUNCATE_CHARS,
    }
}

/// Heure HH:MM d'un horodatage converti dans le fuseau `tz` (jamais
/// l'offset de l'émetteur : Eve émet en +00:00, le PC affiche en local).
pub(crate) fn hhmm_tz<Tz: TimeZone>(ts: DateTime<FixedOffset>, tz: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    ts.with_timezone(tz).format("%H:%M").to_string()
}

/// Heure HH:MM d'un horodatage en heure locale du PC.
pub(crate) fn hhmm(ts: DateTime<FixedOffset>) -> String {
    hhmm_tz(ts, &Local)
}

/// Métadonnées d'un agent : démarrage HH:MM + durée écoulée (en cours)
/// ou ancienneté relative (terminé). Jamais de durée totale inventée.
pub(crate) fn agent_meta_label(agent: &Agent, now: DateTime<Utc>) -> String {
    match agent.started_at {
        None => String::new(),
        Some(started) => match agent.status {
            AgentStatus::Running => {
                format!(
                    "démarré {} · depuis {}",
                    hhmm(started),
                    elapsed_label(started, now)
                )
            }
            _ => format!(
                "démarré {} · {}",
                hhmm(started),
                relative_time(started, now)
            ),
        },
    }
}

/// Compteur libellé de la section Sous-agents (S4) : « 1 en cours ·
/// 20 au total ». Les sessions SSH sont exclues du compte agents
/// (comme v4 : le compteur ne compte que les workers).
pub(crate) fn agents_counter_label(agents: &[Agent]) -> String {
    let workers: Vec<&Agent> = agents.iter().filter(|a| !a.kind.is_ssh()).collect();
    let running = workers
        .iter()
        .filter(|a| matches!(a.status, AgentStatus::Running))
        .count();
    format!("{} en cours · {} au total", running, workers.len())
}

/// Tri stable des tâches (S13) : à faire d'abord, terminées ensuite,
/// ordre du snapshot conservé dans chaque groupe.
pub(crate) fn sort_tasks(tasks: &[TaskItem]) -> (Vec<&TaskItem>, Vec<&TaskItem>) {
    let open = tasks.iter().filter(|t| !t.done).collect();
    let done = tasks.iter().filter(|t| t.done).collect();
    (open, done)
}

/// Compteur de la section Tâches (S4) : « N à faire · M au total »,
/// « Aucune tâche » si le snapshot n'en contient pas.
pub(crate) fn tasks_counter_label(tasks: &[TaskItem]) -> String {
    if tasks.is_empty() {
        return "Aucune tâche".to_string();
    }
    let open = tasks.iter().filter(|t| !t.done).count();
    format!("{open} à faire · {} au total", tasks.len())
}

/// Compteur de la section Commandes (S4) : « N commandes », suffixe
/// « · F échec(s) » seulement quand un échec existe (jamais « 0 échec »).
pub(crate) fn commands_counter_label(commands: &[CommandRun]) -> String {
    let failures = commands
        .iter()
        .filter(|c| matches!(c.state, CmdState::Failed(_)))
        .count();
    let noun = if commands.len() <= 1 {
        "commande"
    } else {
        "commandes"
    };
    if failures == 0 {
        format!("{} {noun}", commands.len())
    } else {
        let fail_noun = if failures == 1 { "échec" } else { "échecs" };
        format!("{} {noun} · {failures} {fail_noun}", commands.len())
    }
}

// --- T15 15c : cartes de voies Eve Run (spec §5) ---

/// Libellé d'une carte de voie : numéro (index exécuteur, cohérent
/// avec `.meta`/`lanes.log`) + état en texte, jamais la seule couleur.
pub(crate) fn lane_card_label(lane: &LaneStatus) -> String {
    if lane.running_id.is_some() {
        format!("Voie {} · en cours", lane.index)
    } else {
        format!("Voie {} · libre", lane.index)
    }
}

/// Cible d'arrêt d'une carte : sa voie si occupée, sinon rien
/// (le bouton n'existe pas sur une voie libre).
pub(crate) fn lane_stop_target(lane: &LaneStatus) -> Option<usize> {
    lane.running_id.as_ref().map(|_| lane.index)
}

/// Nombre de voies occupées dans l'instantané.
pub(crate) fn lanes_active_count(snapshot: &LanesSnapshot) -> usize {
    snapshot
        .lanes
        .iter()
        .filter(|l| l.running_id.is_some())
        .count()
}

/// Badge « N voies actives » (barre supérieure + rubrique Commandes).
pub(crate) fn lanes_active_label(snapshot: &LanesSnapshot) -> String {
    match lanes_active_count(snapshot) {
        0 => "0 voie active".to_string(),
        1 => "1 voie active".to_string(),
        n => format!("{n} voies actives"),
    }
}

/// Durée depuis `started_ts` (RFC 3339 de l'exécuteur), format
/// partagé `elapsed_label` ; `None` si absent ou illisible —
/// jamais une durée inventée.
pub(crate) fn lane_duration_label(started_ts: Option<&str>, now: DateTime<Utc>) -> Option<String> {
    let started = chrono::DateTime::parse_from_rfc3339(started_ts?).ok()?;
    Some(format_duration_secs(
        now.signed_duration_since(started.with_timezone(&Utc))
            .num_seconds()
            .max(0) as u64,
    ))
}

/// Worker affiché sur une carte : celui de la commande en cours,
/// l'affinité seulement voie libre (« assignée à X »).
pub(crate) fn lane_worker_label(lane: &LaneStatus) -> String {
    match (&lane.worker, lane.running_id.is_some(), &lane.affinity) {
        (Some(worker), true, _) => worker.clone(),
        (None, true, _) => "sans worker assigné".to_string(),
        (_, false, Some(affinity)) => format!("assignée à {affinity}"),
        (_, false, None) => "En attente d'une commande.".to_string(),
    }
}

/// Voie d'une commande d'historique en cours, d'après le seul
/// snapshot (`running_id` -> voie). Aucun repli sur la voie du
/// `.meta` : si l'id est absent du snapshot, la voie a pu
/// changer d'occupant et un arrêt ciblé tuerait la mauvaise
/// commande. `None` = voie inconnue, arrêt global explicite
/// (« Tout arrêter ») seulement.
pub(crate) fn history_stop_lane(
    run: &CommandRun,
    snapshot: Option<&LanesSnapshot>,
) -> Option<usize> {
    snapshot.and_then(|snap| {
        snap.lanes
            .iter()
            .find(|lane| lane.running_id.as_deref() == Some(run.id.as_str()))
            .map(|lane| lane.index)
    })
}

/// Résumé honnête de l'instantané : mode file unique visible
/// (rollback `single_queue` ou `lanes=1`), profondeur de file,
/// CPU mesuré arrondi à 5 % (« ~X % ») ou « inconnu » —
/// `None` ne devient jamais « 0 % ».
pub(crate) fn lanes_summary_label(snapshot: &LanesSnapshot) -> String {
    let mut parts: Vec<String> = Vec::new();
    if snapshot.single_queue {
        parts.push("Mode file unique (rollback)".to_string());
    } else if snapshot.effective_lanes == 1 {
        parts.push("Mode file unique (lanes=1)".to_string());
    }
    parts.push(format!("{} en attente", snapshot.pending_count));
    match snapshot.cpu_pct {
        Some(pct) => parts.push(format!("CPU ~{pct} %")),
        None => parts.push("CPU inconnu".to_string()),
    }
    parts.join(" · ")
}

/// Ligne d'une commande différée, identifiable par son worker et
/// sa commande tronquée ; raison exécuteur, avec le CPU mesuré
/// arrondi quand la raison est CPU, « CPU inconnu » sans mesure.
/// Id court en fin de ligne, complet en survol.
pub(crate) fn deferred_label(deferred: &DeferredInfo, cpu_pct: Option<u32>) -> String {
    let short: String = deferred.id.chars().take(8).collect();
    let head = if deferred.reason.starts_with("cpu") {
        match cpu_pct {
            Some(pct) => format!("différé (CPU ~{pct} %)"),
            None => "différé (CPU inconnu)".to_string(),
        }
    } else {
        format!("différé · {}", deferred.reason)
    };
    let mut parts = vec![head];
    if let Some(worker) = &deferred.worker {
        parts.push(worker.clone());
    }
    let cmd = truncate_one_line(&deferred.cmd, 60);
    if !cmd.is_empty() {
        parts.push(cmd);
    }
    parts.push(short);
    parts.join(" · ")
}

/// Préfixe historique enrichi de la voie (spec §5 : « voie 2 ·
/// code 0 · 14:03 ») ; anciennes entrées sans voie : `None`, le
/// résumé historique reste inchangé.
pub(crate) fn history_lane_prefix(lane: Option<usize>, state: &CmdState) -> Option<String> {
    let lane = lane?;
    match state {
        CmdState::Success => Some(format!("voie {lane} · code 0")),
        CmdState::Failed(code) => Some(format!("voie {lane} · code {code}")),
        _ => Some(format!("voie {lane}")),
    }
}

/// Latence de prise en charge + profondeur de file, en texte :
/// « latence 250 ms · file 2 », « latence 2,5 s · file 0 ».
/// `None` si aucune des deux valeurs n'est saine (ancienne entrée).
pub(crate) fn meta_latency_label(
    latency_ms: Option<i64>,
    queue_depth: Option<usize>,
) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(ms) = latency_ms {
        if ms < 1000 {
            parts.push(format!("latence {ms} ms"));
        } else if ms < 60_000 {
            parts.push(format!("latence {},{} s", ms / 1000, (ms % 1000) / 100));
        } else {
            parts.push(format!(
                "latence {}",
                format_duration_secs((ms / 1000) as u64)
            ));
        }
    }
    if let Some(depth) = queue_depth {
        parts.push(format!("file {depth}"));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// Borne de lecture d'un fichier `.meta` (64 Kio), partagée
/// entre la lecture bornée (`take(MAX + 1)`) et `meta_info`.
pub(crate) const META_MAX_BYTES: usize = 65_536;

/// `.meta` (JSON) borné : lecture refusée au-delà de 64 Kio, voie
/// `< 8` (MAX_LANES), profondeur et latence sanity-bornées
/// (0..=100000, 0..=7 j). Champ absent/insain = `None` pour ce
/// champ ; aucun champ sain = `None` (ancienne entrée inchangée).
pub(crate) fn meta_info(meta_json: &str) -> Option<RunMeta> {
    if meta_json.len() > META_MAX_BYTES {
        return None;
    }
    let value = serde_json::from_str::<serde_json::Value>(meta_json).ok()?;
    let lane = value
        .get("lane")
        .and_then(|v| v.as_u64())
        .filter(|n| *n < 8)
        .map(|n| n as usize);
    let queue_depth = value
        .get("queue_depth")
        .and_then(|v| v.as_u64())
        .filter(|n| *n <= 100_000)
        .map(|n| n as usize);
    let latency_ms = (|| {
        let start = chrono::DateTime::parse_from_rfc3339(value.get("start_ts")?.as_str()?).ok()?;
        let enqueue =
            chrono::DateTime::parse_from_rfc3339(value.get("enqueue_ts")?.as_str()?).ok()?;
        let ms = start.signed_duration_since(enqueue).num_milliseconds();
        (0..=7 * 24 * 3600 * 1000).contains(&ms).then_some(ms)
    })();
    let meta = RunMeta {
        lane,
        latency_ms,
        queue_depth,
    };
    (meta.lane.is_some() || meta.latency_ms.is_some() || meta.queue_depth.is_some()).then_some(meta)
}

/// Compteur de la section Chat (S4) : « N message(s) ».
pub(crate) fn chat_counter_label(count: usize) -> String {
    if count <= 1 {
        format!("{count} message")
    } else {
        format!("{count} messages")
    }
}

/// Transfert de focus au churn d'une liste vivante (fix diag vague,
/// S1 résiduel) : quand l'élément focalisé disparaît d'un snapshot,
/// le focus passe à l'élément survivant le plus proche dans le même
/// ordre de tabulation — le suivant dans l'ancien ordre, sinon le
/// précédent, sinon le premier élément actuel. `None` si l'élément
/// perdu n'était pas dans l'ancien ordre ou si la liste est vide.
pub(crate) fn focus_transfer_target<T: PartialEq + Clone>(
    prev: &[T],
    current: &[T],
    lost: &T,
) -> Option<T> {
    let pos = prev.iter().position(|x| x == lost)?;
    for cand in &prev[pos + 1..] {
        if current.contains(cand) {
            return Some(cand.clone());
        }
    }
    for cand in prev[..pos].iter().rev() {
        if current.contains(cand) {
            return Some(cand.clone());
        }
    }
    current.first().cloned()
}

/// Libellé lecteur d'écran d'une tâche (S13) : l'état n'est jamais porté
/// par la seule icône (coche/cercle) ni par le barré.
pub(crate) fn task_a11y_label(task: &TaskItem) -> String {
    if task.done {
        format!("Tâche terminée : {}", task.label)
    } else {
        format!("Tâche à faire : {}", task.label)
    }
}

/// Libellé du bouton d'activation de l'exécuteur (S11) : l'objet est
/// nommé, jamais un « Désactiver » nu.
pub(crate) fn exec_toggle_label(enabled: bool) -> &'static str {
    if enabled {
        "Désactiver l'exécuteur"
    } else {
        "Activer l'exécuteur"
    }
}

/// Horloge de la barre supérieure (N2/N3) : même helper HH:MM que
/// les débuts (hhmm), sans secondes — un seul formatage %H:%M.
pub(crate) fn format_clock(now: DateTime<Local>) -> String {
    hhmm(now.fixed_offset())
}

/// Compteur de l'en-tête Sessions SSH orphelines (S11) : jamais un
/// nombre nu.
pub(crate) fn ssh_counter_label(count: usize) -> String {
    if count <= 1 {
        format!("{count} session SSH orpheline")
    } else {
        format!("{count} sessions SSH orphelines")
    }
}

/// Borne du titre de carte worker (S5) : nom tronqué à 28 caractères.
pub(crate) const WORKER_TITLE_MAX_CHARS: usize = 28;

/// Titre d'une carte worker (S5) : le nom du worker, tronqué borné.
/// « Sous-Agent N » est relégué au sous-titre méta (worker_meta_label).
pub(crate) fn worker_title(name: &str) -> String {
    truncate_one_line(name.trim(), WORKER_TITLE_MAX_CHARS)
}

/// Sous-titre méta d'une carte worker (S5) : « Sous-Agent N ·
/// démarré HH:MM · depuis/il y a … ». Sans horodatage, le numéro seul.
pub(crate) fn worker_meta_label(number: usize, agent: &Agent, now: DateTime<Utc>) -> String {
    let meta = agent_meta_label(agent, now);
    if meta.is_empty() {
        format!("Sous-Agent {number}")
    } else {
        format!("Sous-Agent {number} · {meta}")
    }
}

/// Les sessions SSH sont repliées par défaut (S7) : une ligne résumé,
/// puces et détails seulement après dépliage explicite.
pub(crate) fn ssh_default_open() -> bool {
    false
}

/// Le résumé SSH affiché tronque-t-il sa source ? (S11 : l'expansion
/// au clic sur le résumé n'a de sens que s'il y a troncature.)
pub(crate) fn ssh_summary_truncated(agent: &Agent) -> bool {
    let source = agent
        .command
        .as_deref()
        .filter(|c| !c.trim().is_empty())
        .unwrap_or(&agent.task);
    let mut lines = source.lines().filter(|l| !l.trim().is_empty());
    match lines.next() {
        None => false,
        Some(first) => lines.next().is_some() || first.chars().count() > SSH_SUMMARY_CHARS,
    }
}

/// Libellé du bouton Détails d'un agent (S11, désambiguïsé).
pub(crate) fn agent_details_label(open: bool) -> &'static str {
    if open {
        "Masquer les détails de l'agent"
    } else {
        "Détails de l'agent"
    }
}

/// Libellé du bouton Détails d'une session SSH (S11, désambiguïsé).
pub(crate) fn ssh_details_label(open: bool) -> &'static str {
    if open {
        "Masquer les détails SSH"
    } else {
        "Détails SSH"
    }
}

/// Blocs affichés par une carte worker (densité S6) : un bloc vide
/// n'est jamais rendu ; le slot d'activité T05 reste réservé hors
/// de cette décision (activity_bar alloue toujours sa hauteur).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WorkerCardBlocks {
    pub(crate) task: bool,
    pub(crate) progress: bool,
    pub(crate) details: bool,
}

pub(crate) fn worker_card_blocks(agent: &Agent) -> WorkerCardBlocks {
    WorkerCardBlocks {
        task: !agent.task.trim().is_empty(),
        progress: !agent.progress.trim().is_empty(),
        details: needs_details(&agent.progress),
    }
}
/// Ancienneté d'une commande en secondes (None sans horodatage).
pub(crate) fn cmd_age_secs(run: &CommandRun, now: DateTime<Utc>) -> Option<i64> {
    run.ts
        .map(|ts| (now - ts.with_timezone(&Utc)).num_seconds())
}

/// Durée honnête d'une commande, réutilisant le format de `elapsed_label` :
/// terminée = ts -> mtime du fichier résultat ; en cours = « depuis X » ;
/// en attente ou sans preuve = None (jamais de chiffre inventé).
pub(crate) fn command_duration_label(
    run: &CommandRun,
    result_mtime: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Option<String> {
    let ts = run.ts?;
    match run.state {
        CmdState::Success | CmdState::Failed(_) => {
            let end = result_mtime?;
            if end < ts {
                return None;
            }
            Some(elapsed_label(ts, end))
        }
        CmdState::Running => Some(format!("depuis {}", elapsed_label(ts, now))),
        CmdState::Pending => None,
    }
}

/// Auteur d'un message de chat : porte côté, initiale et nom d'affichage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChatAuthor {
    Agent,
    User,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BubbleSide {
    Left,
    Right,
}

impl ChatAuthor {
    pub(crate) fn of(from_eve: bool) -> Self {
        if from_eve {
            ChatAuthor::Agent
        } else {
            ChatAuthor::User
        }
    }
    pub(crate) fn side(self) -> BubbleSide {
        match self {
            ChatAuthor::Agent => BubbleSide::Left,
            ChatAuthor::User => BubbleSide::Right,
        }
    }
    pub(crate) fn initial(self) -> char {
        self.name().chars().next().unwrap_or('?')
    }
    /// Nom d'affichage configure (EVE_AGENT_NAME / EVE_USER_NAME,
    /// defauts Agent / User).
    pub(crate) fn name(self) -> String {
        self.name_from(&crate::data::user_name(), &crate::data::agent_name())
    }
    pub(crate) fn name_from(self, user: &str, agent: &str) -> String {
        match self {
            ChatAuthor::Agent => crate::data::display_name(agent),
            ChatAuthor::User => crate::data::display_name(user),
        }
    }
}

/// Côté de bulle : agent à gauche, utilisateur à droite (couture de test).
/// Catégorie d'une note d'exécution (M2) : type structuré ; le détail
/// (id de commande, texte libre) ne vit jamais dans le libellé du badge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExecNoteKind {
    Success,
    Failure(i32),
    Expired,
    Info,
}

/// Mapping pur note d'exécution -> (type de badge, détail). Les notes de
/// l'exécuteur ont la forme « Commande {id} terminée (code N) » ou
/// « Commande {id} expirée … » ; tout le reste est une info libre dont
/// le texte entier sert de détail.
pub(crate) fn exec_note_badge(note: &str) -> (ExecNoteKind, Option<String>) {
    if let Some(rest) = note.strip_prefix("Commande ") {
        if let Some((id, tail)) = rest.split_once(' ') {
            let detail = Some(format!("commande {id}"));
            if let Some(code) = tail
                .strip_prefix("terminée (code ")
                .and_then(|t| t.strip_suffix(')'))
                .and_then(|t| t.trim().parse::<i32>().ok())
            {
                let kind = if code == 0 {
                    ExecNoteKind::Success
                } else {
                    ExecNoteKind::Failure(code)
                };
                return (kind, detail);
            }
            if tail.starts_with("expirée") {
                return (ExecNoteKind::Expired, detail);
            }
        }
    }
    (ExecNoteKind::Info, Some(note.to_string()))
}

/// Heure HH:MM locale d'une note d'exécution (même conversion que hhmm).
pub(crate) fn exec_note_hhmm(at: DateTime<FixedOffset>) -> String {
    hhmm(at)
}

/// Id de commande raccourci pour les résumés (fix diag features
/// S5) : 8 premiers caractères plus ellipse si l'id est plus long.
pub(crate) fn short_cmd_id(id: &str) -> String {
    if id.chars().count() > 8 {
        let head: String = id.chars().take(8).collect();
        format!("{head}…")
    } else {
        id.to_string()
    }
}

/// Résumé peint d'un détail de note d'exécution (fix diag
/// features S5) : « commande {id} » devient « commande {id
/// court} » ; tout autre détail (info libre) reste inchangé.
/// L'id complet reste porté par le détail (survol, AccessKit).
pub(crate) fn exec_note_summary(detail: &str) -> String {
    match detail.strip_prefix("commande ") {
        Some(id) => format!("commande {}", short_cmd_id(id)),
        None => detail.to_string(),
    }
}

/// S2 : la copie de la sortie est toujours possible, sortie repliée ou
/// non (l'extrait copié est le même). Aucun état ne désactive Copier.
pub(crate) fn can_copy_output(_collapsed: bool) -> bool {
    true
}

/// S6 : la sortie est dépliée par défaut jusqu'à 4 lignes, repliée
/// au-delà (l'utilisateur peut toujours déplier).
pub(crate) fn output_default_open(excerpt: &str) -> bool {
    excerpt.lines().count() <= 4
}

/// S11 : l'expansion de la commande n'a de sens que si l'affichage une
/// ligne tronque (première ligne trop longue ou lignes suivantes).
pub(crate) fn needs_cmd_expand(cmd: &str) -> bool {
    let mut lines = cmd.lines().filter(|l| !l.trim().is_empty());
    match lines.next() {
        None => false,
        Some(first) => lines.next().is_some() || first.chars().count() > CMD_TRUNCATE_CHARS,
    }
}

/// Job de layout S14 partagé (même patron que ui_chat::bubble_body_job,
/// livré par T07) : coupure par le layout seul — frontière de mot, puis
/// ponctuation, puis caractère en dernier recours pour un token plus
/// large que la ligne (`break_anywhere = false`). Aucun caractère
/// inséré : la copie (bouton et sélection) garde le texte brut exact.
pub(crate) fn s14_job(
    text: &str,
    font: egui::FontId,
    color: egui::Color32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat::simple(font, color),
    );
    job.wrap.break_anywhere = false;
    job
}

/// Job S14 des détails SSH (T06) : la commande complète en monospace,
/// coupée par le layout seul (même patron que les commandes T03).
pub(crate) fn ssh_command_job(command: &str) -> egui::text::LayoutJob {
    s14_job(
        command,
        egui::FontId::new(crate::theme::SIZE_SECONDARY, egui::FontFamily::Monospace),
        crate::theme::TEXT,
    )
}
#[cfg(test)]
pub(crate) fn bubble_side(from_eve: bool) -> BubbleSide {
    ChatAuthor::of(from_eve).side()
}

/// Épaisseur du contour du Frame d'une bulle (ui_chat). egui l'ajoute à
/// l'allocation du Frame (2 x l'épaisseur), donc elle fait partie du padding.
/// Largeur du Frame d'une bulle : contenu mesuré (galley) + padding,
/// bornée pour que la RANGÉE entière (Frame + BUBBLE_CHROME_W)
/// tienne dans BUBBLE_MAX_FRAC du panneau (S8). Un message court
/// donne une bulle courte. Géométrie : tokens theme (N6).
pub(crate) fn bubble_width(measured: f32, panel: f32) -> f32 {
    let ceiling =
        (panel.max(0.0) * crate::theme::BUBBLE_MAX_FRAC - crate::theme::BUBBLE_CHROME_W).max(0.0);
    (measured.max(0.0) + crate::theme::BUBBLE_PAD_X).min(ceiling)
}

/// Méta visible d'une bulle : « HH:MM · il y a X » (S2 : plus de survol
/// indispensable). L'heure suit hhmm (heure locale T02).
pub(crate) fn bubble_meta(ts: DateTime<FixedOffset>, now: DateTime<Utc>) -> String {
    format!("{} · {}", hhmm(ts), relative_time(ts, now))
}

/// Décision de présence pour le badge (logique pure, testée) :
/// WebSocket en priorité, repli sur la fraîcheur du snapshot (ADR 0002).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PresenceKind {
    Online,
    Offline,
    Pending,
    NoData,
    Stale(String),
    Unknown,
}

pub(crate) fn presence_kind(
    chat_connected: bool,
    eve_online_ws: Option<bool>,
    snapshot: Option<&Snapshot>,
    now: DateTime<Utc>,
) -> PresenceKind {
    if chat_connected {
        return match eve_online_ws {
            Some(true) => PresenceKind::Online,
            Some(false) => PresenceKind::Offline,
            None => PresenceKind::Pending,
        };
    }
    match snapshot {
        None => PresenceKind::NoData,
        Some(snap) => match presence(snap.generated_at, now) {
            Presence::Online => PresenceKind::Online,
            Presence::Stale(_) => PresenceKind::Stale(
                snap.generated_at
                    .map(|g| relative_time(g, now))
                    .unwrap_or_default(),
            ),
            Presence::Unknown => PresenceKind::Unknown,
        },
    }
}

/// Catégorie visuelle du badge exécuteur + libellé (logique pure, testée).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExecKind {
    Ready,
    Running,
    Paused,
    Neutral,
}

pub(crate) fn executor_parts(status: &ExecStatus) -> (ExecKind, String) {
    let kind = match status {
        ExecStatus::Ready => ExecKind::Ready,
        ExecStatus::Running { .. } => ExecKind::Running,
        ExecStatus::PausedEveRun => ExecKind::Paused,
        ExecStatus::HeldByOther | ExecStatus::Disabled => ExecKind::Neutral,
    };
    (kind, format!("Exécuteur {}", status.label()))
}

/// Badge barre supérieure : les voies ne sont annoncées que si
/// le statut est actif ; un snapshot périmé (reçu après un
/// `Status` non actif) ne doit jamais repeupler le badge.
pub(crate) fn executor_badge_parts(
    status: &ExecStatus,
    lanes: Option<&LanesSnapshot>,
) -> (ExecKind, String) {
    let (kind, label) = executor_parts(status);
    match lanes.filter(|_| status.is_active()) {
        Some(snapshot) => (kind, format!("{label} · {}", lanes_active_label(snapshot))),
        None => (kind, label),
    }
}
/// Le bouton Envoyer est actif uniquement s'il y a du texte (après trim).
pub(crate) fn can_send(input: &str) -> bool {
    !input.trim().is_empty()
}

/// Hauteurs bornées T04 (M3) : résultat de `layout_heights`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LayoutHeights {
    pub(crate) cmds_max: f32,
    pub(crate) chat_h: f32,
    pub(crate) agents_max: f32,
    pub(crate) tasks_h: f32,
}

/// Bornes de hauteur pures (T04 M3). `avail` = budget des deux
/// défilements d'un panneau (l'appelant a déjà soustrait le chrome :
/// en-têtes, rangée de saisie). Règle : le chat garde `CHAT_MIN_H`
/// et les tâches `TASKS_MIN_H` ; commandes et agents cèdent d'abord
/// (leurs planchers nominaux tiennent dès que le budget le permet,
/// planchers absolus sinon).
///
/// Contrat en budget extrême : si `avail` < 208 (plancher absolu
/// commandes 48 + chat 160), la somme des deux hauteurs dépasse le
/// budget — priorité au chat, qui garde `CHAT_MIN_H`, et les
/// commandes gardent leur plancher de 48 ; le dépassement est
/// absorbé par les marges des réserves de chrome, puis par le bas
/// du panneau. Coin triple-erreur à 820x520 (erreur snapshot +
/// erreur commandes + erreur chat simultanées) : plancher 48 +
/// chat 160 + chrome (en-têtes, erreurs, saisie) dépassent le
/// budget central, la rangée de saisie peut alors être tronquée
/// en bas d'écran — état d'erreur transitoire assumé, le chat et
/// les planchers restent garantis (test
/// `fenetre_820_erreur_chat_coin_documente`).
pub(crate) fn layout_heights(avail: f32) -> LayoutHeights {
    // Plancher nominal CMDS_MIN_H tenu dès que le budget le permet ;
    // en budget serré, le chat gagne et les commandes cèdent.
    let cmds_floor = if avail >= crate::theme::CMDS_MIN_H + crate::theme::CHAT_RESERVE_H {
        crate::theme::CMDS_MIN_H
    } else {
        crate::theme::CMDS_FLOOR_H
    };
    let cmds_max = (avail - crate::theme::CHAT_RESERVE_H).max(cmds_floor);
    let chat_h = (avail - cmds_max).max(crate::theme::CHAT_MIN_H);
    let agents_max = (avail - crate::theme::TASKS_MIN_H).max(crate::theme::AGENTS_FLOOR_H);
    let tasks_h = (avail - agents_max).max(crate::theme::TASKS_MIN_H);
    LayoutHeights {
        cmds_max,
        chat_h,
        agents_max,
        tasks_h,
    }
}

/// Largeur de contenu bornée d'un défilement vertical (fix diag
/// features, patron `eve_zone`) : zone visible (clip) plafonnée à
/// la largeur disponible, barre de défilement déduite plus 2 px —
/// le contenu se replie avant le pouce, jamais dessous.
pub(crate) fn scroll_content_width(clip_w: f32, avail_w: f32, scroll_bar_w: f32) -> f32 {
    (clip_w.min(avail_w) - scroll_bar_w - 2.0).max(0.0)
}

// ---------------------------------------------------------------------------
// T10 F1 : système Eve — fraîcheur, seuils de jauges, sparkline, formats
// ---------------------------------------------------------------------------

/// Vue centrale affichée (spec ui-v5, Architecture d'écran) : Activité
/// (commandes Eve Run) ou Eve (système + panneau F3). Le chat reste
/// épinglé sous la zone de vue dans les deux cas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum CentralView {
    #[default]
    Activity,
    Eve,
}

// ---------------------------------------------------------------------------
// T12 F3a : panneau Eve — onglets, machine à états éditeur, recherche
// ---------------------------------------------------------------------------

/// Onglet du panneau Eve (spec F3a) : Settings (résumé + accès
/// édition), Configuration (éditeur des 7 fichiers), Outils &
/// Skills (inventaire en lecture).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum EveTab {
    #[default]
    Settings,
    Config,
    Tools,
    Console,
}

/// État de sauvegarde d'un éditeur de fichier de configuration.
/// Transitions pures testées (`dialogue_conflit_flux`) : aucun
/// écrasement silencieux — un conflit exige un choix explicite.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SaveState {
    Idle,
    Saving,
    /// Demande en file, application par Eve en attente (`pending`).
    WaitingApplication,
    Saved {
        backup: Option<String>,
    },
    Conflict {
        current_content: String,
        current_sha256: String,
        current_truncated: bool,
    },
    Error(String),
}

/// État d'un éditeur de fichier (T12 F3a) : tampon, contenu
/// chargé (référence « propre »), sha de base du chargement et
/// état de sauvegarde. Toute la logique est pure ; le rendu
/// (ui_eve) et l'envoi WS (main) ne font que l'appliquer.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EditorState {
    pub(crate) buffer: String,
    pub(crate) loaded: String,
    pub(crate) base_sha256: String,
    pub(crate) save: SaveState,
    pub(crate) pending_id: Option<String>,
    /// Contenu exact envoye par l'envoi en vol (snapshot pris
    /// dans `begin_save`/`begin_overwrite`) : a la reception
    /// `ok`, c'est lui qui devient `loaded`, jamais le tampon
    /// courant — une edition faite pendant l'aller-retour
    /// reste « modifie ».
    pub(crate) sent_snapshot: Option<String>,
    pub(crate) last_backup: Option<String>,
    pub(crate) truncated: bool,
}

impl EditorState {
    pub(crate) fn new(content: String, sha256: String, truncated: bool) -> Self {
        EditorState {
            buffer: content.clone(),
            loaded: content,
            base_sha256: sha256,
            save: SaveState::Idle,
            pending_id: None,
            sent_snapshot: None,
            last_backup: None,
            truncated,
        }
    }

    /// Modifié dès que le tampon diffère du contenu chargé.
    pub(crate) fn is_modified(&self) -> bool {
        self.buffer != self.loaded
    }

    /// Enregistrer actif : modifié, pas d'envoi en cours, pas de
    /// dialogue de conflit ouvert, fichier non tronqué.
    pub(crate) fn can_save(&self) -> bool {
        self.is_modified()
            && !self.truncated
            && !matches!(
                self.save,
                SaveState::Saving | SaveState::WaitingApplication | SaveState::Conflict { .. }
            )
    }

    /// Démarre un envoi : `Saving` + id en attente. Refusé si
    /// `can_save` est faux (pas de double envoi). Le snapshot
    /// du contenu envoye est memorise : le TextEdit reste
    /// editable pendant l'envoi sans risque de divergence.
    pub(crate) fn begin_save(&mut self, id: String) -> bool {
        if !self.can_save() {
            return false;
        }
        self.sent_snapshot = Some(self.buffer.clone());
        self.save = SaveState::Saving;
        self.pending_id = Some(id);
        true
    }

    /// Applique un résultat du bridge. Un résultat dont l'id ne
    /// correspond pas à l'envoi en attente est ignoré.
    pub(crate) fn apply_result(&mut self, result: &crate::data::EveFileWriteResult) -> bool {
        if self.pending_id.as_deref() != Some(result.id.as_str()) {
            return false;
        }
        // `pending` conserve id et snapshot (résultat final à
        // venir) ; les statuts finaux les consomment.
        let sent = if result.status == crate::data::EveWriteStatus::Pending {
            None
        } else {
            self.pending_id = None;
            self.sent_snapshot.take()
        };
        match result.status {
            crate::data::EveWriteStatus::Pending => {
                self.save = SaveState::WaitingApplication;
            }
            crate::data::EveWriteStatus::Ok => {
                // Seul le contenu reellement envoye devient le
                // contenu charge : une edition faite pendant
                // l'aller-retour reste « modifie » et Enregistrer
                // redevient actif (base = nouveau sha).
                self.loaded = sent.unwrap_or_else(|| self.buffer.clone());
                if let Some(sha) = &result.new_sha256 {
                    self.base_sha256 = sha.clone();
                }
                self.last_backup = result.backup_name.clone();
                self.save = SaveState::Saved {
                    backup: result.backup_name.clone(),
                };
            }
            crate::data::EveWriteStatus::Conflict => {
                // Defense en profondeur (le parse rejette deja) :
                // un conflit sans version VM complete ne doit
                // jamais ouvrir le dialogue — Recharger vers un
                // tampon vide ecraserait le fichier.
                match (&result.current_content, &result.current_sha256) {
                    (Some(content), Some(sha)) if !sha.is_empty() => {
                        self.save = SaveState::Conflict {
                            current_content: content.clone(),
                            current_sha256: sha.clone(),
                            current_truncated: result.current_truncated,
                        };
                    }
                    _ => {
                        self.save = SaveState::Error(
                            "conflit sans version VM complète — réessai possible.".to_string(),
                        );
                    }
                }
            }
            crate::data::EveWriteStatus::Error => {
                self.save = SaveState::Error(
                    result
                        .error
                        .clone()
                        .unwrap_or_else(|| "erreur d'écriture".to_string()),
                );
            }
        }
        true
    }

    /// Pas de réponse dans le délai de la phase (15 s en envoi,
    /// 10 min en attente d'application) : erreur explicite,
    /// tampon et base conservés, réessai possible.
    pub(crate) fn apply_timeout(&mut self) -> bool {
        let message = match self.save {
            SaveState::Saving => {
                "pas de réponse du bridge (15 s) — serveur/bridge à jour ? Réessai possible."
            }
            SaveState::WaitingApplication => {
                "application par Eve sans réponse (10 min) - réessai possible."
            }
            _ => return false,
        };
        self.pending_id = None;
        self.sent_snapshot = None;
        self.save = SaveState::Error(message.to_string());
        true
    }

    /// Envoi WS impossible (chat déconnecté) : même contrat que
    /// le timeout, en envoi comme en attente d'application
    /// (tout retrait de `save_pending` transite l'éditeur).
    pub(crate) fn apply_send_failed(&mut self) -> bool {
        if !matches!(self.save, SaveState::Saving | SaveState::WaitingApplication) {
            return false;
        }
        self.pending_id = None;
        self.sent_snapshot = None;
        self.save =
            SaveState::Error("envoi impossible : chat déconnecté — réessai possible.".to_string());
        true
    }

    /// Connexion WS perdue pendant un envoi ou une attente
    /// d'application : le serveur purge son suivi à la
    /// déconnexion, le résultat final ne pourra plus être
    /// relayé. Erreur immédiate plutôt que d'attendre le
    /// timeout ; le réessai est sûr (la re-vérification sha
    /// produira un conflit propre si Eve a appliqué
    /// entre-temps). Tampon et base conservés.
    pub(crate) fn apply_disconnected(&mut self) -> bool {
        let message = match self.save {
            SaveState::Saving => "connexion perdue pendant l'envoi - réessai possible.",
            SaveState::WaitingApplication => {
                "connexion perdue pendant l'attente - réessai possible."
            }
            _ => return false,
        };
        self.pending_id = None;
        self.sent_snapshot = None;
        self.save = SaveState::Error(message.to_string());
        true
    }

    /// Conflit -> Recharger la version VM : le tampon devient le
    /// contenu actuel, base mise à jour, éditeur propre.
    pub(crate) fn resolve_conflict_reload(&mut self) -> bool {
        let SaveState::Conflict {
            current_content,
            current_sha256,
            current_truncated,
        } = &self.save
        else {
            return false;
        };
        self.buffer = current_content.clone();
        self.loaded = current_content.clone();
        self.base_sha256 = current_sha256.clone();
        self.truncated = *current_truncated;
        self.save = SaveState::Idle;
        true
    }

    /// Conflit -> Écraser avec ma version : réémission avec
    /// `base_sha256 = current_sha256`. Retourne (contenu, base)
    /// à envoyer, et passe en `Saving` sous le nouvel id.
    pub(crate) fn begin_overwrite(&mut self, id: String) -> Option<(String, String)> {
        let SaveState::Conflict { current_sha256, .. } = &self.save else {
            return None;
        };
        self.base_sha256 = current_sha256.clone();
        self.sent_snapshot = Some(self.buffer.clone());
        self.save = SaveState::Saving;
        self.pending_id = Some(id);
        Some((self.buffer.clone(), self.base_sha256.clone()))
    }

    /// Conflit -> Annuler : dialogue fermé, modifications et base
    /// d'origine conservées (un nouvel Enregistrer reconflitera
    /// proprement si la VM n'a pas bougé).
    pub(crate) fn cancel_conflict(&mut self) -> bool {
        if !matches!(self.save, SaveState::Conflict { .. }) {
            return false;
        }
        self.save = SaveState::Idle;
        true
    }

    /// Synchronisation depuis un nouvel `eve-info` : un éditeur
    /// propre suit le contenu VM ; un éditeur modifié (ou en
    /// envoi/conflit) n'est jamais écrasé.
    pub(crate) fn sync_from_info(&mut self, content: String, sha256: String, truncated: bool) {
        if self.is_modified()
            || matches!(
                self.save,
                SaveState::Saving | SaveState::WaitingApplication | SaveState::Conflict { .. }
            )
        {
            return;
        }
        let sha_changed = sha256 != self.base_sha256;
        self.buffer = content.clone();
        self.loaded = content;
        self.base_sha256 = sha256;
        self.truncated = truncated;
        if sha_changed && matches!(self.save, SaveState::Saved { .. }) {
            self.save = SaveState::Idle;
        }
    }

    /// Recharger explicite (bouton) : reprend le contenu
    /// `eve-info` courant, modifications locales perdues.
    /// Refuse pendant un envoi ou un conflit (retourne `false`).
    pub(crate) fn force_reload(
        &mut self,
        content: String,
        sha256: String,
        truncated: bool,
    ) -> bool {
        // Jamais pendant un envoi en vol (le resultat doit
        // s'appliquer) ni pendant un conflit (le dialogue est
        // le seul chemin) : Recharger est refuse, etat intact.
        if matches!(
            self.save,
            SaveState::Saving | SaveState::WaitingApplication | SaveState::Conflict { .. }
        ) {
            return false;
        }
        self.buffer = content.clone();
        self.loaded = content;
        self.base_sha256 = sha256;
        self.truncated = truncated;
        self.pending_id = None;
        self.sent_snapshot = None;
        self.save = SaveState::Idle;
        true
    }
}

/// Resultat affiche par la console : la commande d'origine jointe
/// au resultat du bridge (le resultat WS ne porte pas la cmd).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ConsoleResult {
    pub(crate) cmd: String,
    pub(crate) exit: Option<i32>,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
    pub(crate) duration_ms: u64,
    pub(crate) truncated: bool,
    pub(crate) error: Option<String>,
}

/// Phase de la console VM. Aucun timeout (22/12/2026) : une
/// commande en cours n'est jamais coupee par un timer, seul le
/// bouton Arrêter l'arrete. `stopping` = annulation envoyee, en
/// attente du resultat ; `notice` = message visible sans quitter
/// Running (echec d'envoi de l'annulation). Apres un echec
/// d'envoi initial, rien n'est parti : aucun resultat accepte.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ConsolePhase {
    Idle,
    Running {
        id: String,
        cmd: String,
        started_at: DateTime<Utc>,
        stopping: bool,
        notice: Option<String>,
    },
    Done {
        result: ConsoleResult,
    },
    Error {
        message: String,
        cmd: String,
    },
}

/// Etat de la console VM : saisie conservee (reessai en un clic)
/// + machine a etats pure, horloge injectee (tests sans attente).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ConsoleState {
    pub(crate) input: String,
    pub(crate) phase: ConsolePhase,
}

impl Default for ConsoleState {
    fn default() -> Self {
        ConsoleState {
            input: String::new(),
            phase: ConsolePhase::Idle,
        }
    }
}

impl ConsoleState {
    pub(crate) fn is_running(&self) -> bool {
        matches!(self.phase, ConsolePhase::Running { .. })
    }

    /// Executer actif : saisie non vide et aucune execution en
    /// cours (spec F3b).
    pub(crate) fn can_execute(&self) -> bool {
        !self.input.trim().is_empty() && !self.is_running()
    }

    /// Demarre une execution : passe en Running (heure de debut
    /// pour le temps ecoule, aucune echeance) et retourne la
    /// commande a envoyer. Refuse si `can_execute` est faux.
    pub(crate) fn begin(&mut self, id: String, now: DateTime<Utc>) -> Option<String> {
        if !self.can_execute() {
            return None;
        }
        let cmd = self.input.clone();
        self.phase = ConsolePhase::Running {
            id,
            cmd: cmd.clone(),
            started_at: now,
            stopping: false,
            notice: None,
        };
        Some(cmd)
    }

    /// Arrêter actif : uniquement pendant Running, hors arret
    /// deja demande.
    pub(crate) fn can_stop(&self) -> bool {
        matches!(
            self.phase,
            ConsolePhase::Running {
                stopping: false,
                ..
            }
        )
    }

    /// Demande l'arret : passe en « Arrêt en cours… » et retourne
    /// l'id a annuler. Refuse hors Running ou deja en arret.
    pub(crate) fn request_stop(&mut self) -> Option<String> {
        let ConsolePhase::Running {
            id,
            stopping,
            notice,
            ..
        } = &mut self.phase
        else {
            return None;
        };
        if *stopping {
            return None;
        }
        *stopping = true;
        *notice = None;
        Some(id.clone())
    }

    /// Applique un resultat du bridge (y compris « arrêtée »).
    /// Accepte en Running, arret demande ou non, meme id ; tout
    /// id etranger est ignore.
    pub(crate) fn apply_result(&mut self, result: &crate::data::EveCommandResult) -> bool {
        let cmd = match &self.phase {
            ConsolePhase::Running { id, cmd, .. } if id == &result.id => cmd.clone(),
            _ => return false,
        };
        self.phase = ConsolePhase::Done {
            result: ConsoleResult {
                cmd,
                exit: result.exit,
                stdout: result.stdout.clone(),
                stderr: result.stderr.clone(),
                duration_ms: result.duration_ms,
                truncated: result.truncated,
                error: result.error.clone(),
            },
        };
        true
    }

    /// Deconnexion WS pendant un arret demande : l'annulation
    /// n'a pas abouti, retour Running reactif + notice explicite
    /// (bouton Arrêter repart apres reconnexion, le serveur
    /// rebind l'id au cancel). Hors arret en cours : inchange.
    pub(crate) fn apply_disconnected(&mut self) -> bool {
        let ConsolePhase::Running {
            stopping, notice, ..
        } = &mut self.phase
        else {
            return false;
        };
        if !*stopping {
            return false;
        }
        *stopping = false;
        *notice = Some(
            "déconnexion pendant l'arrêt : arrêt non abouti - la commande continue peut-être, réessaie Arrêter après reconnexion."
                .to_string(),
        );
        true
    }

    /// Reconciliation historique : resultat arrive pendant une
    /// deconnexion, retrouve par id dans l'historique charge :
    /// transition Done (badge selon exit/error). Sans id
    /// correspondant ou hors Running : inchange.
    pub(crate) fn apply_history(
        &mut self,
        history: &[crate::data::EveCommandHistoryEntry],
    ) -> bool {
        let ConsolePhase::Running { id, .. } = &self.phase else {
            return false;
        };
        let Some(entry) = history.iter().find(|e| &e.id == id) else {
            return false;
        };
        let result = crate::data::EveCommandResult {
            id: entry.id.clone(),
            exit: entry.exit,
            stdout: entry.stdout.clone(),
            stderr: entry.stderr.clone(),
            duration_ms: entry.duration_ms,
            truncated: entry.truncated,
            error: entry.error.clone(),
        };
        self.apply_result(&result)
    }

    /// Envoi WS impossible (chat deconnecte), meme id. Pendant
    /// un arret demande, c'est l'annulation qui n'est pas partie :
    /// retour Running, bouton reactif, message explicite (la
    /// commande continue cote VM). Sinon c'est l'envoi initial :
    /// erreur, aucun resultat tardif accepte (rien n'est parti).
    pub(crate) fn apply_send_failed(&mut self, id: &str) -> bool {
        let ConsolePhase::Running {
            id: running,
            cmd,
            stopping,
            notice,
            ..
        } = &mut self.phase
        else {
            return false;
        };
        if running != id {
            return false;
        }
        if *stopping {
            *stopping = false;
            *notice = Some(
                "arrêt non envoyé : chat déconnecté — la commande continue, réessaie Arrêter."
                    .to_string(),
            );
            return true;
        }
        let cmd = cmd.clone();
        self.phase = ConsolePhase::Error {
            message: "envoi impossible : chat déconnecté — réessai possible.".to_string(),
            cmd,
        };
        true
    }
}

/// Duree lisible : « 123 ms », « 1,2 s », « 1 min 05 s ».
pub(crate) fn format_duration_ms(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        format!("{},{:01} s", ms / 1000, (ms % 1000) / 100)
    } else {
        format!("{} min {:02} s", ms / 60_000, (ms % 60_000) / 1000)
    }
}

/// Nature du badge d'un resultat console (couleur cote rendu).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConsoleBadgeKind {
    Success,
    Failure,
    Stopped,
    Timeout,
    Error,
}

/// Seul endroit qui teste « arrêtée » (badges direct et
/// historique, via delegation).
fn stopped_error(error: Option<&str>) -> bool {
    matches!(error, Some(e) if e.contains("arrêtée"))
}

pub(crate) fn console_badge_kind(exit: Option<i32>, error: Option<&str>) -> ConsoleBadgeKind {
    match exit {
        Some(0) => ConsoleBadgeKind::Success,
        Some(_) => ConsoleBadgeKind::Failure,
        // « arrêtée » avant timeout/erreur generique ; le cas
        // timeout ne sert plus qu'aux anciennes donnees.
        None if stopped_error(error) => ConsoleBadgeKind::Stopped,
        None => match error {
            Some(e) if e.contains("timeout") => ConsoleBadgeKind::Timeout,
            _ => ConsoleBadgeKind::Error,
        },
    }
}

/// Libelle du badge d'un resultat console (spec F3b).
pub(crate) fn console_badge_label(exit: Option<i32>, error: Option<&str>) -> String {
    match exit {
        Some(0) => "Succès · code 0".to_string(),
        Some(code) => format!("Échec · code {code}"),
        None => match console_badge_kind(exit, error) {
            ConsoleBadgeKind::Stopped => "Arrêtée".to_string(),
            ConsoleBadgeKind::Timeout => "Timeout".to_string(),
            _ => "Erreur".to_string(),
        },
    }
}

/// Libelle du badge d'une ligne d'historique : memes regles
/// que le direct (`console_badge_label`), seul cas special
/// historique exit/error absents (anciennes lignes) = « Sans
/// code ».
pub(crate) fn history_badge_label(exit: Option<i32>, error: Option<&str>) -> String {
    if exit.is_none() && error.is_none() {
        return "Sans code".to_string();
    }
    console_badge_label(exit, error)
}

pub(crate) fn history_badge_kind(exit: Option<i32>, error: Option<&str>) -> ConsoleBadgeKind {
    if exit.is_none() && error.is_none() {
        return ConsoleBadgeKind::Timeout;
    }
    console_badge_kind(exit, error)
}

/// Commande affichee sur une ligne (historique) : premiere
/// ligne, tronquee a `max_chars` caracteres, « ... » si coupe
/// ou si la commande est multiligne.
pub(crate) fn console_cmd_label(cmd: &str, max_chars: usize) -> String {
    let mut lines = cmd.lines();
    let first = lines.next().unwrap_or("");
    let multiline = lines.next().is_some();
    if first.chars().count() > max_chars {
        let cut: String = first.chars().take(max_chars).collect();
        format!("{cut}...")
    } else if multiline {
        format!("{first}...")
    } else {
        first.to_string()
    }
}

/// Secondes ecoulees depuis le debut, bornees a zero.
pub(crate) fn console_elapsed_secs(started_at: DateTime<Utc>, now: DateTime<Utc>) -> i64 {
    (now - started_at).num_seconds().max(0)
}

/// Heure d'une ligne d'historique (heure du serveur, deja en
/// fuseau local cote PC) ; « heure inconnue » sans ts lisible.
pub(crate) fn console_history_time_label(ts: Option<DateTime<FixedOffset>>) -> String {
    match ts {
        Some(ts) => ts.format("%H:%M:%S").to_string(),
        None => "heure inconnue".to_string(),
    }
}

/// Égalité de caractères insensible à la casse (expansions
/// minuscules comparées, accents conservés).
fn chars_eq_ignore_case(a: char, b: char) -> bool {
    a.to_lowercase().eq(b.to_lowercase())
}

/// Recherche d'occurrences dans l'éditeur (T12 F3a) : positions
/// en octets (frontières de caractère), insensible à la casse,
/// sans chevauchement. Aiguille vide -> aucune occurrence.
pub(crate) fn search_occurrences(haystack: &str, needle: &str) -> Vec<usize> {
    let needle_chars: Vec<char> = needle.chars().collect();
    if needle_chars.is_empty() {
        return Vec::new();
    }
    let hay: Vec<(usize, char)> = haystack.char_indices().collect();
    let mut positions = Vec::new();
    let mut i = 0;
    while i + needle_chars.len() <= hay.len() {
        let matches = needle_chars
            .iter()
            .enumerate()
            .all(|(j, n)| chars_eq_ignore_case(hay[i + j].1, *n));
        if matches {
            positions.push(hay[i].0);
            i += needle_chars.len();
        } else {
            i += 1;
        }
    }
    positions
}

/// Occurrence suivante après le curseur (bouclage en début).
pub(crate) fn next_occurrence(positions: &[usize], cursor_byte: usize) -> Option<usize> {
    positions
        .iter()
        .find(|p| **p > cursor_byte)
        .copied()
        .or_else(|| positions.first().copied())
}

/// Occurrence précédente avant le curseur (bouclage en fin).
pub(crate) fn prev_occurrence(positions: &[usize], cursor_byte: usize) -> Option<usize> {
    positions
        .iter()
        .rev()
        .find(|p| **p < cursor_byte)
        .copied()
        .or_else(|| positions.last().copied())
}

/// Compteur d'occurrences affiché (« n occurrence(s) »).
pub(crate) fn occurrence_label(count: usize) -> String {
    format!("{count} occurrence(s)")
}

/// Sha court (8 caractères) pour le sélecteur de fichiers.
pub(crate) fn sha_short(sha256: &str) -> &str {
    let end = sha256
        .char_indices()
        .nth(8)
        .map(|(i, _)| i)
        .unwrap_or(sha256.len());
    &sha256[..end]
}

/// Taille lisible (o / Kio / Mio, virgule décimale).
pub(crate) fn format_size_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} o")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} Kio", bytes as f64 / 1024.0).replace('.', ",")
    } else {
        format!("{:.1} Mio", bytes as f64 / (1024.0 * 1024.0)).replace('.', ",")
    }
}

/// Filtre texte des listes Outils & Skills : sous-chaîne
/// insensible à la casse, filtre vide = tout passe.
pub(crate) fn eve_text_matches(haystack: &str, needle: &str) -> bool {
    let needle = needle.trim();
    needle.is_empty() || haystack.to_lowercase().contains(&needle.to_lowercase())
}

/// Fraîcheur des données système, comparée sur des instants parsés
/// depuis `generated_at` (jamais sur des chaînes) : frais <= 15 s,
/// ancien <= 60 s (badge ambre), silencieux au-delà (mention bridge),
/// inconnu si `generated_at` est absent/illisible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SystemFreshness {
    Fresh,
    Old,
    Silent,
    Unknown,
}

/// Âge des données système en secondes (>= 0), depuis l'instant parsé.
pub(crate) fn system_age_secs(
    generated_at: Option<DateTime<FixedOffset>>,
    now: DateTime<Utc>,
) -> Option<i64> {
    generated_at.map(|gen| {
        now.signed_duration_since(gen.with_timezone(&Utc))
            .num_seconds()
            .max(0)
    })
}

pub(crate) fn system_freshness(
    generated_at: Option<DateTime<FixedOffset>>,
    now: DateTime<Utc>,
) -> SystemFreshness {
    match system_age_secs(generated_at, now) {
        None => SystemFreshness::Unknown,
        Some(age) if age <= 15 => SystemFreshness::Fresh,
        Some(age) if age <= 60 => SystemFreshness::Old,
        Some(_) => SystemFreshness::Silent,
    }
}

/// Teinte d'une jauge : le chiffre reste toujours affiché à côté
/// (jamais la couleur seule).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GaugeTone {
    Accent,
    Amber,
    Red,
}

/// Seuils CPU/disque/swap : < 85 accent, 85-94 ambre, >= 95 rouge.
pub(crate) fn gauge_tone(pct: f64) -> GaugeTone {
    if !pct.is_finite() || pct < 85.0 {
        GaugeTone::Accent
    } else if pct < 95.0 {
        GaugeTone::Amber
    } else {
        GaugeTone::Red
    }
}

/// Teinte RAM : suit la pression réelle (`ram_pressure_alert` du
/// bridge : disponible < 10 % ET PSI mémoire > 5 %), jamais les
/// seuils 85/95 — une VM balloon affiche ~69 % sans pression.
pub(crate) fn ram_tone(pressure_alert: bool) -> GaugeTone {
    if pressure_alert {
        GaugeTone::Amber
    } else {
        GaugeTone::Accent
    }
}

/// Capacité de l'historique sparkline : 40 échantillons (~2 min à 3 s).
pub(crate) const SPARK_CAPACITY: usize = 40;

/// Anneau d'historique sparkline, ordre chronologique. Un même
/// échantillon (même clé `generated_at`) n'est jamais poussé deux fois ;
/// une valeur absente (premier tick CPU null) ne pousse rien.
#[derive(Debug, Clone, Default)]
pub(crate) struct SparkHistory {
    samples: std::collections::VecDeque<f64>,
    last_key: Option<i64>,
}

impl SparkHistory {
    pub(crate) fn push(&mut self, key: Option<i64>, value: Option<f64>) {
        let Some(value) = value.filter(|v| v.is_finite()) else {
            return;
        };
        if key.is_some() && key == self.last_key {
            return;
        }
        self.last_key = key;
        self.samples.push_back(value.clamp(0.0, 100.0));
        while self.samples.len() > SPARK_CAPACITY {
            self.samples.pop_front();
        }
    }

    pub(crate) fn values(&self) -> Vec<f64> {
        self.samples.iter().copied().collect()
    }
}

/// Compteur d'alerte de la vue Activité : commandes en échec
/// visibles et agents en échec ou bloqués. Porte le badge rouge
/// sur « Activité » pour qu'aucune alerte ne devienne invisible
/// depuis la vue Eve (alignement superviseur 21/12 : un agent
/// bloqué exige attention, comme dans les filtres T11).
pub(crate) fn compteur_alerte_activite(commands: &[CommandRun], agents: &[Agent]) -> usize {
    let cmds = commands
        .iter()
        .filter(|c| matches!(c.state, CmdState::Failed(_)))
        .count();
    let ags = agents
        .iter()
        .filter(|a| matches!(a.status, AgentStatus::Failed | AgentStatus::Blocked))
        .count();
    cmds + ags
}

/// Alias spec (Architecture d'écran : `activity_alert_count`).
pub(crate) fn activity_alert_count(commands: &[CommandRun], agents: &[Agent]) -> usize {
    compteur_alerte_activite(commands, agents)
}

/// Libellé du compte d'alertes Activité (fix diag features S2) :
/// même texte au survol de la pastille et dans l'arbre AccessKit,
/// pour que le compte reste lisible au lecteur d'écran depuis la
/// vue Eve.
pub(crate) fn activity_alert_label(count: usize) -> String {
    format!("{count} alerte(s) dans Activité (échec ou blocage)")
}

/// Pourcentage entier : « 69 % ».
pub(crate) fn format_pct(pct: f64) -> String {
    format!("{} %", pct.clamp(0.0, 100.0).round() as i64)
}

/// Pourcentage à 1 décimale (virgule) : « 68,7 % ».
pub(crate) fn format_pct1(pct: f64) -> String {
    format!("{:.1} %", pct.clamp(0.0, 100.0)).replace('.', ",")
}

/// Taille en kio -> « 1,6 Gio » / « 375 Mio » / « 12 kio ».
pub(crate) fn format_kb(kb: u64) -> String {
    if kb >= 1024 * 1024 {
        format!("{:.1} Gio", kb as f64 / 1048576.0).replace('.', ",")
    } else if kb >= 1024 {
        format!("{} Mio", (kb as f64 / 1024.0).round() as u64)
    } else {
        format!("{kb} kio")
    }
}

/// Taille en octets -> « 7,5 Gio » / « 620 Mio » / « 12 kio ».
pub(crate) fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.1} Gio", bytes as f64 / 1073741824.0).replace('.', ",")
    } else if bytes >= 1024 * 1024 {
        format!("{} Mio", (bytes as f64 / 1048576.0).round() as u64)
    } else if bytes >= 1024 {
        format!("{} kio", (bytes as f64 / 1024.0).round() as u64)
    } else {
        format!("{bytes} o")
    }
}

/// Uptime : « 45 s », « 12 min », « 1 h 24 min », « 2 j 4 h 12 min ».
pub(crate) fn format_uptime(secs: u64) -> String {
    let days = secs / 86400;
    let hours = (secs % 86400) / 3600;
    let mins = (secs % 3600) / 60;
    if days > 0 {
        format!("{days} j {hours} h {mins} min")
    } else if hours > 0 {
        format!("{hours} h {mins:02} min")
    } else if mins > 0 {
        format!("{mins} min")
    } else {
        format!("{secs} s")
    }
}

/// Load average à 2 décimales (virgule) : « 0,78 ». Un load
/// négatif ou non fini (snapshot adverse) est borné à 0.
pub(crate) fn format_load(value: f64) -> String {
    let value = if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    };
    format!("{value:.2}").replace('.', ",")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Local, TimeZone};

    #[test]
    fn pulse_figee_si_reduced_motion() {
        for t in [0.0, 0.3, 1.7, 42.0, 1000.0] {
            assert_eq!(pulse_at(t, true), crate::theme::PULSE_STATIC, "t={t}");
        }
        assert_eq!(crate::theme::PULSE_STATIC, 0.85);
        let mut min = f32::MAX;
        let mut max = f32::MIN;
        for i in 0..200 {
            let v = pulse_at(i as f64 * 0.05, false);
            assert!((0.1..=1.0).contains(&v), "pulse hors [0.1,1.0] : {v}");
            min = min.min(v);
            max = max.max(v);
        }
        assert!(max - min > 0.5, "la pulsation doit osciller : {min}..{max}");
    }

    #[test]
    fn transitions_instantanees_si_reduced() {
        assert_eq!(animation_time(true), 0.0);
        assert_eq!(animation_time(false), crate::theme::ANIM_TIME);
    }

    #[test]
    fn repaint_1s_si_reduced() {
        use std::time::Duration as StdDuration;
        assert_eq!(repaint_interval(true, true), StdDuration::from_secs(1));
        assert_eq!(repaint_interval(true, false), StdDuration::from_millis(50));
        assert_eq!(repaint_interval(false, true), StdDuration::from_secs(1));
        assert_eq!(repaint_interval(false, false), StdDuration::from_secs(1));
    }

    fn agent(name: &str, status: AgentStatus, started: Option<DateTime<FixedOffset>>) -> Agent {
        Agent {
            name: name.into(),
            task: "tâche".into(),
            status,
            started_at: started,
            progress: String::new(),
            kind: crate::data::AgentKind::Agent,
            parent: None,
            command: None,
            worktree: None,
            branch: None,
            exit_code: None,
            duration_s: None,
            ssh_id: None,
            machine: None,
        }
    }

    #[test]
    fn hauteur_chat_garantie() {
        // T04 M3 : le chat garde CHAT_MIN_H, les commandes cedent.
        for avail in [300.0_f32, 430.0, 800.0] {
            let lh = layout_heights(avail);
            assert!(
                lh.chat_h >= crate::theme::CHAT_MIN_H,
                "avail={avail} chat={}",
                lh.chat_h
            );
            assert_eq!(
                lh.cmds_max,
                (avail - crate::theme::CHAT_RESERVE_H).max(crate::theme::CMDS_MIN_H),
                "avail={avail}"
            );
        }
        // Budget serre (820x520 avec notes/statut) : le chat gagne,
        // les commandes descendent sous leur plancher nominal.
        let lh = layout_heights(229.0);
        assert_eq!(lh.chat_h, crate::theme::CHAT_MIN_H);
        assert_eq!(lh.cmds_max, 69.0);
        assert!(lh.cmds_max >= crate::theme::CMDS_FLOOR_H);
    }

    #[test]
    fn hauteurs_agents_taches() {
        // T04 M3 : la zone agents laisse TASKS_MIN_H aux taches.
        for avail in [300.0_f32, 430.0, 800.0] {
            let lh = layout_heights(avail);
            assert!(
                lh.tasks_h >= crate::theme::TASKS_MIN_H,
                "avail={avail} taches={}",
                lh.tasks_h
            );
            assert_eq!(
                lh.agents_max,
                (avail - crate::theme::TASKS_MIN_H).max(crate::theme::AGENTS_FLOOR_H),
                "avail={avail}"
            );
        }
    }

    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn bornes_panneau_lateral() {
        // T04 M3 : tokens 320/560 coherents, defaut 450 conserve.
        assert_eq!(crate::theme::PANEL_MIN_W, 320.0);
        assert_eq!(crate::theme::PANEL_MAX_W, 560.0);
        assert_eq!(crate::theme::PANEL_DEFAULT_W, 450.0);
        assert!(crate::theme::PANEL_MIN_W < crate::theme::PANEL_DEFAULT_W);
        assert!(crate::theme::PANEL_DEFAULT_W < crate::theme::PANEL_MAX_W);
        assert_eq!(crate::theme::CHAT_MIN_H, 160.0);
        assert_eq!(crate::theme::TASKS_MIN_H, 120.0);
        assert_eq!(crate::theme::CMDS_MIN_H, 120.0);
    }

    #[test]
    fn slots_badges_couvre_les_bascules() {
        // T04 S3 (correctif review Standards) : chaque slot couvre TOUS
        // les textes de bascule réels de sa famille, mesurés avec le
        // job du rendu (badges : RichText strong SIZE_META, cf.
        // `widgets::draw_badge`) + chrome pilule mesuré 33 px (marges
        // 16 + icône 11 + espacement 4 + contour 2) + marge 4 px. La
        // largeur réellement rendue par `draw_badge` est assertée en
        // plus, ainsi que le bouton Activer/Désactiver, l'en-tête Chat
        // (compteur libellé « 999 messages ») et l'indicateur « Eve écrit… » rendus.
        const CHROME: f32 = 33.0;
        const MARGIN: f32 = 4.0;
        let ctx = egui::Context::default();
        crate::theme::apply_style(&ctx);
        // (famille, texte, largeur strong, largeur rendue, slot)
        let mut badges: Vec<(&str, String, f32, f32, f32)> = Vec::new();
        let mut toggle_w = 0.0_f32;
        let mut header_w = 0.0_f32;
        let mut typing_w = 0.0_f32;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(2400.0, 900.0),
            )),
            ..Default::default()
        };
        // Deux frames : la première installe polices et états.
        for _ in 0..2 {
            badges.clear();
            let _ = ctx.run(input.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let strong_w = |ui: &egui::Ui, t: &str| -> f32 {
                        let wt = egui::WidgetText::from(
                            egui::RichText::new(t)
                                .size(crate::theme::SIZE_META)
                                .strong(),
                        );
                        let job = wt.into_layout_job(
                            ui.style(),
                            egui::FontSelection::Default,
                            egui::Align::Min,
                        );
                        ui.fonts(|f| f.layout_job((*job).clone()).size().x)
                    };
                    let mut measure = |ui: &mut egui::Ui,
                                       fam: &'static str,
                                       badge: &crate::theme::Badge,
                                       slot: f32| {
                        let sw = strong_w(ui, &badge.text);
                        let rendered = ui
                            .scope(|ui| crate::widgets::draw_badge(ui, badge, 0.5))
                            .response
                            .rect
                            .width();
                        badges.push((fam, badge.text.clone(), sw, rendered, slot));
                    };
                    let presences = [
                        PresenceKind::Online,
                        PresenceKind::Offline,
                        PresenceKind::Pending,
                        PresenceKind::NoData,
                        PresenceKind::Stale("il y a 59 s".to_string()),
                        PresenceKind::Stale("il y a 59 min".to_string()),
                        PresenceKind::Stale("il y a 23 h".to_string()),
                        PresenceKind::Stale("il y a 365 j".to_string()),
                        PresenceKind::Stale("il y a 999 j".to_string()),
                        PresenceKind::Stale("à l'instant".to_string()),
                        PresenceKind::Unknown,
                    ];
                    for kind in &presences {
                        let badge = crate::theme::presence_badge(kind);
                        measure(ui, "presence", &badge, crate::theme::SLOT_PRESENCE_W);
                    }
                    for connected in [true, false] {
                        let badge = crate::theme::chat_badge(connected);
                        measure(ui, "chat", &badge, crate::theme::SLOT_CHAT_W);
                    }
                    let statuses = [
                        ExecStatus::Ready,
                        ExecStatus::Running {
                            id: "1".into(),
                            cmd: "x".into(),
                        },
                        ExecStatus::PausedEveRun,
                        ExecStatus::HeldByOther,
                        ExecStatus::Disabled,
                    ];
                    for status in &statuses {
                        let (kind, label) = executor_parts(status);
                        let badge = crate::theme::executor_badge(kind, &label);
                        measure(ui, "exec", &badge, crate::theme::SLOT_EXEC_W);
                    }
                    toggle_w = ui
                        .button(exec_toggle_label(false))
                        .rect
                        .width()
                        .max(toggle_w);
                    toggle_w = ui
                        .button(exec_toggle_label(true))
                        .rect
                        .width()
                        .max(toggle_w);
                    for count in [9_usize, 100, 999] {
                        let w = ui
                            .scope(|ui| {
                                crate::widgets::section_header(
                                    ui,
                                    "Chat",
                                    &chat_counter_label(count),
                                )
                            })
                            .response
                            .rect
                            .width();
                        header_w = header_w.max(w);
                    }
                    typing_w = ui
                        .scope(|ui| {
                            ui.label(
                                egui::RichText::new("Eve écrit…")
                                    .size(crate::theme::SIZE_SECONDARY),
                            );
                        })
                        .response
                        .rect
                        .width();
                });
            });
        }
        let mut failures: Vec<String> = Vec::new();
        for (fam, text, strong, rendered, slot) in &badges {
            let needed = strong + CHROME + MARGIN;
            if *slot < needed {
                failures.push(format!(
                    "{fam} {text:?} strong={strong:.2} +chrome {CHROME} +marge {MARGIN} = {needed:.2} > slot {slot}"
                ));
            }
            if *slot < *rendered {
                failures.push(format!("{fam} {text:?} rendu={rendered:.2} > slot {slot}"));
            }
        }
        if crate::theme::SLOT_TOGGLE_W < toggle_w + MARGIN {
            failures.push(format!(
                "toggle bouton={toggle_w:.2} +marge {MARGIN} > slot {}",
                crate::theme::SLOT_TOGGLE_W
            ));
        }
        if crate::theme::SLOT_CHAT_HEADER_W < header_w + MARGIN {
            failures.push(format!(
                "en-tete Chat={header_w:.2} +marge {MARGIN} > slot {}",
                crate::theme::SLOT_CHAT_HEADER_W
            ));
        }
        if crate::theme::SLOT_TYPING_W < typing_w + MARGIN {
            failures.push(format!(
                "typing={typing_w:.2} +marge {MARGIN} > slot {}",
                crate::theme::SLOT_TYPING_W
            ));
        }
        assert!(
            failures.is_empty(),
            "slots insuffisants:\n{}",
            failures.join("\n")
        );
    }
    #[test]
    fn sections_numerotees_dans_l_ordre() {
        let agents = vec![
            agent("alpha", AgentStatus::Running, None),
            agent("beta", AgentStatus::Done, None),
            agent("gamma", AgentStatus::Failed, None),
        ];
        let groups = group_agents(&agents);
        assert_eq!(groups.workers.len(), 3);
        assert_eq!(groups.workers[0].number, 1);
        assert_eq!(groups.workers[0].agent.name, "alpha");
        assert_eq!(groups.workers[1].number, 2);
        assert_eq!(groups.workers[2].number, 3);
        assert!(groups.orphan_ssh.is_empty());
    }

    fn ssh(name: &str, parent: Option<&str>, status: AgentStatus) -> Agent {
        Agent {
            kind: crate::data::AgentKind::Ssh,
            parent: parent.map(|s| s.to_string()),
            command: Some("ping -n 20 127.0.0.1".into()),
            ..agent(name, status, None)
        }
    }

    #[test]
    fn groupement_ssh_parent_et_orphelines() {
        let agents = vec![
            agent("W1", AgentStatus::Running, None),
            ssh("a", Some("W1"), AgentStatus::Running),
            ssh("b", None, AgentStatus::Done),
            agent("W2", AgentStatus::Done, None),
            ssh("c", Some("Inconnu"), AgentStatus::Failed),
            ssh("d", Some("W2"), AgentStatus::Done),
        ];
        let groups = group_agents(&agents);
        assert_eq!(groups.workers.len(), 2);
        assert_eq!(groups.workers[0].number, 1);
        assert_eq!(groups.workers[0].agent.name, "W1");
        assert_eq!(groups.workers[0].ssh.len(), 1);
        assert_eq!(groups.workers[0].ssh[0].name, "a");
        assert_eq!(groups.workers[1].number, 2);
        assert_eq!(groups.workers[1].ssh[0].name, "d");
        let orphelines: Vec<&str> = groups.orphan_ssh.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(orphelines, vec!["b", "c"]);
        assert!(group_agents(&[]).workers.is_empty());
        let que_ssh = vec![ssh("x", None, AgentStatus::Running)];
        let g = group_agents(&que_ssh);
        assert!(g.workers.is_empty());
        assert_eq!(g.orphan_ssh.len(), 1);
    }

    #[test]
    fn resume_ssh_tronque_et_repli() {
        let mut a = ssh("s", None, AgentStatus::Running);
        assert_eq!(ssh_summary(&a), "ping -n 20 127.0.0.1");
        a.command = Some("x".repeat(200));
        let out = ssh_summary(&a);
        assert_eq!(out.chars().count(), SSH_SUMMARY_CHARS);
        assert!(out.ends_with('\u{2026}'));
        a.command = None;
        assert_eq!(ssh_summary(&a), "tâche");
        a.task = String::new();
        assert_eq!(ssh_summary(&a), "");
    }

    #[test]
    fn durees_ssh_honnetes() {
        assert_eq!(format_duration_secs(0), "0 s");
        assert_eq!(format_duration_secs(42), "42 s");
        assert_eq!(format_duration_secs(95), "1 min 35 s");
        assert_eq!(format_duration_secs(3725), "1 h 02");
        let started = FixedOffset::east_opt(3600)
            .unwrap()
            .with_ymd_and_hms(2026, 12, 20, 23, 0, 0)
            .unwrap();
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 22, 3, 20).unwrap();
        let mut a = ssh("s", None, AgentStatus::Running);
        a.started_at = Some(started);
        assert_eq!(
            ssh_duration_label(&a, now),
            Some("depuis 3 min 20 s".to_string())
        );
        a.status = AgentStatus::Done;
        a.duration_s = Some(95);
        assert_eq!(ssh_duration_label(&a, now), Some("1 min 35 s".to_string()));
        a.duration_s = None;
        assert_eq!(ssh_duration_label(&a, now), None);
    }

    #[test]
    fn puces_et_meta_ssh() {
        let started = FixedOffset::east_opt(3600)
            .unwrap()
            .with_ymd_and_hms(2026, 12, 20, 23, 0, 0)
            .unwrap();
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 22, 3, 20).unwrap();
        let heure_locale = started.with_timezone(&Local).format("%H:%M").to_string();
        let mut a = ssh("s", None, AgentStatus::Failed);
        a.started_at = Some(started);
        a.worktree = Some("Ytap-w1".into());
        a.branch = Some("test-w1".into());
        a.exit_code = Some(3);
        a.duration_s = Some(42);
        a.machine = Some("PC-EXEMPLE".into());
        assert_eq!(
            ssh_chips(&a),
            vec![
                "worktree Ytap-w1".to_string(),
                "branche test-w1".to_string(),
                "PC-EXEMPLE".to_string()
            ]
        );
        assert_eq!(
            ssh_meta_label(&a, now),
            format!("démarré {heure_locale} · durée 42 s · code 3")
        );
        a.status = AgentStatus::Running;
        a.exit_code = None;
        a.duration_s = None;
        assert_eq!(
            ssh_meta_label(&a, now),
            format!("démarré {heure_locale} · depuis 3 min 20 s")
        );
        let nu = ssh("s", None, AgentStatus::Done);
        assert_eq!(ssh_chips(&nu), Vec::<String>::new());
        let mut vide = ssh("s", None, AgentStatus::Done);
        vide.machine = Some(String::new());
        assert_eq!(ssh_chips(&vide), Vec::<String>::new());
        let mut blancs = ssh("s", None, AgentStatus::Done);
        blancs.worktree = Some(String::new());
        blancs.branch = Some("   ".into());
        blancs.machine = Some(" PC-EXEMPLE ".into());
        assert_eq!(ssh_chips(&blancs), vec!["PC-EXEMPLE".to_string()]);
        assert_eq!(ssh_meta_label(&nu, now), "");
    }
    #[test]
    fn cle_worker_stable_sans_le_rang() {
        // La clé d'expansion suit le worker, pas son numéro d'affichage.
        let debut = FixedOffset::east_opt(3600)
            .unwrap()
            .with_ymd_and_hms(2026, 12, 20, 23, 0, 0)
            .unwrap();
        let agents = vec![
            agent("alpha", AgentStatus::Running, Some(debut)),
            agent("beta", AgentStatus::Done, Some(debut)),
        ];
        let groups = group_agents(&agents);
        assert_eq!(
            AgentKey::new(groups.workers[1].agent),
            AgentKey::new(&agents[1])
        );
        assert_ne!(AgentKey::new(&agents[0]), AgentKey::new(&agents[1]));
        // Deux homonymes démarrés à des instants différents : clés distinctes.
        let autre = agent(
            "beta",
            AgentStatus::Running,
            Some(debut + Duration::seconds(60)),
        );
        assert_ne!(AgentKey::new(&agents[1]), AgentKey::new(&autre));
        // Deux sessions SSH parallèles identiques (même résumé, même seconde) :
        // le ssh_id les distingue.
        let mut s1 = ssh("SSH — ping", None, AgentStatus::Running);
        s1.started_at = Some(debut);
        s1.ssh_id = Some("ssh-1".into());
        let mut s2 = s1.clone();
        s2.ssh_id = Some("ssh-2".into());
        assert_ne!(AgentKey::new(&s1), AgentKey::new(&s2));
        assert_eq!(AgentKey::new(&s1), AgentKey::new(&s1.clone()));
        let run_a = CommandRun {
            id: "a".into(),
            ts: None,
            cmd: "x".into(),
            state: CmdState::Pending,
            excerpt: String::new(),
            meta: None,
        };
        let run_b = CommandRun {
            id: "b".into(),
            ..run_a.clone()
        };
        assert_ne!(CmdKey::new(&run_a), CmdKey::new(&run_b));
        assert_eq!(CmdKey::new(&run_a), CmdKey::new(&run_a.clone()));
    }

    #[test]
    fn presence_decision_ws_prioritaire() {
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 22, 3, 20).unwrap();
        let gen = FixedOffset::east_opt(3600)
            .unwrap()
            .with_ymd_and_hms(2026, 12, 20, 23, 0, 0)
            .unwrap();
        let snap = Snapshot {
            generated_at: Some(gen),
            agents: vec![],
            tasks: vec![],
        };
        assert_eq!(
            presence_kind(true, Some(true), Some(&snap), now),
            PresenceKind::Online
        );
        assert_eq!(
            presence_kind(true, Some(false), None, now),
            PresenceKind::Offline
        );
        assert_eq!(presence_kind(true, None, None, now), PresenceKind::Pending);
        assert_eq!(presence_kind(false, None, None, now), PresenceKind::NoData);
        assert_eq!(
            presence_kind(false, None, Some(&snap), now),
            PresenceKind::Stale("il y a 3 min".to_string())
        );
        let sans_date = Snapshot {
            generated_at: None,
            agents: vec![],
            tasks: vec![],
        };
        assert_eq!(
            presence_kind(false, None, Some(&sans_date), now),
            PresenceKind::Unknown
        );
    }

    #[test]
    fn executeur_categories_et_libelles() {
        assert_eq!(
            executor_parts(&ExecStatus::Ready),
            (ExecKind::Ready, "Exécuteur actif".to_string())
        );
        assert_eq!(
            executor_parts(&ExecStatus::Running {
                id: "1".into(),
                cmd: "x".into()
            })
            .0,
            ExecKind::Running
        );
        assert_eq!(
            executor_parts(&ExecStatus::PausedEveRun).0,
            ExecKind::Paused
        );
        assert_eq!(
            executor_parts(&ExecStatus::Disabled),
            (ExecKind::Neutral, "Exécuteur désactivé".to_string())
        );
        assert_eq!(
            executor_parts(&ExecStatus::HeldByOther).0,
            ExecKind::Neutral
        );
    }

    #[test]
    fn troncature_une_ligne_ellipsis() {
        assert_eq!(truncate_one_line("court", 90), "court");
        assert_eq!(truncate_one_line("", 90), "");
        let long = "x".repeat(200);
        let out = truncate_one_line(&long, 90);
        assert_eq!(out.chars().count(), 90);
        assert!(out.ends_with('\u{2026}'));
        assert_eq!(
            truncate_one_line("première\nseconde", 90),
            "première\u{2026}"
        );
        assert_eq!(truncate_one_line("exact", 5), "exact");
        // Une première ligne vide ne doit pas produire une ellipsis seule.
        assert_eq!(truncate_one_line("\nseconde", 90), "seconde");
        assert_eq!(truncate_one_line("\n\n", 90), "");
        assert_eq!(truncate_one_line("abc", 0), "");
    }

    #[test]
    fn details_seulement_si_tronque() {
        assert!(!needs_details(""));
        assert!(!needs_details("court"));
        assert!(needs_details(&"x".repeat(91)));
        assert!(needs_details("ligne un\nligne deux"));
        assert!(!needs_details(&"x".repeat(90)));
    }
    #[test]
    fn heure_hhmm_convertit_en_local() {
        // Instant émis en +00:00 (Eve), cible +01:00 : 22:05 UTC -> 23:05.
        let ts = FixedOffset::east_opt(0)
            .unwrap()
            .with_ymd_and_hms(2026, 12, 20, 22, 5, 9)
            .unwrap();
        let cible = FixedOffset::east_opt(3600).unwrap();
        assert_eq!(hhmm_tz(ts, &cible), "23:05");
        // hhmm suit le fuseau Local de la machine, quel qu'il soit.
        assert_eq!(
            hhmm(ts),
            ts.with_timezone(&Local).format("%H:%M").to_string()
        );
    }

    #[test]
    fn heure_hhmm_meme_instant_offsets_differents() {
        let utc = FixedOffset::east_opt(0)
            .unwrap()
            .with_ymd_and_hms(2026, 12, 20, 22, 5, 9)
            .unwrap();
        let paris = FixedOffset::east_opt(3600)
            .unwrap()
            .with_ymd_and_hms(2026, 12, 20, 23, 5, 9)
            .unwrap();
        assert_eq!(utc.timestamp(), paris.timestamp());
        let cible = FixedOffset::east_opt(3600).unwrap();
        assert_eq!(hhmm_tz(utc, &cible), "23:05");
        assert_eq!(hhmm_tz(paris, &cible), "23:05");
        // Critère du ticket : 17 s d'écart réel (agent +00:00, utilisateur
        // +01:00) s'affichent à 1 minute d'écart au plus : ici 02:44 des
        // deux côtés, pas 01:44 vs 02:45.
        let eve = FixedOffset::east_opt(0)
            .unwrap()
            .with_ymd_and_hms(2026, 12, 21, 1, 44, 0)
            .unwrap();
        let user_ts =
            (eve + Duration::seconds(17)).with_timezone(&FixedOffset::east_opt(3600).unwrap());
        assert_eq!(hhmm_tz(eve, &cible), "02:44");
        assert_eq!(hhmm_tz(user_ts, &cible), "02:44");
    }

    #[test]
    fn heure_hhmm_changement_de_jour() {
        // 23:30 +00:00 -> 00:30 le lendemain en +01:00.
        let ts = FixedOffset::east_opt(0)
            .unwrap()
            .with_ymd_and_hms(2026, 12, 20, 23, 30, 0)
            .unwrap();
        let cible = FixedOffset::east_opt(3600).unwrap();
        assert_eq!(hhmm_tz(ts, &cible), "00:30");
        assert_eq!(
            ts.with_timezone(&cible).format("%Y-%m-%d").to_string(),
            "2026-12-21"
        );
    }

    #[test]
    fn metadonnees_agent_heure_locale() {
        // Démarrage émis en +00:00 : l'heure affichée est celle de Local,
        // construite depuis le même instant (robuste été/hiver, toute machine).
        let started = FixedOffset::east_opt(0)
            .unwrap()
            .with_ymd_and_hms(2026, 12, 20, 22, 0, 0)
            .unwrap();
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 22, 3, 20).unwrap();
        let heure_locale = started.with_timezone(&Local).format("%H:%M").to_string();
        let running = agent("w", AgentStatus::Running, Some(started));
        assert_eq!(
            agent_meta_label(&running, now),
            format!("démarré {heure_locale} · depuis 3 min 20 s")
        );
        let done = agent("w", AgentStatus::Done, Some(started));
        assert_eq!(
            agent_meta_label(&done, now),
            format!("démarré {heure_locale} · il y a 3 min")
        );
        let sans = agent("w", AgentStatus::Done, None);
        assert_eq!(agent_meta_label(&sans, now), "");
    }

    #[test]
    fn duree_commande_derivee() {
        let ts_utc = Utc.with_ymd_and_hms(2026, 12, 20, 22, 0, 0).unwrap();
        let ts = ts_utc.fixed_offset();
        let mk = |state: CmdState| CommandRun {
            id: "1".into(),
            ts: Some(ts),
            cmd: "x".into(),
            state,
            excerpt: String::new(),
            meta: None,
        };
        let now = ts_utc + Duration::seconds(42);
        assert_eq!(
            command_duration_label(
                &mk(CmdState::Success),
                Some(ts_utc + Duration::seconds(95)),
                now
            ),
            Some("1 min 35 s".to_string())
        );
        assert_eq!(
            command_duration_label(
                &mk(CmdState::Success),
                Some(ts_utc + Duration::seconds(3725)),
                now
            ),
            Some("1 h 02".to_string())
        );
        assert_eq!(
            command_duration_label(&mk(CmdState::Running), None, now),
            Some("depuis 42 s".to_string())
        );
        assert_eq!(
            command_duration_label(&mk(CmdState::Pending), None, now),
            None
        );
        assert_eq!(
            command_duration_label(&mk(CmdState::Success), None, now),
            None
        );
        let sans_ts = CommandRun {
            ts: None,
            ..mk(CmdState::Success)
        };
        assert_eq!(command_duration_label(&sans_ts, Some(now), now), None);
        assert_eq!(cmd_age_secs(&mk(CmdState::Pending), now), Some(42));
    }

    #[test]
    fn bulles_cotes_et_initiales() {
        assert_eq!(bubble_side(true), BubbleSide::Left);
        assert_eq!(bubble_side(false), BubbleSide::Right);
        // Noms par defaut (hors environnement de production).
        assert_eq!(ChatAuthor::of(true).name_from("user", "agent"), "Agent");
        assert_eq!(ChatAuthor::of(false).name_from("user", "agent"), "User");
        assert_eq!(ChatAuthor::of(true).name_from("alice", "bob"), "Bob");
        assert_eq!(ChatAuthor::of(false).name_from("alice", "bob"), "Alice");
    }

    #[test]
    fn envoi_actif_si_texte() {
        assert!(!can_send(""));
        assert!(!can_send("   \n\t "));
        assert!(can_send("salut"));
        assert!(can_send("  salut  "));
    }

    #[test]
    fn bulle_largeur_contenu() {
        assert_eq!(
            crate::theme::BUBBLE_PAD_X,
            2.0 * crate::theme::SP_12 + 2.0 * crate::theme::BUBBLE_STROKE_W
        );
        // « ok » mesuré ~20 px : bulle courte (texte + marges + contour).
        assert_eq!(bubble_width(20.0, 800.0), 46.0);
        // Long message : la RANGÉE (Frame + avatar 28 + SP_8 + SP_4) tient
        // dans 75 % du panneau, donc le Frame vaut 75 % - 40.
        assert_eq!(bubble_width(2000.0, 800.0), 560.0);
        // Exactement au plafond de rangée : pas de dépassement.
        assert_eq!(bubble_width(534.0, 800.0), 560.0);
        // Panneau étroit : le plafond suit.
        assert_eq!(bubble_width(2000.0, 320.0), 200.0);
        // Mesure nulle (texte vide) : padding seul, jamais négatif.
        assert_eq!(bubble_width(0.0, 800.0), 26.0);
    }

    #[test]
    fn bulle_rangee_tient_dans_75_pourcent() {
        // Rangée = SP_4 + avatar 28 + SP_8 + Frame (ui_chat::bubble).
        let overhead = crate::theme::BUBBLE_CHROME_W;
        assert_eq!(overhead, 40.0);
        for panel in [320.0_f32, 450.0, 800.0, 1200.0] {
            for measured in [0.0_f32, 20.0, 200.0, 2000.0] {
                let row = bubble_width(measured, panel) + overhead;
                assert!(
                    row <= panel * 0.75 + 0.01,
                    "panneau {panel}, mesuré {measured} : rangée {row}"
                );
            }
        }
    }

    #[test]
    fn bulle_meta_visible() {
        let ts = FixedOffset::east_opt(3600)
            .unwrap()
            .with_ymd_and_hms(2026, 12, 21, 2, 45, 0)
            .unwrap();
        let now = Utc.with_ymd_and_hms(2026, 12, 21, 1, 48, 0).unwrap();
        assert_eq!(bubble_meta(ts, now), "02:45 · il y a 3 min");
        let now2 = Utc.with_ymd_and_hms(2026, 12, 21, 1, 45, 5).unwrap();
        assert_eq!(bubble_meta(ts, now2), "02:45 · à l'instant");
    }

    #[test]
    fn note_echec_badge_rouge_plein() {
        let (kind, detail) = exec_note_badge("Commande 42 terminée (code 1)");
        assert_eq!(kind, ExecNoteKind::Failure(1));
        assert_eq!(detail.as_deref(), Some("commande 42"));
        let b = crate::theme::cmd_badge(&CmdState::Failed(1), None);
        assert!(b.solid);
        assert_eq!(b.icon, crate::theme::BadgeIcon::Cross);
        assert_eq!(b.text, "Échec · code 1");
        assert_eq!(
            exec_note_badge("Commande 7 terminée (code -2)").0,
            ExecNoteKind::Failure(-2)
        );
    }

    #[test]
    fn note_succes_badge_vert() {
        let (kind, detail) = exec_note_badge("Commande 42 terminée (code 0)");
        assert_eq!(kind, ExecNoteKind::Success);
        assert_eq!(detail.as_deref(), Some("commande 42"));
        let b = crate::theme::cmd_badge(&CmdState::Success, None);
        assert_eq!(b.icon, crate::theme::BadgeIcon::Check);
        assert!(!b.solid);
        let (k2, d2) =
            exec_note_badge("Commande 9 expirée (sans résultat depuis plus de 10 min), ignorée");
        assert_eq!(k2, ExecNoteKind::Expired);
        assert_eq!(d2.as_deref(), Some("commande 9"));
        let (k3, d3) = exec_note_badge("Verrou d'exécution perdu (écriture impossible)");
        assert_eq!(k3, ExecNoteKind::Info);
        assert_eq!(
            d3.as_deref(),
            Some("Verrou d'exécution perdu (écriture impossible)")
        );
    }

    #[test]
    fn borne_largeur_defilement() {
        // Fix diag features : clip plafonné à la disponibilité,
        // barre + 2 px déduits, jamais négatif.
        assert_eq!(scroll_content_width(418.0, 418.0, 11.0), 405.0);
        assert_eq!(scroll_content_width(500.0, 418.0, 11.0), 405.0);
        assert_eq!(scroll_content_width(418.0, 500.0, 11.0), 405.0);
        assert_eq!(scroll_content_width(10.0, 10.0, 11.0), 0.0);
    }

    #[test]
    fn libelle_alerte_activite() {
        assert_eq!(
            activity_alert_label(4),
            "4 alerte(s) dans Activité (échec ou blocage)"
        );
        assert_eq!(
            activity_alert_label(1),
            "1 alerte(s) dans Activité (échec ou blocage)"
        );
    }

    #[test]
    fn resume_note_id_court() {
        // Fix diag features S5 : résumé = id court, détail intact.
        assert_eq!(short_cmd_id("179846753026198330"), "17984675…");
        assert_eq!(short_cmd_id("17984675"), "17984675");
        assert_eq!(short_cmd_id("abc"), "abc");
        assert_eq!(
            exec_note_summary("commande 179846753026198330-5145-24563"),
            "commande 17984675…"
        );
        assert_eq!(exec_note_summary("commande 42"), "commande 42");
        assert_eq!(exec_note_summary("info libre"), "info libre");
    }

    #[test]
    fn formats_temps_unifies() {
        // Règle N3 : début = HH:MM local (hhmm), écoulé = relatif
        // (relative_time), durée = s/min (format_duration_secs /
        // elapsed_label). Un seul helper par format.
        let ts = DateTime::from_timestamp(1_700_000_000, 0)
            .unwrap()
            .fixed_offset();
        let debut = hhmm(ts);
        assert_eq!(debut.len(), 5, "HH:MM attendu : {debut}");
        assert_eq!(debut.as_bytes()[2], b':');
        let now_local = ts.with_timezone(&Local);
        assert_eq!(
            format_clock(now_local),
            debut,
            "horloge = même format que hhmm"
        );
        let now = ts.with_timezone(&Utc);
        assert_eq!(
            relative_time(ts, now + chrono::Duration::seconds(5)),
            "à l'instant"
        );
        assert_eq!(
            relative_time(ts, now + chrono::Duration::seconds(30)),
            "il y a 30 s"
        );
        assert_eq!(
            relative_time(ts, now + chrono::Duration::seconds(180)),
            "il y a 3 min"
        );
        assert_eq!(
            relative_time(ts, now + chrono::Duration::seconds(7200)),
            "il y a 2 h"
        );
        assert_eq!(
            relative_time(ts, now + chrono::Duration::seconds(90000)),
            "il y a 1 j"
        );
        assert_eq!(format_duration_secs(45), "45 s");
        assert_eq!(format_duration_secs(200), "3 min 20 s");
        assert_eq!(format_duration_secs(3900), "1 h 05");
        assert_eq!(
            bubble_meta(ts, now + chrono::Duration::seconds(180)),
            format!("{debut} · il y a 3 min")
        );
    }

    #[test]
    fn note_heure_hhmm() {
        let ts = FixedOffset::east_opt(0)
            .unwrap()
            .with_ymd_and_hms(2026, 12, 20, 22, 5, 9)
            .unwrap();
        assert_eq!(
            exec_note_hhmm(ts),
            ts.with_timezone(&Local).format("%H:%M").to_string()
        );
        assert_eq!(exec_note_hhmm(ts), hhmm(ts));
    }

    #[test]
    fn copier_toujours_actif() {
        assert!(can_copy_output(false));
        assert!(can_copy_output(true));
    }

    #[test]
    fn sortie_repliee_si_longue() {
        assert!(output_default_open(""));
        assert!(output_default_open("une ligne"));
        assert!(output_default_open("1\n2\n3\n4"));
        assert!(!output_default_open("1\n2\n3\n4\n5"));
        assert!(!output_default_open("1\n2\n3\n4\n5\n6\n7\n8"));
    }

    #[test]
    fn expansion_commande_tronquee() {
        assert!(!needs_cmd_expand("court"));
        assert!(!needs_cmd_expand(&"x".repeat(CMD_TRUNCATE_CHARS)));
        assert!(needs_cmd_expand(&"x".repeat(CMD_TRUNCATE_CHARS + 1)));
        assert!(needs_cmd_expand("ligne un\nligne deux"));
        assert!(!needs_cmd_expand(""));
        assert!(!needs_cmd_expand("\nseule ligne"));
    }

    #[test]
    fn coupure_tokens_sans_espaces() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fallback_font_definitions());
        let b64 = format!("{}QUJDREVG", "QUJDREVGR0hJSktM".repeat(12));
        assert_eq!(b64.chars().count(), 200);
        let prose = "la sortie affiche les lignes ordinaires de la commande avec une coupure propre aux frontières des mots";
        let path =
            "C:\\Users\\Alice Exemple.PC-EXEMPLE\\Documents\\DEV\\eve-console-app-t03\\src\\ui_commands.rs";
        let mixed = format!("mot {b64}");
        let expected: Vec<&str> = vec![&b64, prose, path, &mixed];
        let mut results: Vec<(String, Vec<f32>, Vec<String>)> = Vec::new();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            ctx.fonts(|f| {
                for text in &expected {
                    let mut job = s14_job(
                        text,
                        egui::FontId::new(
                            crate::theme::SIZE_SECONDARY,
                            egui::FontFamily::Monospace,
                        ),
                        egui::Color32::WHITE,
                    );
                    assert!(!job.wrap.break_anywhere);
                    job.wrap.max_width = 120.0;
                    let galley = f.layout_job(job);
                    let rows = galley
                        .rows
                        .iter()
                        .map(|r| r.glyphs.iter().map(|g| g.chr).collect::<String>())
                        .collect();
                    results.push((
                        galley.text().to_owned(),
                        galley.rows.iter().map(|r| r.rect().width()).collect(),
                        rows,
                    ));
                }
            });
        });
        assert_eq!(results.len(), expected.len());
        for (i, (text, widths, _rows)) in results.iter().enumerate() {
            assert_eq!(text, expected[i], "texte exact cas {i}");
            assert!(!text.contains('\u{200B}'));
            assert!(widths.len() > 1, "cas {i} doit passer à la ligne");
            for w in widths {
                assert!(*w <= 120.5, "cas {i} ligne trop large: {w}");
            }
        }
        // Prose : aucun mot ordinaire coupé.
        let words: Vec<&str> = prose.split(' ').collect();
        let mut idx = 0usize;
        for row in &results[1].2 {
            let row = row.trim();
            let mut rebuilt = String::new();
            while idx < words.len() {
                if !rebuilt.is_empty() {
                    rebuilt.push(' ');
                }
                rebuilt.push_str(words[idx]);
                idx += 1;
                if rebuilt == row {
                    break;
                }
                assert!(row.starts_with(&rebuilt), "mot coupé: {row:?}");
            }
            assert_eq!(rebuilt, row);
        }
        assert_eq!(idx, words.len());
        // Mixte : coupure à la frontière de mot d'abord.
        assert_eq!(results[3].2[0].trim(), "mot");
    }

    #[test]
    fn compteur_agents_libelle() {
        // S4 : compteur libellé, sessions SSH exclues du compte agents.
        let mut agents = vec![agent("w0", AgentStatus::Running, None)];
        for i in 1..20 {
            agents.push(agent(&format!("w{i}"), AgentStatus::Done, None));
        }
        agents.push(ssh("s1", None, AgentStatus::Running));
        agents.push(ssh("s2", None, AgentStatus::Done));
        assert_eq!(agents_counter_label(&agents), "1 en cours · 20 au total");
        let trois = vec![
            agent("a", AgentStatus::Done, None),
            agent("b", AgentStatus::Failed, None),
            agent("c", AgentStatus::Blocked, None),
            ssh("s", None, AgentStatus::Running),
        ];
        assert_eq!(agents_counter_label(&trois), "0 en cours · 3 au total");
        let deux = vec![
            agent("a", AgentStatus::Running, None),
            agent("b", AgentStatus::Running, None),
        ];
        assert_eq!(agents_counter_label(&deux), "2 en cours · 2 au total");
        assert_eq!(agents_counter_label(&[]), "0 en cours · 0 au total");
        let que_ssh = vec![ssh("x", None, AgentStatus::Running)];
        assert_eq!(agents_counter_label(&que_ssh), "0 en cours · 0 au total");
    }

    #[test]
    fn titre_worker_nom_d_abord() {
        // S5 : titre = nom tronqué borné à 28 caractères.
        assert_eq!(worker_title("Worker T06 Agents"), "Worker T06 Agents");
        assert_eq!(worker_title(""), "");
        let exact = "a".repeat(28);
        assert_eq!(worker_title(&exact), exact);
        let long = "Worker T06 Agents avec un nom beaucoup trop long";
        let titre = worker_title(long);
        assert_eq!(titre.chars().count(), 28, "titre borné : {titre:?}");
        assert!(titre.ends_with('\u{2026}'), "ellipsis : {titre:?}");
        assert!(long.starts_with(titre.trim_end_matches('\u{2026}')));
        // Sous-titre méta : « Sous-Agent N » d'abord, puis les temps.
        let debut = Utc
            .with_ymd_and_hms(2026, 12, 21, 6, 0, 0)
            .unwrap()
            .fixed_offset();
        let now = Utc.with_ymd_and_hms(2026, 12, 21, 6, 2, 0).unwrap();
        let running = agent("W", AgentStatus::Running, Some(debut));
        let meta = worker_meta_label(3, &running, now);
        assert!(meta.starts_with("Sous-Agent 3 · démarré "), "méta : {meta}");
        assert!(meta.contains("· depuis "), "méta : {meta}");
        let done = agent("W", AgentStatus::Done, Some(debut));
        let meta_done = worker_meta_label(1, &done, now);
        assert!(
            meta_done.starts_with("Sous-Agent 1 · démarré "),
            "méta : {meta_done}"
        );
        assert!(meta_done.contains("il y a"), "méta : {meta_done}");
        let sans_date = agent("W", AgentStatus::Done, None);
        assert_eq!(worker_meta_label(2, &sans_date, now), "Sous-Agent 2");
    }

    #[test]
    fn ssh_replie_par_defaut() {
        // S7 : corps SSH fermé sans interaction.
        assert!(!ssh_default_open());
        // Le clic d'expansion n'a de sens que si le résumé tronque (S11).
        let court = ssh("s", None, AgentStatus::Done);
        assert!(!ssh_summary_truncated(&court));
        let mut long = ssh("s", None, AgentStatus::Done);
        long.command = Some("x".repeat(SSH_SUMMARY_CHARS + 1));
        assert!(ssh_summary_truncated(&long));
        let mut multi = ssh("s", None, AgentStatus::Done);
        multi.command = Some("ligne un\nligne deux".into());
        assert!(ssh_summary_truncated(&multi));
        let mut vide = ssh("s", None, AgentStatus::Done);
        vide.command = None;
        vide.task = String::new();
        assert!(!ssh_summary_truncated(&vide));
    }

    #[test]
    fn details_agent_libelle() {
        // S11 : libellé désambiguïsé, symétrique ouvert/fermé.
        assert_eq!(agent_details_label(false), "Détails de l'agent");
        assert_eq!(agent_details_label(true), "Masquer les détails de l'agent");
    }

    #[test]
    fn details_ssh_libelle() {
        assert_eq!(ssh_details_label(false), "Détails SSH");
        assert_eq!(ssh_details_label(true), "Masquer les détails SSH");
    }

    #[test]
    fn carte_terminee_compacte() {
        // S6 : un agent terminé sans détails n'affiche ni bloc vide ni
        // bouton ; le slot d'activité reste réservé par activity_bar (T05).
        let debut = Utc
            .with_ymd_and_hms(2026, 12, 21, 6, 0, 0)
            .unwrap()
            .fixed_offset();
        let mut done = agent("W", AgentStatus::Done, Some(debut));
        done.task = String::new();
        done.progress = String::new();
        let blocks = worker_card_blocks(&done);
        assert!(!blocks.task, "tâche vide : aucun bloc");
        assert!(!blocks.progress, "avancement vide : aucun bloc");
        assert!(!blocks.details, "sans troncature : aucun bouton Détails");
        // Même densité en cours : seul le segment d'activité change.
        let mut running = agent("W", AgentStatus::Running, Some(debut));
        running.task = String::new();
        running.progress = String::new();
        assert_eq!(worker_card_blocks(&running), blocks);
        // Contenu réel : les blocs correspondants s'affichent.
        let mut plein = agent("W", AgentStatus::Done, Some(debut));
        plein.task = "Tâche réelle".into();
        plein.progress = "x".repeat(PROGRESS_TRUNCATE_CHARS + 1);
        let blocks = worker_card_blocks(&plein);
        assert!(blocks.task);
        assert!(blocks.progress);
        assert!(blocks.details);
        // Avancement court : visible, sans bouton Détails.
        let mut court = agent("W", AgentStatus::Done, Some(debut));
        court.task = String::new();
        court.progress = "terminé proprement".into();
        let blocks = worker_card_blocks(&court);
        assert!(blocks.progress);
        assert!(!blocks.details);
    }

    #[test]
    fn details_ssh_token_long() {
        // S14 (détails SSH) : job partagé — prose aux frontières de
        // mots, token plus large que la ligne borné sans débordement,
        // texte exact sans U+200B (copie brute).
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fallback_font_definitions());
        let token =
            "QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVphYmNkZWZnaGlqa2xtbm9wcXJzdHV2d3h5ejAxMjM0NTY3ODk="
                .repeat(3);
        let prose = "cargo test --release affiche les lignes ordinaires de la session avec une coupure propre aux frontières des mots";
        let mixed = format!("ssh {token} fin");
        let expected: Vec<&str> = vec![&token, prose, &mixed];
        let mut results: Vec<(String, Vec<f32>, Vec<String>)> = Vec::new();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            ctx.fonts(|f| {
                for text in &expected {
                    let mut job = ssh_command_job(text);
                    assert!(!job.wrap.break_anywhere, "break_anywhere doit rester false");
                    job.wrap.max_width = 160.0;
                    let galley = f.layout_job(job);
                    let rows = galley
                        .rows
                        .iter()
                        .map(|r| r.glyphs.iter().map(|g| g.chr).collect::<String>())
                        .collect();
                    results.push((
                        galley.text().to_owned(),
                        galley.rows.iter().map(|r| r.rect().width()).collect(),
                        rows,
                    ));
                }
            });
        });
        assert_eq!(results.len(), expected.len());
        for (i, (text, widths, _rows)) in results.iter().enumerate() {
            assert_eq!(text, expected[i], "texte exact cas {i}");
            assert!(!text.contains('\u{200B}'), "aucun caractère inséré cas {i}");
            assert!(widths.len() > 1, "cas {i} doit passer à la ligne");
            for w in widths {
                assert!(*w <= 160.5, "cas {i} ligne trop large: {w}");
            }
        }
        // Prose : aucun mot ordinaire coupé.
        let words: Vec<&str> = prose.split(' ').collect();
        let mut idx = 0usize;
        for row in &results[1].2 {
            let row = row.trim();
            let mut rebuilt = String::new();
            while idx < words.len() {
                if !rebuilt.is_empty() {
                    rebuilt.push(' ');
                }
                rebuilt.push_str(words[idx]);
                idx += 1;
                if rebuilt == row {
                    break;
                }
                assert!(row.starts_with(&rebuilt), "mot coupé: {row:?}");
            }
            assert_eq!(rebuilt, row);
        }
        assert_eq!(idx, words.len());
        // Mixte : coupure à la frontière de mot d'abord.
        assert_eq!(results[2].2[0].trim(), "ssh");
    }

    // --- T08 : taches, compteurs, libelles, horloge (spec ui-v5 S13/S4/S11/N2) ---

    fn tache(label: &str, done: bool) -> crate::data::TaskItem {
        crate::data::TaskItem {
            label: label.to_string(),
            done,
        }
    }

    #[test]
    fn taches_a_faire_d_abord() {
        let tasks = vec![
            tache("A terminee", true),
            tache("B a faire", false),
            tache("C terminee", true),
            tache("D a faire", false),
        ];
        let (open, done) = sort_tasks(&tasks);
        let open_labels: Vec<&str> = open.iter().map(|t| t.label.as_str()).collect();
        let done_labels: Vec<&str> = done.iter().map(|t| t.label.as_str()).collect();
        assert_eq!(
            open_labels,
            vec!["B a faire", "D a faire"],
            "ordre snapshot conserve (ouvertes)"
        );
        assert_eq!(
            done_labels,
            vec!["A terminee", "C terminee"],
            "ordre snapshot conserve (terminees)"
        );
        let (open, done) = sort_tasks(&[]);
        assert!(open.is_empty() && done.is_empty());
    }

    #[test]
    fn compteur_taches_libelle() {
        let tasks = vec![
            tache("a", false),
            tache("b", false),
            tache("c", false),
            tache("d", true),
            tache("e", true),
        ];
        assert_eq!(tasks_counter_label(&tasks), "3 à faire · 5 au total");
        let done_only = vec![
            tache("a", true),
            tache("b", true),
            tache("c", true),
            tache("d", true),
            tache("e", true),
        ];
        assert_eq!(tasks_counter_label(&done_only), "0 à faire · 5 au total");
        assert_eq!(tasks_counter_label(&[]), "Aucune tâche");
    }

    fn commande(state: CmdState) -> CommandRun {
        CommandRun {
            id: "1".into(),
            ts: None,
            cmd: "x".into(),
            state,
            excerpt: String::new(),
            meta: None,
        }
    }

    #[test]
    fn compteur_commandes_echecs() {
        let mut cmds: Vec<CommandRun> = (0..9).map(|_| commande(CmdState::Success)).collect();
        cmds.push(commande(CmdState::Failed(1)));
        assert_eq!(commands_counter_label(&cmds), "10 commandes · 1 échec");
        let ok: Vec<CommandRun> = (0..10).map(|_| commande(CmdState::Success)).collect();
        assert_eq!(commands_counter_label(&ok), "10 commandes");
        let une = vec![commande(CmdState::Failed(2))];
        assert_eq!(commands_counter_label(&une), "1 commande · 1 échec");
        let deux = vec![commande(CmdState::Failed(1)), commande(CmdState::Failed(3))];
        assert_eq!(commands_counter_label(&deux), "2 commandes · 2 échecs");
        assert_eq!(commands_counter_label(&[]), "0 commande");
    }

    #[test]
    fn compteur_chat_messages() {
        assert_eq!(chat_counter_label(100), "100 messages");
        assert_eq!(chat_counter_label(1), "1 message");
        assert_eq!(chat_counter_label(0), "0 message");
    }

    #[test]
    fn transfert_focus_survivant_le_plus_proche() {
        // Suivant survivant dans l'ancien ordre.
        assert_eq!(
            focus_transfer_target(&[1, 2, 3, 4], &[1, 3, 4], &2),
            Some(3)
        );
        // Reordonnancement : l'ancien ordre fait foi, pas le nouveau.
        assert_eq!(
            focus_transfer_target(&[1, 2, 3, 4], &[4, 3, 1], &2),
            Some(3)
        );
        // Dernier perdu : precedent survivant.
        assert_eq!(focus_transfer_target(&[1, 2, 3, 4], &[1, 2], &4), Some(2));
        // Aucun survivant commun : premier element actuel.
        assert_eq!(focus_transfer_target(&[1, 2], &[7, 8], &1), Some(7));
        // Liste vide ou perdu inconnu : aucun transfert.
        assert_eq!(focus_transfer_target(&[1, 2], &[] as &[i32], &1), None);
        assert_eq!(focus_transfer_target(&[1, 2], &[1, 2], &9), None);
        assert_eq!(focus_transfer_target(&[] as &[i32], &[1], &1), None);
    }

    #[test]
    fn libelle_accessibilite_tache() {
        assert_eq!(
            task_a11y_label(&tache("Relances", true)),
            "Tâche terminée : Relances"
        );
        assert_eq!(
            task_a11y_label(&tache("Relances", false)),
            "Tâche à faire : Relances"
        );
    }

    #[test]
    fn bouton_desactiver_executeur() {
        assert_eq!(exec_toggle_label(true), "Désactiver l'exécuteur");
        assert_eq!(exec_toggle_label(false), "Activer l'exécuteur");
    }

    #[test]
    fn horloge_hhmm() {
        let t = Local.with_ymd_and_hms(2026, 12, 21, 9, 8, 17).unwrap();
        let s = format_clock(t);
        assert_eq!(s, "09:08");
        assert_eq!(s.matches(':').count(), 1, "secondes presentes : {s}");
    }

    #[test]
    fn compteur_sessions_ssh_orphelines() {
        assert_eq!(ssh_counter_label(1), "1 session SSH orpheline");
        assert_eq!(ssh_counter_label(3), "3 sessions SSH orphelines");
    }
    // --- T10 F1 : fraîcheur, jauges, sparkline, alerte activité ---

    #[test]
    fn fraicheur_systeme_perimee() {
        // Comparaison d'instants parsés (offsets différents, même instant).
        let gen_paris = DateTime::parse_from_rfc3339("2026-12-21T10:00:00+01:00").unwrap();
        let gen_utc = DateTime::parse_from_rfc3339("2026-12-21T09:00:00+00:00").unwrap();
        assert_eq!(gen_paris.timestamp(), gen_utc.timestamp());
        let now = gen_utc.with_timezone(&Utc);
        for gen in [gen_paris, gen_utc] {
            assert_eq!(
                system_freshness(Some(gen), now + Duration::seconds(0)),
                SystemFreshness::Fresh
            );
            assert_eq!(
                system_freshness(Some(gen), now + Duration::seconds(15)),
                SystemFreshness::Fresh
            );
            assert_eq!(
                system_freshness(Some(gen), now + Duration::seconds(16)),
                SystemFreshness::Old
            );
            assert_eq!(
                system_freshness(Some(gen), now + Duration::seconds(60)),
                SystemFreshness::Old
            );
            assert_eq!(
                system_freshness(Some(gen), now + Duration::seconds(61)),
                SystemFreshness::Silent
            );
            // Horloge en avance (âge négatif) : frais, jamais silencieux.
            assert_eq!(
                system_freshness(Some(gen), now - Duration::seconds(5)),
                SystemFreshness::Fresh
            );
        }
        assert_eq!(system_freshness(None, now), SystemFreshness::Unknown);
        assert_eq!(
            system_age_secs(Some(gen_utc), now + Duration::seconds(42)),
            Some(42)
        );
        assert_eq!(
            system_age_secs(Some(gen_utc), now - Duration::seconds(5)),
            Some(0)
        );
        assert_eq!(system_age_secs(None, now), None);
    }

    #[test]
    fn jauge_seuils_couleur() {
        assert_eq!(gauge_tone(0.0), GaugeTone::Accent);
        assert_eq!(gauge_tone(84.9), GaugeTone::Accent);
        assert_eq!(gauge_tone(85.0), GaugeTone::Amber);
        assert_eq!(gauge_tone(94.9), GaugeTone::Amber);
        assert_eq!(gauge_tone(95.0), GaugeTone::Red);
        assert_eq!(gauge_tone(100.0), GaugeTone::Red);
        // RAM : la couleur suit la pression, pas les seuils CPU.
        assert_eq!(ram_tone(false), GaugeTone::Accent);
        assert_eq!(ram_tone(true), GaugeTone::Amber);
    }

    #[test]
    fn sparkline_historique_borne() {
        let mut hist = SparkHistory::default();
        for i in 0..45i64 {
            hist.push(Some(i), Some(i as f64));
        }
        let values = hist.values();
        assert_eq!(values.len(), 40, "anneau borné à 40");
        // Ordre chronologique : les 5 premiers ont été éjectés.
        assert_eq!(values.first(), Some(&5.0));
        assert_eq!(values.last(), Some(&44.0));
        assert!(
            values.windows(2).all(|w| w[0] < w[1]),
            "chronologique : {values:?}"
        );
        // Même échantillon (même generated_at) : pas de doublon.
        hist.push(Some(44), Some(99.0));
        assert_eq!(hist.values().last(), Some(&44.0));
        assert_eq!(hist.values().len(), 40);
        // Valeur absente (premier tick CPU null) : rien n'est poussé.
        let mut vide = SparkHistory::default();
        vide.push(Some(1), None);
        assert!(vide.values().is_empty());
        // Bornage 0..100.
        vide.push(Some(2), Some(250.0));
        assert_eq!(vide.values(), vec![100.0]);
    }

    #[test]
    fn compteur_alerte_activite() {
        let cmd = |state: CmdState| CommandRun {
            id: "1".into(),
            ts: None,
            cmd: "x".into(),
            state,
            excerpt: String::new(),
            meta: None,
        };
        let cmds = vec![
            cmd(CmdState::Success),
            cmd(CmdState::Failed(1)),
            cmd(CmdState::Running),
            cmd(CmdState::Failed(2)),
        ];
        let agents = vec![
            agent("w1", AgentStatus::Running, None),
            agent("w2", AgentStatus::Failed, None),
            agent("w3", AgentStatus::Done, None),
            agent("w4", AgentStatus::Blocked, None),
        ];
        // Alignement superviseur 21/12 : un agent bloqué exige
        // attention, il compte comme un échec (filtres T11).
        assert_eq!(super::compteur_alerte_activite(&cmds, &agents), 4);
        assert_eq!(super::compteur_alerte_activite(&[], &[]), 0);
        assert_eq!(
            super::compteur_alerte_activite(&[cmd(CmdState::Success)], &agents[..1]),
            0
        );
        assert_eq!(
            super::compteur_alerte_activite(&[], &[agent("w5", AgentStatus::Blocked, None)]),
            1
        );
    }

    // --- T11 F2 : filtres, recherche, historique, cartes riches ---

    fn noms_workers<'a>(groups: &AgentGroups<'a>) -> Vec<&'a str> {
        groups
            .workers
            .iter()
            .map(|g| g.agent.name.as_str())
            .collect()
    }

    #[test]
    fn filtre_agents_statut() {
        let agents = vec![
            agent("run", AgentStatus::Running, None),
            agent("done", AgentStatus::Done, None),
            agent("fail", AgentStatus::Failed, None),
            agent("block", AgentStatus::Blocked, None),
            agent("unk", AgentStatus::Unknown("pause".into()), None),
            ssh("s-run", Some("run"), AgentStatus::Running),
            ssh("orph", None, AgentStatus::Done),
        ];
        // Chaque filtre ne garde que son statut ; l'inconnu n'apparaît qu'en Tous.
        assert_eq!(
            noms_workers(&filter_agents(&agents, AgentFilter::All, true, "")),
            vec!["run", "done", "fail", "block", "unk"]
        );
        assert_eq!(
            noms_workers(&filter_agents(&agents, AgentFilter::Running, true, "")),
            vec!["run"]
        );
        assert_eq!(
            noms_workers(&filter_agents(&agents, AgentFilter::Failed, true, "")),
            vec!["fail"]
        );
        assert_eq!(
            noms_workers(&filter_agents(&agents, AgentFilter::Blocked, true, "")),
            vec!["block"]
        );
        assert_eq!(
            noms_workers(&filter_agents(&agents, AgentFilter::Done, true, "")),
            vec!["done"]
        );
        // Bascule SSH masquée : sessions absentes, agents intacts.
        let masque = filter_agents(&agents, AgentFilter::All, false, "");
        assert_eq!(
            noms_workers(&masque),
            vec!["run", "done", "fail", "block", "unk"]
        );
        assert!(masque.workers.iter().all(|g| g.ssh.is_empty()));
        assert!(masque.orphan_ssh.is_empty());
        // Bascule SSH affichée : rattachées et orphelines présentes.
        let affiche = filter_agents(&agents, AgentFilter::All, true, "");
        assert_eq!(affiche.workers[0].ssh.len(), 1);
        assert_eq!(affiche.orphan_ssh.len(), 1);
        // Le filtre statut s'applique aussi aux orphelines.
        let echecs = filter_agents(&agents, AgentFilter::Failed, true, "");
        assert!(
            echecs.orphan_ssh.is_empty(),
            "orpheline Done hors filtre Échecs"
        );
        // Libellés des filtres (compteurs libellés sur les boutons).
        assert_eq!(AgentFilter::All.label(), "Tous");
        assert_eq!(AgentFilter::Running.label(), "En cours");
        assert_eq!(AgentFilter::Failed.label(), "Échecs");
        assert_eq!(AgentFilter::Blocked.label(), "Bloqués");
        assert_eq!(AgentFilter::Done.label(), "Terminés");
    }

    #[test]
    fn recherche_agents_texte() {
        let mut w = agent("Alpha Worker", AgentStatus::Running, None);
        w.task = "Compiler le module".into();
        w.progress = "Tests en cours".into();
        // Insensible à la casse, sur nom / tâche / avancement.
        assert!(agent_matches(&w, "ALPHA"));
        assert!(agent_matches(&w, "compiler"));
        assert!(agent_matches(&w, "TESTS"));
        assert!(!agent_matches(&w, "zzz"));
        // Requête vide ou blanche = tout.
        assert!(agent_matches(&w, ""));
        assert!(agent_matches(&w, "   "));
        // Commande SSH cherchable sur l'agent SSH lui-même.
        let mut s = ssh("s1", Some("Alpha Worker"), AgentStatus::Running);
        s.command = Some("cargo test --release".into());
        assert!(agent_matches(&s, "CARGO"));
        assert!(agent_matches(&s, "release"));
        assert!(!agent_matches(&s, "npm"));
        // Filtrage intégré : une commande SSH garde son worker parent.
        let agents = vec![w.clone(), s, agent("Beta", AgentStatus::Done, None)];
        assert_eq!(
            noms_workers(&filter_agents(&agents, AgentFilter::All, true, "cargo")),
            vec!["Alpha Worker"]
        );
        assert_eq!(
            noms_workers(&filter_agents(&agents, AgentFilter::All, true, "beta")),
            vec!["Beta"]
        );
        assert!(filter_agents(&agents, AgentFilter::All, true, "zzz")
            .workers
            .is_empty());
        assert_eq!(
            noms_workers(&filter_agents(&agents, AgentFilter::All, true, "")),
            vec!["Alpha Worker", "Beta"]
        );
    }

    #[test]
    fn formats_systeme_humains() {
        assert_eq!(format_pct(68.7385), "69 %");
        assert_eq!(format_pct1(68.7385), "68,7 %");
        assert_eq!(format_kb(1719416), "1,6 Gio");
        assert_eq!(format_kb(2501388), "2,4 Gio");
        assert_eq!(format_kb(5688380), "5,4 Gio");
        assert_eq!(format_kb(383484), "374 Mio");
        assert_eq!(format_bytes(8053063680), "7,5 Gio");
        assert_eq!(format_bytes(650268672), "620 Mio");
        assert_eq!(format_uptime(5097), "1 h 24 min");
        assert_eq!(format_uptime(45), "45 s");
        assert_eq!(format_load(0.78), "0,78");
        assert_eq!(format_load(-1.5), "0,00");
        assert_eq!(format_uptime(12 * 60), "12 min");
        assert_eq!(
            format_uptime(2 * 86400 + 4 * 3600 + 12 * 60),
            "2 j 4 h 12 min"
        );
        assert_eq!(format_load(0.78), "0,78");
    }

    #[test]
    fn compteurs_filtres() {
        let agents = vec![
            agent("r1", AgentStatus::Running, None),
            agent("r2", AgentStatus::Running, None),
            agent("f1", AgentStatus::Failed, None),
            agent("b1", AgentStatus::Blocked, None),
            agent("d1", AgentStatus::Done, None),
            agent("d2", AgentStatus::Done, None),
            agent("d3", AgentStatus::Done, None),
            ssh("s1", Some("r1"), AgentStatus::Running),
            ssh("s2", Some("r1"), AgentStatus::Done),
            ssh("orph", None, AgentStatus::Running),
        ];
        let counts = filter_counts(&agents, AgentFilter::All, "");
        assert_eq!(counts.all, 7);
        assert_eq!(counts.running, 2);
        assert_eq!(counts.failed, 1);
        assert_eq!(counts.blocked, 1);
        assert_eq!(counts.done, 3);
        // SSH comptées à part, jamais dans les compteurs de statut.
        assert_eq!(counts.ssh, 3);
        // Cohérence compteur <-> liste filtrée, pour chaque filtre.
        for f in [
            AgentFilter::All,
            AgentFilter::Running,
            AgentFilter::Failed,
            AgentFilter::Blocked,
            AgentFilter::Done,
        ] {
            assert_eq!(
                filter_agents(&agents, f, true, "").workers.len(),
                counts.for_filter(f),
                "filtre {f:?}"
            );
        }
        // Libellés de boutons avec compteur.
        assert_eq!(filter_button_label(AgentFilter::Failed, 2), "Échecs · 2");
        assert_eq!(filter_button_label(AgentFilter::All, 7), "Tous · 7");
        assert_eq!(ssh_toggle_label(3), "Sessions SSH · 3");
        // La recherche resserre les compteurs de façon cohérente.
        let c2 = filter_counts(&agents, AgentFilter::All, "d2");
        assert_eq!(c2.all, 1);
        assert_eq!(c2.done, 1);
        assert_eq!(c2.running, 0);
        assert_eq!(
            filter_agents(&agents, AgentFilter::Done, true, "d2")
                .workers
                .len(),
            c2.for_filter(AgentFilter::Done)
        );
    }

    #[test]
    fn compteur_ssh_sous_filtre_cible() {
        // Régression review T11 : le compteur SSH suit le filtre courant
        // (+ recherche), pas tout l'univers de recherche. Les compteurs
        // agents, eux, restent sur l'univers de recherche.
        let agents = vec![
            agent("r1", AgentStatus::Running, None),
            agent("f1", AgentStatus::Failed, None),
            agent("d1", AgentStatus::Done, None),
            ssh("s-r1", Some("r1"), AgentStatus::Running),
            ssh("s-r2", Some("r1"), AgentStatus::Done),
            ssh("s-f1", Some("f1"), AgentStatus::Failed),
            ssh("orph-run", None, AgentStatus::Running),
            ssh("orph-fail", None, AgentStatus::Failed),
            ssh("orph-done", None, AgentStatus::Done),
        ];
        // Tous : 3 rattachées + 3 orphelines.
        let tous = filter_counts(&agents, AgentFilter::All, "");
        assert_eq!(tous.ssh, 6);
        assert_eq!(tous.all, 3);
        // Échecs : seule la session de f1 + l'orpheline en échec comptent,
        // alors que les compteurs agents restent ceux de la recherche.
        let echecs = filter_counts(&agents, AgentFilter::Failed, "");
        assert_eq!(echecs.ssh, 2, "compteur SSH sous filtre Échecs");
        assert_eq!(echecs.all, 3);
        assert_eq!(echecs.running, 1);
        assert_eq!(echecs.failed, 1);
        assert_eq!(echecs.done, 1);
        // Terminés : aucune rattachée, 1 orpheline terminée.
        assert_eq!(filter_counts(&agents, AgentFilter::Done, "").ssh, 1);
        // Bloqués : aucune session visible/révélable -> compteur 0.
        let bloques = filter_counts(&agents, AgentFilter::Blocked, "");
        assert_eq!(bloques.ssh, 0);
        assert_eq!(bloques.blocked, 0);
        // Cohérence compteur SSH <-> sessions de la liste filtrée, par filtre.
        for f in AgentFilter::ALL {
            let visible = filter_agents(&agents, f, true, "");
            let n: usize = visible.workers.iter().map(|g| g.ssh.len()).sum::<usize>()
                + visible.orphan_ssh.len();
            assert_eq!(filter_counts(&agents, f, "").ssh, n, "filtre {f:?}");
        }
        // La recherche resserre aussi le compteur SSH sous filtre ciblé :
        // « r1 » ne retient que r1, hors filtre Échecs -> 0 session.
        let cible = filter_counts(&agents, AgentFilter::Failed, "r1");
        assert_eq!(cible.ssh, 0);
        assert_eq!(cible.all, 1);
        assert_eq!(cible.running, 1);
        assert_eq!(cible.failed, 0);
    }

    #[test]
    fn historique_terminees_replie() {
        let agents = vec![
            agent("run", AgentStatus::Running, None),
            agent("done1", AgentStatus::Done, None),
            agent("fail", AgentStatus::Failed, None),
            agent("block", AgentStatus::Blocked, None),
            agent("done2", AgentStatus::Done, None),
            agent("unk", AgentStatus::Unknown("pause".into()), None),
        ];
        let v5 = group_agents_v5(filter_agents(&agents, AgentFilter::All, true, ""));
        let actifs: Vec<&str> = v5.actifs.iter().map(|g| g.agent.name.as_str()).collect();
        let histo: Vec<&str> = v5
            .historique
            .iter()
            .map(|g| g.agent.name.as_str())
            .collect();
        assert_eq!(histo, vec!["done1", "done2"]);
        // Échecs et bloqués restent dans « Actifs et échecs », jamais en historique.
        assert!(actifs.contains(&"fail"), "actifs : {actifs:?}");
        assert!(actifs.contains(&"block"), "actifs : {actifs:?}");
        assert!(actifs.contains(&"run"), "actifs : {actifs:?}");
        assert!(actifs.contains(&"unk"), "actifs : {actifs:?}");
        assert!(!histo.contains(&"fail"));
        // Replié par défaut en vue Tous.
        assert!(!history_default_open());
        assert_eq!(history_header_label(1), "Historique (1 terminé)");
        assert_eq!(history_header_label(3), "Historique (3 terminés)");
        assert_eq!(actifs_header_label(4), "Actifs et échecs (4)");
    }

    #[test]
    fn tri_actifs_avant_historique() {
        let t = |h: u32| {
            Some(
                Utc.with_ymd_and_hms(2026, 12, 21, h, 0, 0)
                    .unwrap()
                    .fixed_offset(),
            )
        };
        let agents = vec![
            agent("a10", AgentStatus::Running, t(10)),
            agent("b-none", AgentStatus::Running, None),
            agent("c12", AgentStatus::Failed, t(12)),
            agent("d10", AgentStatus::Blocked, t(10)),
            agent("e-none", AgentStatus::Running, None),
            agent("h09", AgentStatus::Done, t(9)),
            agent("h11", AgentStatus::Done, t(11)),
            agent("h-none", AgentStatus::Done, None),
            ssh("o08", None, AgentStatus::Done),
            ssh("o13", None, AgentStatus::Done),
        ];
        let mut agents = agents;
        agents[8].started_at = t(8);
        agents[9].started_at = t(13);
        let v5 = group_agents_v5(filter_agents(&agents, AgentFilter::All, true, ""));
        // started_at décroissant, sans-date en dernier, ordre stable à égalité.
        let actifs: Vec<&str> = v5.actifs.iter().map(|g| g.agent.name.as_str()).collect();
        assert_eq!(actifs, vec!["c12", "a10", "d10", "b-none", "e-none"]);
        let histo: Vec<&str> = v5
            .historique
            .iter()
            .map(|g| g.agent.name.as_str())
            .collect();
        assert_eq!(histo, vec!["h11", "h09", "h-none"]);
        let orph: Vec<&str> = v5.orphan_ssh.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(orph, vec!["o13", "o08"]);
    }

    #[test]
    fn carte_agent_riche_meta() {
        let debut = Utc
            .with_ymd_and_hms(2026, 12, 21, 6, 0, 0)
            .unwrap()
            .fixed_offset();
        let now = Utc.with_ymd_and_hms(2026, 12, 21, 6, 2, 0).unwrap();
        let running = agent("W", AgentStatus::Running, Some(debut));
        let meta = agent_card_meta(2, &running, 3, now);
        assert!(meta.starts_with("Sous-Agent 2 · démarré "), "méta : {meta}");
        assert!(meta.contains("· depuis "), "méta : {meta}");
        assert!(meta.contains("3 sessions SSH"), "méta : {meta}");
        // Singulier, et rien quand zéro session.
        assert!(agent_card_meta(2, &running, 1, now).contains("1 session SSH"));
        assert!(!agent_card_meta(2, &running, 1, now).contains("sessions SSH"));
        assert!(!agent_card_meta(2, &running, 0, now).contains("session SSH"));
        assert_eq!(ssh_sessions_label(1), "1 session SSH");
        assert_eq!(ssh_sessions_label(4), "4 sessions SSH");
        // Parent affiché quand présent, durée relative pour un terminé.
        let mut enfant = agent("W", AgentStatus::Done, Some(debut));
        enfant.parent = Some("Eve".into());
        let meta_done = agent_card_meta(5, &enfant, 0, now);
        assert!(meta_done.contains("parent Eve"), "méta : {meta_done}");
        assert!(meta_done.contains("il y a"), "méta : {meta_done}");
        // Sans horodatage : numéro + SSH seulement, aucun temps inventé.
        let sans = agent("W", AgentStatus::Done, None);
        assert_eq!(
            agent_card_meta(1, &sans, 2, now),
            "Sous-Agent 1 · 2 sessions SSH"
        );
    }

    #[test]
    fn etat_vide_et_reinitialisation() {
        assert_eq!(
            empty_state_label(AgentFilter::Failed, "", true),
            "Aucun agent en échec."
        );
        assert_eq!(
            empty_state_label(AgentFilter::Running, "", true),
            "Aucun agent en cours."
        );
        assert_eq!(
            empty_state_label(AgentFilter::Blocked, "", true),
            "Aucun agent bloqué."
        );
        assert_eq!(
            empty_state_label(AgentFilter::Done, "", true),
            "Aucun agent terminé."
        );
        assert_eq!(
            empty_state_label(AgentFilter::All, "", true),
            "Aucun sous-agent dans le snapshot."
        );
        assert_eq!(
            empty_state_label(AgentFilter::All, "cargo", true),
            "Aucun résultat pour « cargo »."
        );
        // État de vue : défauts session + réinitialisation complète.
        let mut view = AgentsViewState::default();
        assert_eq!(view.filter, AgentFilter::All);
        assert!(view.query.is_empty());
        assert!(view.show_ssh);
        assert!(!view.history_open);
        view.filter = AgentFilter::Failed;
        view.query = "cargo".into();
        view.show_ssh = false;
        view.history_open = true;
        view.reset();
        assert_eq!(view, AgentsViewState::default());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn etat_capture_dev_sans_souris() {
        // Injection d'état pour captures statiques (dev uniquement) :
        // parsing tolérant, défauts conservés sur entrée invalide.
        let v = agents_view_from_capture_spec("filter=failed;query=T09;ssh=0;history=1");
        assert_eq!(v.filter, AgentFilter::Failed);
        assert_eq!(v.query, "T09");
        assert!(!v.show_ssh);
        assert!(v.history_open);
        assert_eq!(
            agents_view_from_capture_spec("filter=done").filter,
            AgentFilter::Done
        );
        assert_eq!(
            agents_view_from_capture_spec(""),
            AgentsViewState::default()
        );
        assert_eq!(
            agents_view_from_capture_spec("nimporte;filter=xxx;ssh=2"),
            AgentsViewState::default()
        );
    }

    // --- T12 F3a : éditeur de configuration Eve ---

    fn write_result(
        id: &str,
        status: crate::data::EveWriteStatus,
    ) -> crate::data::EveFileWriteResult {
        crate::data::EveFileWriteResult {
            id: id.to_string(),
            status,
            new_sha256: None,
            mtime: None,
            backup_name: None,
            current_content: None,
            current_sha256: None,
            current_truncated: false,
            error: None,
        }
    }

    fn console_result(
        id: &str,
        exit: Option<i32>,
        error: Option<&str>,
    ) -> crate::data::EveCommandResult {
        crate::data::EveCommandResult {
            id: id.to_string(),
            exit,
            stdout: "sortie\n".to_string(),
            stderr: String::new(),
            duration_ms: 42,
            truncated: false,
            error: error.map(|e| e.to_string()),
        }
    }

    #[test]
    fn etat_console_execution() {
        let t0 = Utc::now();
        let mut empty = ConsoleState::default();
        // Idle : saisie vide -> Executer desactive.
        assert!(matches!(empty.phase, ConsolePhase::Idle));
        assert!(!empty.can_execute());
        assert!(empty.begin("c0".into(), t0).is_none(), "vide refuse");
        let mut cs = ConsoleState {
            input: "   ".into(),
            ..Default::default()
        };
        assert!(!cs.can_execute(), "blancs seuls refuses");
        // Envoi -> Running, Executer desactive, pas de double envoi.
        cs.input = "echo ok".into();
        assert!(cs.can_execute());
        let cmd = cs.begin("c1".into(), t0).expect("envoi accepte");
        assert_eq!(cmd, "echo ok");
        assert!(cs.is_running());
        assert!(!cs.can_execute(), "Running : Executer desactive");
        assert!(cs.begin("c2".into(), t0).is_none(), "double envoi refuse");
        // Id etranger ignore.
        assert!(!cs.apply_result(&console_result("autre", Some(0), None)));
        assert!(cs.is_running());
        // Resultat -> Done avec la commande d'origine.
        assert!(cs.apply_result(&console_result("c1", Some(0), None)));
        match &cs.phase {
            ConsolePhase::Done { result } => {
                assert_eq!(result.cmd, "echo ok");
                assert_eq!(result.exit, Some(0));
                assert_eq!(result.stdout, "sortie\n");
                assert_eq!(result.duration_ms, 42);
            }
            other => panic!("attendu Done, recu {other:?}"),
        }
        assert!(cs.can_execute(), "Done : nouvelle commande possible");
        // Nouvelle commande apres Done.
        cs.input = "false".into();
        assert!(cs.begin("c3".into(), t0).is_some());
        assert!(cs.apply_result(&console_result("c3", Some(1), None)));
        assert!(matches!(cs.phase, ConsolePhase::Done { .. }));
    }

    #[test]
    fn etat_console_sans_timeout_3600s() {
        let t0 = Utc::now();
        let mut cs = ConsoleState {
            input: "sleep 3600".into(),
            ..Default::default()
        };
        assert!(cs.begin("t1".into(), t0).is_some());
        // Aucune echeance : toujours Running apres 35 s, 1 h, ...
        assert_eq!(
            console_elapsed_secs(t0, t0 + chrono::Duration::seconds(3600)),
            3600
        );
        assert!(cs.is_running());
        assert!(!cs.can_execute(), "Running : pas de double envoi");
        assert!(cs.can_stop());
        // Le resultat, meme tres tardif, est accepte.
        assert!(cs.apply_result(&console_result("t1", Some(0), None)));
        assert!(matches!(cs.phase, ConsolePhase::Done { .. }));
        assert!(cs.can_execute(), "Done : commande suivante possible");
    }

    #[test]
    fn etat_console_arret_demande_et_resultat_arrete() {
        let t0 = Utc::now();
        // Arrêter refuse hors Running.
        let mut idle = ConsoleState::default();
        assert!(!idle.can_stop());
        assert!(idle.request_stop().is_none());
        let mut cs = ConsoleState {
            input: "sleep 60".into(),
            ..Default::default()
        };
        assert!(cs.begin("a1".into(), t0).is_some());
        // Demande d'arret : id en cours, etat Arrêt en cours.
        assert_eq!(cs.request_stop().as_deref(), Some("a1"));
        assert!(cs.is_running());
        assert!(!cs.can_stop(), "deja en arret : bouton desactive");
        assert!(cs.request_stop().is_none(), "pas de double annulation");
        assert!(!cs.can_execute());
        // Resultat arrete : Done, badge Arrêtée, console liberee.
        assert!(cs.apply_result(&console_result(
            "a1",
            None,
            Some("arrêtée par l'utilisateur")
        )));
        match &cs.phase {
            ConsolePhase::Done { result } => {
                assert_eq!(result.exit, None);
                assert_eq!(
                    console_badge_kind(result.exit, result.error.as_deref()),
                    ConsoleBadgeKind::Stopped
                );
                assert_eq!(
                    console_badge_label(result.exit, result.error.as_deref()),
                    "Arrêtée"
                );
            }
            other => panic!("attendu Done arrete, recu {other:?}"),
        }
        assert!(cs.can_execute(), "apres arret : commande suivante possible");
        assert!(cs.request_stop().is_none(), "Done : Arrêter refuse");
    }

    #[test]
    fn etat_console_echec_envoi_annulation_retour_running() {
        let t0 = Utc::now();
        let mut cs = ConsoleState {
            input: "sleep 60".into(),
            ..Default::default()
        };
        assert!(cs.begin("a2".into(), t0).is_some());
        assert_eq!(cs.request_stop().as_deref(), Some("a2"));
        // Echec d'envoi d'un autre id pendant l'arret : ignore.
        assert!(!cs.apply_send_failed("autre"));
        assert!(!cs.can_stop());
        // Echec d'envoi de l'annulation (meme id) : retour Running,
        // bouton reactif, message explicite, commande toujours en cours.
        assert!(cs.apply_send_failed("a2"));
        assert!(cs.is_running());
        assert!(cs.can_stop(), "bouton Arrêter reactif");
        match &cs.phase {
            ConsolePhase::Running { notice, .. } => {
                let notice = notice.as_deref().unwrap_or("");
                assert!(notice.contains("arrêt non envoyé"), "{notice}");
                assert!(notice.contains("continue"), "{notice}");
            }
            other => panic!("attendu Running, recu {other:?}"),
        }
        // Nouvel essai d'arret possible, puis resultat arrete.
        assert_eq!(cs.request_stop().as_deref(), Some("a2"));
        assert!(cs.apply_result(&console_result(
            "a2",
            None,
            Some("arrêtée par l'utilisateur")
        )));
        assert!(matches!(cs.phase, ConsolePhase::Done { .. }));
    }

    #[test]
    fn etat_console_deconnexion_pendant_arret_reactive_bouton() {
        let t0 = Utc::now();
        // Idle : rien a reactiver.
        let mut idle = ConsoleState::default();
        assert!(!idle.apply_disconnected());
        let mut cs = ConsoleState {
            input: "sleep 60".into(),
            ..Default::default()
        };
        assert!(cs.begin("d1".into(), t0).is_some());
        // Running sans arret demande : inchange, bouton deja actif.
        assert!(!cs.apply_disconnected());
        assert!(cs.can_stop());
        match &cs.phase {
            ConsolePhase::Running { notice, .. } => assert!(notice.is_none()),
            other => panic!("attendu Running, recu {other:?}"),
        }
        // Arret demande puis deconnexion WS : l'annulation n'a pas
        // abouti, retour Running reactif + notice explicite (le
        // bouton Arrêter repart apres reconnexion).
        assert_eq!(cs.request_stop().as_deref(), Some("d1"));
        assert!(!cs.can_stop());
        assert!(cs.apply_disconnected());
        assert!(cs.is_running());
        assert!(cs.can_stop(), "bouton Arrêter reactif");
        match &cs.phase {
            ConsolePhase::Running { notice, .. } => {
                let notice = notice.as_deref().unwrap_or("");
                assert!(notice.contains("déconnexion"), "{notice}");
                assert!(notice.contains("Arrêter"), "{notice}");
            }
            other => panic!("attendu Running, recu {other:?}"),
        }
        // Deuxieme deconnexion sans arret en cours : inchange.
        assert!(!cs.apply_disconnected());
        // Nouvel essai d'arret possible sur le meme id.
        assert_eq!(cs.request_stop().as_deref(), Some("d1"));
    }

    #[test]
    fn etat_console_reconciliation_historique() {
        let t0 = Utc::now();
        let entry = |id: &str, exit: Option<i32>, error: Option<&str>| {
            crate::data::EveCommandHistoryEntry {
                id: id.to_string(),
                ts: None,
                cmd: "sleep 60".to_string(),
                exit,
                duration_ms: 42000,
                truncated: false,
                stdout: "partiel\n".to_string(),
                stderr: String::new(),
                error: error.map(|e| e.to_string()),
            }
        };
        let mut cs = ConsoleState {
            input: "sleep 60".into(),
            ..Default::default()
        };
        assert!(cs.begin("h1".into(), t0).is_some());
        assert_eq!(cs.request_stop().as_deref(), Some("h1"));
        // Historique sans notre id : toujours Running.
        assert!(!cs.apply_history(&[entry("autre", Some(0), None)]));
        assert!(cs.is_running());
        // Resultat arrive pendant la deconnexion, retrouve dans
        // l'historique charge : Done, badge Arrêtée.
        assert!(cs.apply_history(&[entry("h1", None, Some("arrêtée par l'utilisateur"))]));
        match &cs.phase {
            ConsolePhase::Done { result } => {
                assert_eq!(result.exit, None);
                assert_eq!(result.stdout, "partiel\n");
                assert_eq!(result.duration_ms, 42000);
                assert_eq!(
                    console_badge_kind(result.exit, result.error.as_deref()),
                    ConsoleBadgeKind::Stopped
                );
                assert_eq!(
                    console_badge_label(result.exit, result.error.as_deref()),
                    "Arrêtée"
                );
            }
            other => panic!("attendu Done, recu {other:?}"),
        }
        assert!(cs.can_execute(), "Done : commande suivante possible");
        // Deja Done : pas de re-reconciliation.
        assert!(!cs.apply_history(&[entry("h1", Some(0), None)]));
        // Badge selon exit : echec code 3 retrouve dans l'historique.
        let mut cs2 = ConsoleState {
            input: "false".into(),
            ..Default::default()
        };
        assert!(cs2.begin("h2".into(), t0).is_some());
        assert!(cs2.apply_history(&[entry("h2", Some(3), None)]));
        match &cs2.phase {
            ConsolePhase::Done { result } => {
                assert_eq!(
                    console_badge_kind(result.exit, result.error.as_deref()),
                    ConsoleBadgeKind::Failure
                );
                assert_eq!(
                    console_badge_label(result.exit, result.error.as_deref()),
                    "Échec · code 3"
                );
            }
            other => panic!("attendu Done, recu {other:?}"),
        }
    }

    #[test]
    fn etat_console_echec_envoi() {
        let t0 = Utc::now();
        let mut cs = ConsoleState {
            input: "echo y".into(),
            ..Default::default()
        };
        assert!(cs.begin("s1".into(), t0).is_some());
        // Echec d'envoi d'un autre id : ignore.
        assert!(!cs.apply_send_failed("autre"));
        assert!(cs.is_running());
        // Echec d'envoi du bon id -> Error, reessai possible.
        assert!(cs.apply_send_failed("s1"));
        match &cs.phase {
            ConsolePhase::Error { message, .. } => {
                assert!(message.contains("envoi impossible"), "{message}");
            }
            other => panic!("attendu Error, recu {other:?}"),
        }
        assert!(cs.can_execute());
        // Aucun resultat tardif accepte apres echec d'envoi (jamais parti).
        assert!(!cs.apply_result(&console_result("s1", Some(0), None)));
    }

    #[test]
    fn console_formatages() {
        assert_eq!(format_duration_ms(0), "0 ms");
        assert_eq!(format_duration_ms(123), "123 ms");
        assert_eq!(format_duration_ms(999), "999 ms");
        assert_eq!(format_duration_ms(1000), "1,0 s");
        assert_eq!(format_duration_ms(1234), "1,2 s");
        assert_eq!(format_duration_ms(30000), "30,0 s");
        assert_eq!(format_duration_ms(65000), "1 min 05 s");
        // Badges : succes / echec / timeout / sans code.
        assert_eq!(console_badge_label(Some(0), None), "Succès · code 0");
        assert_eq!(console_badge_label(Some(3), None), "Échec · code 3");
        assert_eq!(console_badge_label(None, Some("timeout 30 s")), "Timeout");
        // Arrêtée prioritaire sur timeout/erreur generique.
        assert_eq!(
            console_badge_label(None, Some("arrêtée par l'utilisateur")),
            "Arrêtée"
        );
        assert_eq!(
            console_badge_kind(None, Some("arrêtée par l'utilisateur")),
            ConsoleBadgeKind::Stopped
        );
        assert_eq!(
            console_badge_label(None, Some("spawn impossible: x")),
            "Erreur"
        );
        assert_eq!(console_badge_kind(Some(0), None), ConsoleBadgeKind::Success);
        assert_eq!(console_badge_kind(Some(2), None), ConsoleBadgeKind::Failure);
        assert_eq!(
            console_badge_kind(None, Some("timeout 30 s")),
            ConsoleBadgeKind::Timeout
        );
        assert_eq!(console_badge_kind(None, None), ConsoleBadgeKind::Error);
        // Historique : error arretée -> Arrêtée, sinon comportement
        // actuel (anciennes lignes sans error : exit null = sans code).
        assert_eq!(history_badge_label(None, None), "Sans code");
        assert_eq!(history_badge_label(Some(0), None), "Succès · code 0");
        assert_eq!(
            history_badge_label(None, Some("arrêtée par l'utilisateur")),
            "Arrêtée"
        );
        assert_eq!(
            history_badge_kind(None, Some("arrêtée par l'utilisateur")),
            ConsoleBadgeKind::Stopped
        );
        assert_eq!(history_badge_kind(None, None), ConsoleBadgeKind::Timeout);
        // Historique = badges console, seul None/None est special :
        // timeout/erreur generique/exit priment comme en direct.
        assert_eq!(history_badge_label(None, Some("timeout 30 s")), "Timeout");
        assert_eq!(
            history_badge_kind(None, Some("timeout 30 s")),
            ConsoleBadgeKind::Timeout
        );
        assert_eq!(
            history_badge_label(None, Some("spawn impossible: x")),
            "Erreur"
        );
        assert_eq!(
            history_badge_kind(None, Some("spawn impossible: x")),
            ConsoleBadgeKind::Error
        );
        assert_eq!(
            history_badge_label(Some(0), Some("arrêtée par l'utilisateur")),
            "Succès · code 0"
        );
        assert_eq!(
            history_badge_kind(Some(0), Some("arrêtée par l'utilisateur")),
            ConsoleBadgeKind::Success
        );
        // Commande tronquee une ligne.
        assert_eq!(console_cmd_label("echo ok", 20), "echo ok");
        assert_eq!(
            console_cmd_label("echo tres-longue-commande", 10),
            "echo tres-..."
        );
        assert_eq!(console_cmd_label("ligne1\nligne2", 20), "ligne1...");
        // Temps ecoule depuis le debut, borne a zero.
        let t0 = Utc::now();
        assert_eq!(
            console_elapsed_secs(t0, t0 + chrono::Duration::seconds(65)),
            65
        );
        assert_eq!(
            console_elapsed_secs(t0 + chrono::Duration::seconds(9), t0),
            0
        );
    }

    #[test]
    fn etat_editeur_modifie() {
        let mut ed = EditorState::new("ligne 1\nligne 2\n".into(), "sha-base".into(), false);
        assert!(!ed.is_modified(), "chargé = propre");
        assert!(!ed.can_save(), "propre : Enregistrer désactivé");
        assert_eq!(ed.save, SaveState::Idle);

        ed.buffer.push_str("ligne 3\n");
        assert!(ed.is_modified(), "tampon différent = modifié");
        assert!(ed.can_save());

        ed.buffer = "ligne 1\nligne 2\n".into();
        assert!(!ed.is_modified(), "retour au contenu chargé = propre");

        // Envoi -> Saving, double envoi refusé.
        ed.buffer.push_str("modif\n");
        assert!(ed.begin_save("w1".into()));
        assert_eq!(ed.save, SaveState::Saving);
        assert!(!ed.can_save(), "envoi en cours : désactivé");
        assert!(!ed.begin_save("w2".into()), "pas de double envoi");

        // Résultat d'un autre id : ignoré.
        let mut other = write_result("autre", crate::data::EveWriteStatus::Ok);
        other.new_sha256 = Some("sha-x".into());
        assert!(!ed.apply_result(&other));
        assert_eq!(ed.save, SaveState::Saving);

        // ok -> Saved, base et contenu chargé mis à jour, backup retenu.
        let mut ok = write_result("w1", crate::data::EveWriteStatus::Ok);
        ok.new_sha256 = Some("sha-nouveau".into());
        ok.backup_name = Some("TOOLS.md.bak-20261221-120000".into());
        assert!(ed.apply_result(&ok));
        assert_eq!(
            ed.save,
            SaveState::Saved {
                backup: Some("TOOLS.md.bak-20261221-120000".into())
            }
        );
        assert_eq!(ed.base_sha256, "sha-nouveau");
        assert!(
            !ed.is_modified(),
            "après ok, le tampon est le contenu chargé"
        );
        assert_eq!(
            ed.last_backup.as_deref(),
            Some("TOOLS.md.bak-20261221-120000")
        );

        // Erreur -> tampon conservé, réessai possible.
        ed.buffer.push_str("encore\n");
        assert!(ed.begin_save("w3".into()));
        let mut err = write_result("w3", crate::data::EveWriteStatus::Error);
        err.error = Some("contenu vide refusé".into());
        assert!(ed.apply_result(&err));
        assert_eq!(ed.save, SaveState::Error("contenu vide refusé".into()));
        assert!(ed.is_modified());
        assert!(ed.can_save(), "réessai possible après erreur");

        // Timeout 15 s -> erreur explicite, état conservé.
        assert!(ed.begin_save("w4".into()));
        assert!(ed.apply_timeout());
        match &ed.save {
            SaveState::Error(msg) => assert!(msg.contains("pas de réponse"), "{msg}"),
            other => panic!("attendu Error timeout, reçu {other:?}"),
        }
        assert!(ed.can_save());

        // Envoi WS impossible -> erreur, réessai possible.
        assert!(ed.begin_save("w5".into()));
        assert!(ed.apply_send_failed());
        assert!(matches!(ed.save, SaveState::Error(_)));
        assert!(ed.can_save());

        // Fichier truncated : édition désactivée.
        let mut big = EditorState::new("x".into(), "sha".into(), true);
        big.buffer.push('y');
        assert!(!big.can_save(), "truncated : pas d'enregistrement");

        // Synchronisation eve-info : propre suit, modifié n'est pas écrasé.
        let mut sync = EditorState::new("v1".into(), "s1".into(), false);
        sync.sync_from_info("v2".into(), "s2".into(), false);
        assert_eq!(sync.buffer, "v2");
        assert_eq!(sync.base_sha256, "s2");
        sync.buffer = "local".into();
        sync.sync_from_info("v3".into(), "s3".into(), false);
        assert_eq!(sync.buffer, "local", "modifications locales préservées");
        assert_eq!(sync.base_sha256, "s2", "base inchangée tant que modifié");
        sync.force_reload("v3".into(), "s3".into(), false);
        assert_eq!(sync.buffer, "v3");
        assert!(!sync.is_modified());
    }

    #[test]
    fn dialogue_conflit_flux() {
        // Chemin Écraser : conflit -> réémission avec current_sha256 -> ok.
        let mut ed = EditorState::new("base\n".into(), "sha-base".into(), false);
        ed.buffer = "ma version\n".into();
        assert!(ed.begin_save("w1".into()));
        let mut conflict = write_result("w1", crate::data::EveWriteStatus::Conflict);
        conflict.current_content = Some("version VM\n".into());
        conflict.current_sha256 = Some("sha-vm".into());
        assert!(ed.apply_result(&conflict));
        match &ed.save {
            SaveState::Conflict {
                current_content,
                current_sha256,
                ..
            } => {
                assert_eq!(current_content, "version VM\n");
                assert_eq!(current_sha256, "sha-vm");
            }
            other => panic!("attendu Conflict, reçu {other:?}"),
        }
        assert_eq!(
            ed.buffer, "ma version\n",
            "tampon préservé pendant le conflit"
        );
        assert!(!ed.can_save(), "pas d'envoi direct pendant le dialogue");

        let (content, base) = ed.begin_overwrite("w2".into()).expect("écraser réémet");
        assert_eq!(content, "ma version\n");
        assert_eq!(base, "sha-vm", "Écraser utilise current_sha256 comme base");
        assert_eq!(ed.save, SaveState::Saving);
        let mut ok = write_result("w2", crate::data::EveWriteStatus::Ok);
        ok.new_sha256 = Some("sha-final".into());
        ok.backup_name = Some("TOOLS.md.bak-20261221-120100".into());
        assert!(ed.apply_result(&ok));
        assert!(matches!(ed.save, SaveState::Saved { .. }));
        assert_eq!(ed.base_sha256, "sha-final");
        assert!(!ed.is_modified());

        // Chemin Recharger : le tampon devient la version VM, propre.
        let mut ed = EditorState::new("base\n".into(), "sha-base".into(), false);
        ed.buffer = "ma version\n".into();
        assert!(ed.begin_save("w1".into()));
        let mut conflict = write_result("w1", crate::data::EveWriteStatus::Conflict);
        conflict.current_content = Some("version VM\n".into());
        conflict.current_sha256 = Some("sha-vm".into());
        assert!(ed.apply_result(&conflict));
        assert!(ed.resolve_conflict_reload());
        assert_eq!(ed.buffer, "version VM\n");
        assert_eq!(ed.base_sha256, "sha-vm");
        assert!(!ed.is_modified());
        assert_eq!(ed.save, SaveState::Idle);

        // Chemin Annuler : dialogue fermé, modifications conservées.
        let mut ed = EditorState::new("base\n".into(), "sha-base".into(), false);
        ed.buffer = "ma version\n".into();
        assert!(ed.begin_save("w1".into()));
        let mut conflict = write_result("w1", crate::data::EveWriteStatus::Conflict);
        conflict.current_content = Some("version VM\n".into());
        conflict.current_sha256 = Some("sha-vm".into());
        assert!(ed.apply_result(&conflict));
        assert!(ed.cancel_conflict());
        assert_eq!(ed.save, SaveState::Idle);
        assert!(ed.is_modified(), "annuler garde les modifications");
        assert_eq!(ed.base_sha256, "sha-base", "base d'origine conservée");

        // Hors conflit, les résolutions sont sans effet.
        assert!(!ed.resolve_conflict_reload());
        assert!(ed.begin_overwrite("w9".into()).is_none());
        assert!(!ed.cancel_conflict());
    }

    #[test]
    fn edition_en_vol_reste_modifiee_apres_ok() {
        // Des caracteres tapes pendant l'aller-retour bridge ne
        // sont pas « Enregistres » : seul le contenu envoye au
        // moment de begin_save devient le contenu charge.
        let mut ed = EditorState::new("base\n".into(), "sha-base".into(), false);
        ed.buffer = "envoye\n".into();
        assert!(ed.begin_save("w1".into()));
        ed.buffer.push_str("tape en vol\n");
        let mut ok = write_result("w1", crate::data::EveWriteStatus::Ok);
        ok.new_sha256 = Some("sha-nouveau".into());
        ok.backup_name = Some("TOOLS.md.bak-20261221-120200".into());
        assert!(ed.apply_result(&ok));
        assert_eq!(
            ed.loaded, "envoye\n",
            "loaded = contenu envoye, pas le tampon courant"
        );
        assert_eq!(ed.base_sha256, "sha-nouveau");
        assert!(ed.is_modified(), "l'edition en vol reste a enregistrer");
        assert!(ed.can_save(), "Enregistrer redevient actif");
        assert_eq!(
            ed.save,
            SaveState::Saved {
                backup: Some("TOOLS.md.bak-20261221-120200".into())
            },
            "etat Saved coherent malgre l'edition en vol"
        );
        // Sans edition en vol : propre apres ok (inchange).
        assert!(ed.begin_save("w2".into()));
        let mut ok2 = write_result("w2", crate::data::EveWriteStatus::Ok);
        ok2.new_sha256 = Some("sha-final".into());
        assert!(ed.apply_result(&ok2));
        assert!(!ed.is_modified());
        assert_eq!(ed.loaded, "envoye\ntape en vol\n");

        // Meme semantique sur le chemin Ecraser (begin_overwrite).
        let mut ed = EditorState::new("base\n".into(), "sha-base".into(), false);
        ed.buffer = "ma version\n".into();
        assert!(ed.begin_save("w1".into()));
        let mut conflict = write_result("w1", crate::data::EveWriteStatus::Conflict);
        conflict.current_content = Some("version VM\n".into());
        conflict.current_sha256 = Some("sha-vm".into());
        assert!(ed.apply_result(&conflict));
        let (content, _) = ed.begin_overwrite("w2".into()).expect("ecraser reemet");
        assert_eq!(content, "ma version\n");
        ed.buffer.push_str("en vol\n");
        let mut ok = write_result("w2", crate::data::EveWriteStatus::Ok);
        ok.new_sha256 = Some("sha-ecrase".into());
        assert!(ed.apply_result(&ok));
        assert_eq!(ed.loaded, "ma version\n");
        assert!(
            ed.is_modified(),
            "edition en vol apres Ecraser : toujours modifiee"
        );
        assert!(ed.can_save());
    }

    #[test]
    fn conflit_sans_version_vm_refuse() {
        // Un conflit sans contenu actuel et/ou sans sha actuel ne
        // doit jamais ouvrir le dialogue (Recharger vers un
        // tampon vide) : erreur explicite, editeur inchange.
        for (content, sha) in [
            (None, None),
            (Some("version VM\n".to_string()), None),
            (None, Some("sha-vm".to_string())),
            (Some("version VM\n".to_string()), Some(String::new())),
        ] {
            let mut ed = EditorState::new("base\n".into(), "sha-base".into(), false);
            ed.buffer = "ma version\n".into();
            assert!(ed.begin_save("w1".into()));
            let mut conflict = write_result("w1", crate::data::EveWriteStatus::Conflict);
            conflict.current_content = content;
            conflict.current_sha256 = sha;
            assert!(ed.apply_result(&conflict));
            assert!(
                matches!(ed.save, SaveState::Error(_)),
                "conflit incomplet -> Error, recu {:?}",
                ed.save
            );
            assert_eq!(ed.buffer, "ma version\n", "tampon inchange");
            assert_eq!(ed.loaded, "base\n", "contenu charge inchange");
            assert_eq!(ed.base_sha256, "sha-base");
            assert!(!ed.resolve_conflict_reload(), "pas de Recharger possible");
            assert!(ed.can_save(), "reessai possible apres l'erreur");
        }
    }

    #[test]
    fn conflit_tronque_recharge_non_enregistrable() {
        // Recharger un conflit tronque (contenu VM plafonne) :
        // l'editeur reprend le contenu partiel mais reste non
        // enregistrable tant que le contenu n'est pas complet.
        let mut ed = EditorState::new("base\n".into(), "sha-base".into(), false);
        ed.buffer = "ma version\n".into();
        assert!(ed.begin_save("w1".into()));
        let mut conflict = write_result("w1", crate::data::EveWriteStatus::Conflict);
        conflict.current_content = Some("version VM partielle".into());
        conflict.current_sha256 = Some("sha-vm".into());
        conflict.current_truncated = true;
        assert!(ed.apply_result(&conflict));
        assert!(ed.resolve_conflict_reload());
        assert_eq!(ed.buffer, "version VM partielle");
        assert!(ed.truncated, "le rechargement conserve le drapeau tronque");
        ed.buffer.push('x');
        assert!(ed.is_modified());
        assert!(
            !ed.can_save(),
            "contenu incomplet : jamais reenregistre par-dessus la VM"
        );
    }

    #[test]
    fn recharger_refuse_pendant_envoi_et_conflit() {
        // Le Recharger explicite ne doit ni annuler un envoi en
        // vol ni contourner le dialogue de conflit.
        let mut ed = EditorState::new("base\n".into(), "sha-base".into(), false);
        ed.buffer = "ma version\n".into();
        assert!(ed.begin_save("w1".into()));
        assert!(!ed.force_reload("autre\n".into(), "sha-autre".into(), false));
        assert_eq!(ed.save, SaveState::Saving, "envoi en vol preserve");
        assert_eq!(ed.buffer, "ma version\n");
        assert_eq!(ed.pending_id.as_deref(), Some("w1"));
        // Le resultat de l'envoi preserve s'applique toujours.
        let mut ok = write_result("w1", crate::data::EveWriteStatus::Ok);
        ok.new_sha256 = Some("sha-nouveau".into());
        assert!(ed.apply_result(&ok));
        assert_eq!(ed.base_sha256, "sha-nouveau");

        // Pendant un conflit : Recharger explicite refuse, le
        // dialogue reste le seul chemin.
        let mut ed = EditorState::new("base\n".into(), "sha-base".into(), false);
        ed.buffer = "ma version\n".into();
        assert!(ed.begin_save("w1".into()));
        let mut conflict = write_result("w1", crate::data::EveWriteStatus::Conflict);
        conflict.current_content = Some("version VM\n".into());
        conflict.current_sha256 = Some("sha-vm".into());
        assert!(ed.apply_result(&conflict));
        assert!(!ed.force_reload("autre\n".into(), "sha-autre".into(), false));
        assert!(matches!(ed.save, SaveState::Conflict { .. }));
        assert_eq!(ed.buffer, "ma version\n");
        // Apres Annuler, Recharger redevient possible.
        assert!(ed.cancel_conflict());
        assert!(ed.force_reload("autre\n".into(), "sha-autre".into(), false));
        assert_eq!(ed.buffer, "autre\n");
        assert_eq!(ed.base_sha256, "sha-autre");
        assert!(!ed.is_modified());
    }

    #[test]
    fn attente_application_flux() {
        // pending : Saving -> WaitingApplication, id et snapshot
        // conservés, Enregistrer et Recharger bloqués comme en envoi.
        let mut ed = EditorState::new("base\n".into(), "sha-base".into(), false);
        ed.buffer = "envoyé\n".into();
        assert!(ed.begin_save("w1".into()));
        let pending = write_result("w1", crate::data::EveWriteStatus::Pending);
        assert!(ed.apply_result(&pending));
        assert_eq!(ed.save, SaveState::WaitingApplication);
        assert_eq!(
            ed.pending_id.as_deref(),
            Some("w1"),
            "pending conserve l'id"
        );
        assert_eq!(
            ed.sent_snapshot.as_deref(),
            Some("envoyé\n"),
            "pending conserve le snapshot"
        );
        assert!(!ed.can_save(), "attente : Enregistrer désactivé");
        assert!(
            !ed.begin_save("w2".into()),
            "pas de double envoi pendant l'attente"
        );
        assert!(
            !ed.force_reload("autre\n".into(), "sha-autre".into(), false),
            "Recharger refusé pendant l'attente"
        );
        assert_eq!(ed.buffer, "envoyé\n");
        // Second pending : idempotent.
        assert!(ed.apply_result(&pending));
        assert_eq!(ed.save, SaveState::WaitingApplication);
        assert_eq!(ed.pending_id.as_deref(), Some("w1"));
        // pending d'un id étranger : ignoré.
        let foreign = write_result("autre", crate::data::EveWriteStatus::Pending);
        assert!(!ed.apply_result(&foreign));
        assert_eq!(ed.save, SaveState::WaitingApplication);
        // ok final : seul le contenu envoyé devient le contenu chargé.
        ed.buffer.push_str("tapé en attente\n");
        let mut ok = write_result("w1", crate::data::EveWriteStatus::Ok);
        ok.new_sha256 = Some("sha-nouveau".into());
        ok.backup_name = Some("TOOLS.md.bak-20261221-130000".into());
        assert!(ed.apply_result(&ok));
        assert!(matches!(ed.save, SaveState::Saved { .. }));
        assert_eq!(ed.loaded, "envoyé\n");
        assert_eq!(ed.base_sha256, "sha-nouveau");
        assert!(
            ed.is_modified(),
            "édition pendant l'attente reste à enregistrer"
        );
        assert!(ed.can_save());

        // WaitingApplication -> Conflict : le dialogue s'ouvre.
        let mut ed = EditorState::new("base\n".into(), "sha-base".into(), false);
        ed.buffer = "ma version\n".into();
        assert!(ed.begin_save("w1".into()));
        assert!(ed.apply_result(&write_result("w1", crate::data::EveWriteStatus::Pending)));
        let mut conflict = write_result("w1", crate::data::EveWriteStatus::Conflict);
        conflict.current_content = Some("version VM\n".into());
        conflict.current_sha256 = Some("sha-vm".into());
        assert!(ed.apply_result(&conflict));
        assert!(matches!(ed.save, SaveState::Conflict { .. }));
        assert_eq!(ed.buffer, "ma version\n");

        // WaitingApplication -> Error : tampon conservé, réessai possible.
        let mut ed = EditorState::new("base\n".into(), "sha-base".into(), false);
        ed.buffer = "ma version\n".into();
        assert!(ed.begin_save("w1".into()));
        assert!(ed.apply_result(&write_result("w1", crate::data::EveWriteStatus::Pending)));
        let mut err = write_result("w1", crate::data::EveWriteStatus::Error);
        err.error = Some("application refusée".into());
        assert!(ed.apply_result(&err));
        assert_eq!(ed.save, SaveState::Error("application refusée".into()));
        assert!(ed.can_save());
    }

    #[test]
    fn attente_application_timeouts() {
        // Timeout en Saving : message 15 s (bridge sans réponse).
        let mut ed = EditorState::new("base\n".into(), "sha-base".into(), false);
        ed.buffer = "ma version\n".into();
        assert!(ed.begin_save("w1".into()));
        assert!(ed.apply_timeout());
        match &ed.save {
            SaveState::Error(msg) => {
                assert!(msg.contains("15 s"), "{msg}");
                assert!(!msg.contains("10 min"), "{msg}");
            }
            other => panic!("attendu Error timeout Saving, reçu {other:?}"),
        }
        // Timeout en WaitingApplication : erreur distincte 10 min,
        // tampon et base conservés, réessai possible.
        let mut ed = EditorState::new("base\n".into(), "sha-base".into(), false);
        ed.buffer = "ma version\n".into();
        assert!(ed.begin_save("w1".into()));
        assert!(ed.apply_result(&write_result("w1", crate::data::EveWriteStatus::Pending)));
        assert!(ed.apply_timeout());
        match &ed.save {
            SaveState::Error(msg) => {
                assert!(msg.contains("10 min"), "{msg}");
                assert!(msg.contains("sans réponse"), "{msg}");
            }
            other => panic!("attendu Error timeout attente, reçu {other:?}"),
        }
        assert_eq!(ed.buffer, "ma version\n");
        assert_eq!(ed.base_sha256, "sha-base");
        assert_eq!(ed.pending_id, None);
        assert!(ed.can_save(), "réessai possible après timeout d'attente");
        // Hors envoi/attente : apply_timeout sans effet.
        assert!(!ed.apply_timeout());
    }

    #[test]
    fn send_failed_pendant_attente() {
        // Invariant : tout retrait de save_pending transite
        // l'éditeur, y compris en attente d'application.
        let mut ed = EditorState::new("base\n".into(), "sha-base".into(), false);
        ed.buffer = "ma version\n".into();
        assert!(ed.begin_save("w1".into()));
        assert!(ed.apply_result(&write_result("w1", crate::data::EveWriteStatus::Pending)));
        assert!(ed.apply_send_failed());
        match &ed.save {
            SaveState::Error(msg) => assert!(msg.contains("chat déconnecté"), "{msg}"),
            other => panic!("attendu Error send_failed, reçu {other:?}"),
        }
        assert_eq!(ed.pending_id, None);
        assert_eq!(ed.buffer, "ma version\n");
        assert!(ed.can_save());
    }

    #[test]
    fn deconnexion_pendant_envoi_et_attente() {
        // Saving : erreur immédiate, tampon et base conservés.
        let mut ed = EditorState::new("base\n".into(), "sha-base".into(), false);
        ed.buffer = "ma version\n".into();
        assert!(ed.begin_save("w1".into()));
        assert!(ed.apply_disconnected());
        match &ed.save {
            SaveState::Error(msg) => {
                assert!(msg.contains("connexion perdue"), "{msg}");
                assert!(msg.contains("réessai possible"), "{msg}");
            }
            other => panic!("attendu Error déconnexion, reçu {other:?}"),
        }
        assert_eq!(ed.buffer, "ma version\n");
        assert_eq!(ed.base_sha256, "sha-base");
        assert_eq!(ed.pending_id, None);
        assert!(ed.can_save());
        // WaitingApplication : même contrat, message d'attente.
        let mut ed = EditorState::new("base\n".into(), "sha-base".into(), false);
        ed.buffer = "ma version\n".into();
        assert!(ed.begin_save("w1".into()));
        assert!(ed.apply_result(&write_result("w1", crate::data::EveWriteStatus::Pending)));
        assert!(ed.apply_disconnected());
        match &ed.save {
            SaveState::Error(msg) => assert!(msg.contains("pendant l'attente"), "{msg}"),
            other => panic!("attendu Error déconnexion attente, reçu {other:?}"),
        }
        assert!(ed.can_save());
        // Hors envoi/attente : sans effet.
        assert!(!ed.apply_disconnected());
    }

    #[test]
    fn recherche_occurrences_editeur() {
        let text = "Eve parle.\nEve écoute eve.\nRien ici.\nEVE finale\n";
        let positions = search_occurrences(text, "eve");
        assert_eq!(positions.len(), 4, "insensible à la casse : {positions:?}");
        assert_eq!(positions[0], 0);
        assert_eq!(&text[positions[1]..positions[1] + 3], "Eve");
        assert_eq!(occurrence_label(positions.len()), "4 occurrence(s)");

        // Navigation suivante/précédente avec bouclage.
        assert_eq!(next_occurrence(&positions, 0), Some(positions[1]));
        assert_eq!(
            next_occurrence(&positions, *positions.last().unwrap()),
            Some(positions[0]),
            "bouclage en fin"
        );
        assert_eq!(
            prev_occurrence(&positions, positions[1]),
            Some(positions[0])
        );
        assert_eq!(
            prev_occurrence(&positions, positions[0]),
            Some(*positions.last().unwrap()),
            "bouclage en début"
        );

        // Cas limites : aiguille vide, aucune occurrence, chevauchements.
        assert!(search_occurrences(text, "").is_empty());
        assert!(search_occurrences(text, "introuvable").is_empty());
        assert_eq!(occurrence_label(0), "0 occurrence(s)");
        assert_eq!(next_occurrence(&[], 0), None);
        assert_eq!(
            search_occurrences("aaa", "aa"),
            vec![0],
            "sans chevauchement"
        );
        // Accents : offsets en octets valides sur frontière de caractère.
        let accented = "préférence puis Préférence";
        let pos = search_occurrences(accented, "préférence");
        assert_eq!(pos.len(), 2);
        assert!(accented.is_char_boundary(pos[1]));
    }

    #[test]
    fn eve_helpers_affichage() {
        assert_eq!(sha_short("02b928ae40fb0000"), "02b928ae");
        assert_eq!(sha_short("abc"), "abc");
        assert_eq!(format_size_bytes(512), "512 o");
        assert_eq!(format_size_bytes(2048), "2,0 Kio");
        assert_eq!(format_size_bytes(3 * 1024 * 1024), "3,0 Mio");
        assert!(eve_text_matches("Code-Review skill", "review"));
        assert!(eve_text_matches("nimporte", ""));
        assert!(!eve_text_matches("rustc", "node"));
    }
    // --- T15 15c : cartes de voies (fonctions pures) ---

    fn lane15(index: usize, running: bool) -> crate::executor::LaneStatus {
        crate::executor::LaneStatus {
            index,
            worker: running.then(|| "T15 - worker".to_string()),
            affinity: Some("T15 - affinité".to_string()),
            running_id: running.then(|| format!("cmd-{index}")),
            cmd: running.then(|| "cargo test".to_string()),
            tags: if running {
                vec!["heavy".to_string()]
            } else {
                Vec::new()
            },
            started_ts: running.then(|| "2026-12-22T02:00:00Z".to_string()),
            latency_ms: running.then_some(2500),
            queue_depth: running.then_some(2),
        }
    }

    fn snapshot15(single_queue: bool, cpu_pct: Option<u32>) -> crate::executor::LanesSnapshot {
        crate::executor::LanesSnapshot {
            lanes: vec![lane15(0, true), lane15(1, true), lane15(2, false)],
            single_queue,
            effective_lanes: if single_queue { 1 } else { 3 },
            pending_count: 2,
            cpu_pct,
            deferred: Vec::new(),
        }
    }

    #[test]
    fn carte_voie_libre_occupee() {
        assert_eq!(lane_card_label(&lane15(2, false)), "Voie 2 \u{00b7} libre");
        assert_eq!(
            lane_card_label(&lane15(0, true)),
            "Voie 0 \u{00b7} en cours"
        );
        assert_eq!(lanes_active_count(&snapshot15(false, Some(40))), 2);
        assert_eq!(
            lanes_active_label(&snapshot15(false, Some(40))),
            "2 voies actives"
        );
        // Worker carte = commande en cours, affinité seulement libre.
        assert_eq!(lane_worker_label(&lane15(0, true)), "T15 - worker");
        assert_eq!(
            lane_worker_label(&lane15(2, false)),
            "assignée à T15 - affinité"
        );
        let mut sans_worker = lane15(0, true);
        sans_worker.worker = None;
        assert_eq!(lane_worker_label(&sans_worker), "sans worker assigné");
        let mut libre = lane15(2, false);
        libre.affinity = None;
        assert_eq!(lane_worker_label(&libre), "En attente d'une commande.");
    }

    #[test]
    fn duree_voie_format() {
        // Format partagé elapsed_label (ponytail : un seul format).
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-22T02:02:05Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(
            lane_duration_label(Some("2026-12-22T02:00:00Z"), now).as_deref(),
            Some("2 min 05 s")
        );
        assert_eq!(
            lane_duration_label(Some("2026-12-22T02:02:05Z"), now).as_deref(),
            Some("0 s")
        );
        assert_eq!(lane_duration_label(None, now), None);
        assert_eq!(lane_duration_label(Some("pas-une-date"), now), None);
    }

    #[test]
    fn historique_avec_voie() {
        assert_eq!(
            history_lane_prefix(Some(2), &CmdState::Success).as_deref(),
            Some("voie 2 \u{00b7} code 0")
        );
        assert_eq!(
            history_lane_prefix(Some(1), &CmdState::Failed(130)).as_deref(),
            Some("voie 1 \u{00b7} code 130")
        );
        assert_eq!(
            history_lane_prefix(Some(0), &CmdState::Running).as_deref(),
            Some("voie 0")
        );
        assert_eq!(history_lane_prefix(None, &CmdState::Success), None);
    }

    #[test]
    fn meta_latence_profondeur_bornees() {
        let meta = meta_info(
            r#"{"lane":2,"enqueue_ts":"2026-12-22T02:00:00.000Z","start_ts":"2026-12-22T02:00:02.500Z","queue_depth":3,"repo":"Eve"}"#,
        )
        .expect("meta sain");
        assert_eq!(meta.lane, Some(2));
        assert_eq!(meta.latency_ms, Some(2500));
        assert_eq!(meta.queue_depth, Some(3));
        assert_eq!(
            meta_latency_label(meta.latency_ms, meta.queue_depth).as_deref(),
            Some("latence 2,5 s \u{00b7} file 3")
        );
        assert_eq!(
            meta_latency_label(Some(250), Some(0)).as_deref(),
            Some("latence 250 ms \u{00b7} file 0")
        );
        assert_eq!(meta_latency_label(None, None), None);
        // Ancienne entrée / illisible : inchangée (None).
        assert_eq!(meta_info(r#"{"enqueue_ts":"x"}"#), None);
        assert_eq!(meta_info("pas du json"), None);
        // Bornes : voie >= 8, profondeur absurde, latence négative
        // ou énorme, fichier > 64 Kio : champs refusés, pas de panic.
        let borne = meta_info(
            r#"{"lane":8,"enqueue_ts":"2026-12-22T02:00:02Z","start_ts":"2026-12-22T02:00:00Z","queue_depth":999999999}"#,
        );
        assert_eq!(borne, None);
        let gros = format!("{{\"lane\":1,\"pad\":\"{}\"}}", "x".repeat(70_000));
        assert_eq!(meta_info(&gros), None);
        // Latence saine sans voie (ancien .meta) : affichée quand même.
        let ancien = meta_info(
            r#"{"enqueue_ts":"2026-12-22T02:00:00Z","start_ts":"2026-12-22T02:00:01Z","queue_depth":1}"#,
        )
        .expect("ancien meta");
        assert_eq!(ancien.lane, None);
        assert_eq!(ancien.latency_ms, Some(1000));
    }

    #[test]
    fn arret_voie_cible() {
        assert_eq!(lane_stop_target(&lane15(1, true)), Some(1));
        assert_eq!(lane_stop_target(&lane15(2, false)), None);
        // Historique : mapping running_id -> voie du snapshot.
        let snap = snapshot15(false, Some(40));
        let run = CommandRun {
            id: "cmd-1".to_string(),
            ts: None,
            cmd: "cargo test".to_string(),
            state: CmdState::Running,
            excerpt: String::new(),
            meta: None,
        };
        assert_eq!(history_stop_lane(&run, Some(&snap)), Some(1));
        let inconnu = CommandRun {
            id: "cmd-absent".to_string(),
            ..run.clone()
        };
        assert_eq!(history_stop_lane(&inconnu, Some(&snap)), None);
        assert_eq!(history_stop_lane(&inconnu, None), None);
        // Id absent du snapshot mais voie presente dans le .meta :
        // aucun repli (la voie a pu changer d'occupant), arret
        // global explicite seulement.
        let mut absent_meta = inconnu.clone();
        absent_meta.meta = Some(RunMeta {
            lane: Some(1),
            latency_ms: None,
            queue_depth: None,
        });
        assert_eq!(history_stop_lane(&absent_meta, Some(&snap)), None);
        assert_eq!(history_stop_lane(&absent_meta, None), None);
    }

    #[test]
    fn badge_voies_absent_si_statut_non_actif() {
        // Sequence Status(HeldByOther) -> Lanes(snapshot) : le
        // badge ne doit pas annoncer de voies actives.
        let snap = snapshot15(false, Some(40));
        let (_, label) =
            executor_badge_parts(&crate::executor::ExecStatus::HeldByOther, Some(&snap));
        assert!(!label.contains("voie"), "{label}");
        let (_, label) = executor_badge_parts(&crate::executor::ExecStatus::Ready, Some(&snap));
        assert!(label.contains("2 voies actives"), "{label}");
    }

    #[test]
    fn differe_cpu_et_inconnu() {
        let d = crate::executor::DeferredInfo {
            id: "cmd-heavy".to_string(),
            reason: "cpu >= 85% (heavy diff\u{00e9}r\u{00e9}e)".to_string(),
            cmd: "cargo test --release".to_string(),
            worker: Some("T15 - worker".to_string()),
        };
        let label = deferred_label(&d, Some(90));
        assert!(
            label.contains("diff\u{00e9}r\u{00e9} (CPU ~90 %)"),
            "{label}"
        );
        assert!(label.contains("T15 - worker"), "{label}");
        assert!(label.contains("cargo test --release"), "{label}");
        assert!(label.contains("cmd-heav"), "{label}");
        let inconnu = deferred_label(&d, None);
        assert!(inconnu.contains("CPU inconnu"), "{inconnu}");
        assert!(!inconnu.contains("0 %"), "{inconnu}");
        let resume = lanes_summary_label(&snapshot15(false, None));
        assert!(resume.contains("CPU inconnu"), "{resume}");
        assert!(!resume.contains("CPU 0"), "{resume}");
        assert!(resume.contains("2 en attente"), "{resume}");
        let mesure = lanes_summary_label(&snapshot15(false, Some(90)));
        assert!(mesure.contains("CPU ~90 %"), "{mesure}");
    }

    #[test]
    fn single_queue_visible() {
        let resume = lanes_summary_label(&snapshot15(true, Some(30)));
        assert!(resume.contains("file unique"), "{resume}");
        let normal = lanes_summary_label(&snapshot15(false, Some(30)));
        assert!(!normal.contains("file unique"), "{normal}");
        // Rollback lanes=1 sans single_queue : visible aussi.
        let mut une_voie = snapshot15(false, Some(30));
        une_voie.effective_lanes = 1;
        let resume = lanes_summary_label(&une_voie);
        assert!(resume.contains("file unique (lanes=1)"), "{resume}");
    }
}
