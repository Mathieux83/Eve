//! Eve Console — application bureau native pour suivre Eve et ses sous-agents.
//! Tout-en-un v4 : suivi, chat intégré (WebSocket rôle client) et exécuteur Eve Run intégré. Rend l'état produit par le module `data` depuis les
//! fichiers locaux d'Eve Chat v2. Temps réel via watcher `notify` sur les
//! fichiers (repli polling), repli API locale si le snapshot manque.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod chat_ws;
mod data;
mod executor;
mod theme;
mod ui_agents;
mod ui_chat;
mod ui_commands;
mod ui_eve;
mod ui_logic;
mod ui_system;
mod user_env;
mod widgets;

use chat_ws::{spawn_chat, ChatCmd, ChatEvent};
use chrono::{Local, Utc};
use data::{
    build_command_runs, classify_path, excerpt_of, merge_messages, parse_chat, parse_commands,
    parse_eve_commands, parse_eve_info, parse_eve_system, parse_status, relative_time, AgentStatus,
    ChatMsg, CmdState, CommandRun, EveCommandHistoryEntry, EveInfo, EveSystem, Snapshot,
    SourceKind, WsEvent,
};
use eframe::egui;
use executor::{spawn_executor, ExecControl, ExecEvent, ExecStatus, LanesSnapshot};
use notify::{RecursiveMode, Watcher};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant, SystemTime};

const EVE_DIR: &str = r"C:\Users\Public\eve-chat";

/// Résolution pure du dossier du canal exécuteur (commands.jsonl,
/// results/, executor.lock) : en dev, `EVE_CONSOLE_EVE_DIR`
/// (instance isolée, preuves T10) garde la priorité ; sinon
/// `EVE_CHAT_DIR`, lu aussi en release (configuration
/// d'installation, même variable que les services et le client) ;
/// sinon le dossier historique partagé. Contrairement au token
/// côté common, `EVE_CHAT_DIR` seul n'isole pas l'app des données
/// migrantes ProgramData : c'est le canal exécuteur, pas un hook
/// d'isolation (voir `data_path`).
fn resolve_eve_dir(console_env: Option<&str>, chat_env: Option<&str>, debug: bool) -> PathBuf {
    if debug {
        if let Some(dir) = console_env.map(str::trim).filter(|d| !d.is_empty()) {
            return PathBuf::from(dir);
        }
    }
    chat_env
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(EVE_DIR))
}

/// Dossier du canal exécuteur Eve Run (voir `resolve_eve_dir`).
fn eve_dir() -> PathBuf {
    resolve_eve_dir(
        std::env::var("EVE_CONSOLE_EVE_DIR").ok().as_deref(),
        crate::user_env::user_env_var("EVE_CHAT_DIR").as_deref(),
        cfg!(debug_assertions),
    )
}

/// Dossier de données après migration T16 (services Windows §2.1).
const PROGRAM_DATA_DIR: &str = r"C:\ProgramData\Eve\data";

/// Fichiers migrants T16 §2.1 (+ eve-commands.jsonl, historique
/// serveur) : produits par eve-chat-server, ils suivent EVE_DATA_DIR /
/// ProgramData. Tout le reste (commands.jsonl, results/,
/// executor.lock, eve-run.alive) est le canal exécuteur non migrant
/// et reste dans le dossier historique.
const MIGRANT_FILES: [&str; 6] = [
    "status.json",
    "chat.jsonl",
    "eve-system.json",
    "eve-info.json",
    "eve-commands.jsonl",
    "token.txt",
];

fn is_migrant_file(name: &str) -> bool {
    MIGRANT_FILES.contains(&name)
}

/// Résolution pure d'un fichier migrant, par fichier : EVE_DATA_DIR
/// s'il est défini, sinon ProgramData si le fichier y existe déjà
/// (migration faite), sinon le dossier historique. Évite le
/// split-brain après migration sans casser l'avant-migration.
fn resolve_data_path(
    name: &str,
    env_data_dir: Option<&str>,
    program_data: &Path,
    eve: &Path,
    allow_program_data: bool,
    exists: &dyn Fn(&Path) -> bool,
) -> PathBuf {
    if let Some(dir) = env_data_dir.map(str::trim).filter(|d| !d.is_empty()) {
        return PathBuf::from(dir).join(name);
    }
    let migrated = program_data.join(name);
    if allow_program_data && exists(&migrated) {
        return migrated;
    }
    eve.join(name)
}

/// Chemin courant d'un fichier migrant. EVE_DATA_DIR est lu aussi en
/// release : c'est la configuration service T16, pas un hook de test.
/// En dev, une instance isolée (EVE_CONSOLE_EVE_DIR) ne lit jamais
/// ProgramData (aucune fuite de production dans les preuves).
/// Instance dev isolée (preuves) : EVE_CONSOLE_EVE_DIR défini en
/// build debug. Jamais en release.
fn isolated_dev() -> bool {
    cfg!(debug_assertions)
        && std::env::var("EVE_CONSOLE_EVE_DIR")
            .map(|d| !d.trim().is_empty())
            .unwrap_or(false)
}

pub(crate) fn data_path(name: &str) -> PathBuf {
    resolve_data_path(
        name,
        crate::user_env::user_env_var("EVE_DATA_DIR").as_deref(),
        Path::new(PROGRAM_DATA_DIR),
        &eve_dir(),
        !isolated_dev(),
        &|p| p.exists(),
    )
}

/// Dossiers de données à surveiller en plus du dossier historique
/// (watcher) : EVE_DATA_DIR s'il est défini, sinon ProgramData.
/// L'appelant ne surveille que ceux qui existent au démarrage ;
/// la migration T16 relance l'app, le dossier existera alors.
fn data_dirs_to_watch() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(d) = crate::user_env::user_env_var("EVE_DATA_DIR") {
        if !d.trim().is_empty() {
            dirs.push(PathBuf::from(d.trim()));
        }
    }
    if dirs.is_empty() && !isolated_dev() {
        dirs.push(PathBuf::from(PROGRAM_DATA_DIR));
    }
    dirs.retain(|d| *d != eve_dir());
    dirs
}

/// Vue centrale initiale. En build dev uniquement,
/// `EVE_CONSOLE_VIEW=eve` ouvre directement la vue Eve (preuves
/// par captures) ; en release, défaut Activité (comportement v4).
fn initial_view() -> CentralView {
    #[cfg(debug_assertions)]
    {
        parse_initial_view(std::env::var("EVE_CONSOLE_VIEW").ok().as_deref())
    }
    #[cfg(not(debug_assertions))]
    {
        CentralView::Activity
    }
}

#[cfg(debug_assertions)]
fn parse_initial_view(raw: Option<&str>) -> CentralView {
    match raw {
        Some("eve") => CentralView::Eve,
        _ => CentralView::Activity,
    }
}

/// Envoi automatique de preuve bout-en-bout : build dev
/// uniquement, jamais en release.
fn dev_autosend() -> Option<String> {
    #[cfg(debug_assertions)]
    {
        std::env::var("EVE_CONSOLE_AUTOSEND")
            .ok()
            .filter(|t| !t.trim().is_empty())
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}
/// Hôte de l'API console web : `EVE_CONSOLE_WEB_HOST` (lu aussi
/// en release, configuration d'installation), défaut local
/// 127.0.0.1:8766.
fn api_host_from(raw: Option<&str>) -> String {
    data::resolve_host(raw, 8766)
}

fn api_host() -> String {
    // Processus, sinon HKCU\Environment (voir user_env).
    api_host_from(crate::user_env::user_env_var("EVE_CONSOLE_WEB_HOST").as_deref())
}

use theme::{
    chat_badge, cmd_badge, executor_badge, presence_badge, AMBER_TEXT, BG, CARD_PADDING, GREEN,
    GREEN_TEXT, PANEL, RED_TEXT, SECONDARY, SIZE_BODY, SIZE_CARD_TITLE, SIZE_SECONDARY, SIZE_TITLE,
    SP_16, SP_4, SP_8, TEXT, VIOLET_TEXT,
};
use ui_logic::{AgentKey, AgentsViewState, CentralView, FrameInfo, SparkHistory};
use widgets::{
    badge_size, draw_badge, filter_toggle_button, focus_ring_for, section_header,
    FILTER_BUTTON_MIN_H,
};

#[derive(Default)]
struct SourceState {
    snapshot: Option<Snapshot>,
    snapshot_error: Option<String>,
    snapshot_from_api: bool,
    commands: Vec<CommandRun>,
    commands_error: Option<String>,
    chat: Vec<ChatMsg>,
    chat_error: Option<String>,
}

/// Envoi `eve_file_write` en vol : fichier émetteur, début de
/// la phase courante et phase d'attente d'application (après
/// `pending`, timeout 10 min au lieu de 15 s).
struct SavePending {
    key: String,
    since: Instant,
    waiting: bool,
}

struct ConsoleApp {
    state: SourceState,
    mtimes: HashMap<PathBuf, Option<SystemTime>>,
    results_stamp: Option<SystemTime>,
    last_poll: Instant,
    last_api_try: Instant,
    watcher_rx: Option<Receiver<notify::Result<notify::Event>>>,
    _watcher: Option<notify::RecommendedWatcher>,
    watcher_active: bool,
    // v3 : chat intégré
    chat_rx: Receiver<ChatEvent>,
    chat_tx: std::sync::mpsc::Sender<ChatCmd>,
    chat_connected: bool,
    connected_since: Option<Instant>,
    eve_online_ws: Option<bool>,
    eve_typing_until: Option<Instant>,
    input: String,
    input_focused: bool,
    input_id: egui::Id,
    last_typing_sent: Option<Instant>,
    autosend: Option<String>,
    autosend_done: bool,
    // v3 : exécuteur intégré
    exec_rx: Receiver<ExecEvent>,
    exec_tx: std::sync::mpsc::Sender<ExecControl>,
    /// Poignée du thread exécuteur : join borné à la fermeture après
    /// Shutdown (.exit 130 écrits avant la sortie, spec Q7).
    exec_handle: Option<std::thread::JoinHandle<()>>,
    exec_status: ExecStatus,
    /// Instantané des voies Eve Run (15a ; cartes UI en 15c).
    exec_lanes: Option<LanesSnapshot>,
    exec_enabled: bool,
    exec_notes: Vec<(String, chrono::DateTime<chrono::FixedOffset>)>,
    invalid_notes: Vec<String>,
    invalid_count: usize,
    last_output_reload: Instant,
    expanded_agents: HashSet<AgentKey>,
    // T11 F2 : filtre/recherche/bascule SSH/historique, conservés en session.
    agents_view: AgentsViewState,
    cmd_ui: ui_commands::CmdUiState,
    cmd_mtimes: HashMap<String, chrono::DateTime<Utc>>,
    // T05 M5 : réglage reduced-motion Windows, relu toutes les 10 s.
    reduced_motion: bool,
    last_reduced_check: Instant,
    // T08 S13 : groupe « Terminées » des tâches, replié par défaut.
    tasks_done_open: bool,
    // Fix diag vague : ordre de tabulation agents de la frame
    // précédente (transfert de focus au churn) et dernier élément
    // focalisé (secours générique quand un élément disparaît).
    agents_focus_prev: Vec<(ui_agents::AgentFocusKey, egui::Id)>,
    prev_focused: Option<egui::Id>,
    toggle_id: egui::Id,
    // T10 F1 : vue centrale, dernier snapshot système et historiques
    // sparkline (anneaux bornés, dédupliqués par generated_at).
    view: CentralView,
    system: Option<EveSystem>,
    system_error: Option<String>,
    cpu_history: SparkHistory,
    ram_history: SparkHistory,
    // T12 F3a : panneau Eve (infos, éditeurs par fichier,
    // envois en attente id -> (fichier, début)).
    eve_info: Option<EveInfo>,
    eve_info_error: Option<String>,
    eve_panel: ui_eve::EvePanelState,
    editors: HashMap<String, ui_logic::EditorState>,
    /// Envois en vol : id -> suivi de phase (voir `SavePending`).
    save_pending: HashMap<String, SavePending>,
    t12_state_applied: bool,
    t12_autosave_done: bool,
    t12_conflict_since: Option<Instant>,
    // T13 F3b : historique des commandes VM (eve-commands.jsonl).
    eve_commands: Vec<EveCommandHistoryEntry>,
    t13_state_applied: bool,
    t13_autorun_done: bool,
}

const CHAT_LIMIT: usize = 100;

impl ConsoleApp {
    fn new(ctx: &egui::Context) -> Self {
        let (chat_rx, chat_tx) = spawn_chat(ctx.clone());
        let (exec_rx, exec_tx, exec_handle) = spawn_executor(eve_dir(), ctx.clone());
        let mut app = ConsoleApp {
            state: SourceState::default(),
            mtimes: HashMap::new(),
            results_stamp: None,
            last_poll: Instant::now() - Duration::from_secs(10),
            last_api_try: Instant::now() - Duration::from_secs(60),
            watcher_rx: None,
            _watcher: None,
            watcher_active: false,
            chat_rx,
            chat_tx,
            chat_connected: false,
            connected_since: None,
            eve_online_ws: None,
            eve_typing_until: None,
            input: String::new(),
            input_focused: false,
            input_id: egui::Id::new("chat-input"),
            last_typing_sent: None,
            autosend: dev_autosend(),
            autosend_done: false,
            exec_rx,
            exec_tx,
            exec_handle: Some(exec_handle),
            exec_status: ExecStatus::HeldByOther,
            exec_lanes: None,
            exec_enabled: true,
            exec_notes: Vec::new(),
            invalid_notes: Vec::new(),
            invalid_count: 0,
            last_output_reload: Instant::now() - Duration::from_secs(10),
            expanded_agents: HashSet::new(),
            // T11 captures sans souris (dev uniquement) : état initial
            // injecté par EVE_T11_CAPTURE_STATE, absent en release.
            agents_view: capture_agents_view(),
            cmd_ui: ui_commands::CmdUiState::default(),
            cmd_mtimes: HashMap::new(),
            reduced_motion: windows_reduced_motion(),
            last_reduced_check: Instant::now(),
            tasks_done_open: false,
            agents_focus_prev: Vec::new(),
            prev_focused: None,
            toggle_id: egui::Id::NULL,
            view: initial_view(),
            system: None,
            system_error: None,
            cpu_history: SparkHistory::default(),
            ram_history: SparkHistory::default(),
            eve_info: None,
            eve_info_error: None,
            eve_panel: capture_eve_panel(),
            editors: HashMap::new(),
            save_pending: HashMap::new(),
            t12_state_applied: false,
            t12_autosave_done: false,
            t12_conflict_since: None,
            eve_commands: Vec::new(),
            t13_state_applied: false,
            t13_autorun_done: false,
        };
        apply_animation_time(ctx, app.reduced_motion);
        app.reload_all();
        app.apply_dev_t13_state();
        app.start_watcher();
        app
    }

    fn merge_chat(&mut self, msgs: Vec<ChatMsg>) {
        self.state.chat = merge_messages(std::mem::take(&mut self.state.chat), msgs, CHAT_LIMIT);
    }

    /// Envoie un message de chat : écho local immédiat (en attente de
    /// confirmation) + enveloppe WS.
    fn send_chat_message(&mut self, text: String) {
        let text = text.trim_end().to_string();
        if text.trim().is_empty() {
            return;
        }
        let id = uuid::Uuid::new_v4().to_string();
        let ts = Local::now().to_rfc3339();
        let echo = ChatMsg {
            id: id.clone(),
            from_eve: false,
            ts: chrono::DateTime::parse_from_rfc3339(&ts).ok(),
            text: text.clone(),
            pending: true,
            failed: false,
        };
        self.merge_chat(vec![echo]);
        let _ = self.chat_tx.send(ChatCmd::Send { id, ts, text });
    }

    /// Draine les événements chat + exécuteur (v3).
    fn drain_channels(&mut self, ctx: &egui::Context) {
        let mut dirty = false;
        while let Ok(ev) = self.chat_rx.try_recv() {
            dirty = true;
            match ev {
                ChatEvent::Connected => {
                    self.chat_connected = true;
                    self.connected_since = Some(Instant::now());
                }
                ChatEvent::Disconnected => {
                    self.chat_connected = false;
                    self.connected_since = None;
                    self.eve_online_ws = None;
                    self.fail_pending_saves_on_disconnect();
                    self.eve_panel.console.apply_disconnected();
                }
                ChatEvent::Ws(WsEvent::History(msgs)) => {
                    self.merge_chat(msgs);
                    self.state.chat_error = None;
                }
                ChatEvent::Ws(WsEvent::Msg(m)) => {
                    self.merge_chat(vec![m]);
                }
                ChatEvent::Ws(WsEvent::TypingEve) => {
                    self.eve_typing_until = Some(Instant::now() + Duration::from_secs(4));
                }
                ChatEvent::Ws(WsEvent::Presence { eve, .. }) => {
                    self.eve_online_ws = Some(eve);
                }
                ChatEvent::Ws(WsEvent::EveFileWriteResult(result)) => {
                    self.apply_eve_result(result);
                }
                ChatEvent::Ws(WsEvent::EveCommandResult(result)) => {
                    self.eve_panel.console.apply_result(&result);
                }
                ChatEvent::Ws(WsEvent::Ignored) => {}
                ChatEvent::SendFailed { id } => {
                    for m in &mut self.state.chat {
                        if m.id == id {
                            m.pending = false;
                            m.failed = true;
                        }
                    }
                    if let Some(entry) = self.save_pending.remove(&id) {
                        if let Some(editor) = self.editors.get_mut(&entry.key) {
                            editor.apply_send_failed();
                        }
                    }
                    self.eve_panel.console.apply_send_failed(&id);
                }
            }
        }
        // Hook de preuve bout-en-bout (EVE_CONSOLE_AUTOSEND)
        if self.chat_connected && !self.autosend_done {
            if let (Some(text), Some(since)) = (&self.autosend, self.connected_since) {
                if since.elapsed() >= Duration::from_secs(1) {
                    let text = text.clone();
                    self.send_chat_message(text);
                    self.autosend_done = true;
                    dirty = true;
                }
            }
        }
        self.dev_t12_autosave_tick();
        self.dev_t13_autorun_tick();
        loop {
            let ev = match self.exec_rx.try_recv() {
                Ok(ev) => ev,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    // Exécuteur mort : snapshot périmé effacé,
                    // état global non actif.
                    self.exec_lanes = None;
                    self.exec_status = ExecStatus::Disabled;
                    dirty = true;
                    break;
                }
            };
            dirty = true;
            match ev {
                ExecEvent::Status(status) => {
                    // Détenu/désactivé/pause : le snapshot des
                    // voies est périmé, on l'efface (cartes et
                    // badge « N voies actives » masqués).
                    if !status.is_active() {
                        self.exec_lanes = None;
                    }
                    self.exec_status = status;
                }
                ExecEvent::Lanes(snapshot) => {
                    // Snapshot périmé si le statut n'est pas actif
                    // (envoyé dans le même tour que Status(Held)) :
                    // ignoré. Le retour actif est un changement de
                    // statut, l'exécuteur force alors un renvoi
                    // (last_snapshot_sent remis à None).
                    if self.exec_status.is_active() {
                        self.exec_lanes = Some(snapshot);
                    }
                }
                ExecEvent::Note(note) => {
                    self.exec_notes
                        .insert(0, (note, Local::now().fixed_offset()));
                    self.exec_notes.truncate(4);
                    self.load_commands();
                }
                ExecEvent::InvalidLine(err) => {
                    self.invalid_count += 1;
                    self.invalid_notes
                        .insert(0, format!("Ligne de commande ignorée : {err}"));
                    self.invalid_notes.truncate(4);
                }
                ExecEvent::Output { .. } => {
                    if self.last_output_reload.elapsed() >= Duration::from_millis(200) {
                        self.last_output_reload = Instant::now();
                        self.load_commands();
                    }
                }
            }
        }
        if dirty {
            ctx.request_repaint();
        }
    }

    /// Migrants T16 : résolution EVE_DATA_DIR / ProgramData /
    /// historique par fichier. Non migrants (canal exécuteur) :
    /// dossier historique, inchangé.
    fn path(name: &str) -> PathBuf {
        if is_migrant_file(name) {
            data_path(name)
        } else {
            eve_dir().join(name)
        }
    }

    fn start_watcher(&mut self) {
        let (tx, rx) = channel();
        let watcher = notify::recommended_watcher(move |res| {
            let _ = tx.send(res);
        });
        match watcher {
            Ok(mut w) => {
                let mut ok = true;
                // T10 : watcher sur le DOSSIER (pas seulement les
                // fichiers connus) — l'apparition d'eve-system.json
                // après un démarrage sans le fichier est détectée
                // sans redémarrage.
                ok &= w.watch(&eve_dir(), RecursiveMode::NonRecursive).is_ok();
                // T16 : surveiller aussi le dossier de données migrant
                // (EVE_DATA_DIR / ProgramData) s'il existe déjà, pour
                // que status/chat/système/panneau restent temps réel
                // après migration. Absent = pas encore migré, le
                // dossier historique suffit.
                for dir in data_dirs_to_watch() {
                    if dir.exists() {
                        ok &= w.watch(&dir, RecursiveMode::NonRecursive).is_ok();
                    }
                }
                for name in ["status.json", "commands.jsonl", "chat.jsonl"] {
                    ok &= w
                        .watch(&Self::path(name), RecursiveMode::NonRecursive)
                        .is_ok();
                }
                ok &= w
                    .watch(&Self::path("results"), RecursiveMode::NonRecursive)
                    .is_ok();
                self.watcher_active = ok;
                self._watcher = Some(w);
                self.watcher_rx = Some(rx);
            }
            Err(_) => {
                self.watcher_active = false;
            }
        }
    }

    fn mtime(p: &Path) -> Option<SystemTime> {
        std::fs::metadata(p).ok().and_then(|m| m.modified().ok())
    }

    fn changed(&mut self, p: &Path) -> bool {
        let now = Self::mtime(p);
        let prev = self.mtimes.insert(p.to_path_buf(), now);
        prev != Some(now)
    }

    fn results_stamp() -> Option<SystemTime> {
        let dir = Self::path("results");
        let mut latest: Option<SystemTime> = None;
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                if let Ok(meta) = entry.metadata() {
                    if let Ok(modified) = meta.modified() {
                        latest = Some(match latest {
                            None => modified,
                            Some(cur) => cur.max(modified),
                        });
                    }
                }
            }
        }
        latest
    }

    fn reload_all(&mut self) {
        self.load_snapshot();
        self.load_commands();
        self.load_chat();
        self.load_system();
        self.load_eve_info();
        self.load_eve_commands();
        for name in [
            "status.json",
            "commands.jsonl",
            "chat.jsonl",
            "eve-system.json",
            "eve-info.json",
            "eve-commands.jsonl",
        ] {
            let p = Self::path(name);
            self.mtimes.insert(p.clone(), Self::mtime(&p));
        }
        self.results_stamp = Self::results_stamp();
    }

    fn load_snapshot(&mut self) {
        let p = Self::path("status.json");
        match std::fs::read_to_string(&p) {
            Ok(text) => match parse_status(&text) {
                Ok(snap) => {
                    self.state.snapshot = Some(snap);
                    self.state.snapshot_error = None;
                    self.state.snapshot_from_api = false;
                }
                Err(e) => {
                    self.state.snapshot = None;
                    self.state.snapshot_error = Some(e);
                }
            },
            Err(_) => {
                self.last_api_try = Instant::now();
                match fetch_api_snapshot() {
                    Ok(snap) => {
                        self.state.snapshot = Some(snap);
                        self.state.snapshot_error = None;
                        self.state.snapshot_from_api = true;
                    }
                    Err(e) => {
                        self.state.snapshot = None;
                        self.state.snapshot_error =
                            Some(format!("status.json absent et API injoignable ({e})"));
                    }
                }
            }
        }
    }

    fn load_commands(&mut self) {
        let p = Self::path("commands.jsonl");
        match std::fs::read_to_string(&p) {
            Ok(text) => {
                let raw = parse_commands(&text);
                let mut results: HashMap<String, (Option<i32>, String)> = HashMap::new();
                // T15 15c : `.meta` par commande (voie, latence,
                // profondeur ; absent des anciennes entrées =
                // historique inchangé), lecture bornée 64 Kio.
                let mut metas: HashMap<String, crate::data::RunMeta> = HashMap::new();
                let mut mtimes: HashMap<String, chrono::DateTime<Utc>> = HashMap::new();
                for (id, _, _) in raw.iter().rev().take(10) {
                    let meta_path = Self::path(&format!(r"results\{id}.meta"));
                    // Lecture bornée à la source : take(MAX + 1),
                    // le +1 laisse meta_info refuser un fichier trop
                    // gros même s'il grandit après l'ouverture.
                    let meta_json = std::fs::File::open(&meta_path).ok().and_then(|file| {
                        let mut json = String::new();
                        file.take(ui_logic::META_MAX_BYTES as u64 + 1)
                            .read_to_string(&mut json)
                            .ok()
                            .map(|_| json)
                    });
                    if let Some(meta) = meta_json.and_then(|json| ui_logic::meta_info(&json)) {
                        metas.insert(id.clone(), meta);
                    }
                    let exit_path = Self::path(&format!(r"results\{id}.exit"));
                    let txt_path = Self::path(&format!(r"results\{id}.txt"));
                    if !exit_path.exists() && !txt_path.exists() {
                        continue; // en attente : aucun résultat pour l'instant
                    }
                    let code = std::fs::read_to_string(&exit_path)
                        .ok()
                        .and_then(|s| s.trim().parse::<i32>().ok());
                    let excerpt = std::fs::read_to_string(&txt_path)
                        .map(|out| excerpt_of(&out, 8, 1200))
                        .unwrap_or_default();
                    if let Some(m) = Self::mtime(&exit_path).or_else(|| Self::mtime(&txt_path)) {
                        mtimes.insert(id.clone(), chrono::DateTime::<Utc>::from(m));
                    }
                    results.insert(id.clone(), (code, excerpt));
                }
                self.state.commands = build_command_runs(raw, &results, 10);
                for run in &mut self.state.commands {
                    run.meta = metas.get(&run.id).copied();
                }
                self.cmd_mtimes = mtimes;
                self.state.commands_error = None;
            }
            Err(e) => {
                self.state.commands.clear();
                self.state.commands_error = Some(format!("commands.jsonl illisible : {e}"));
            }
        }
    }

    fn load_chat(&mut self) {
        let p = Self::path("chat.jsonl");
        match std::fs::read_to_string(&p) {
            Ok(text) => {
                // Fusion (pas remplacement) : l'écho local survit jusqu'à
                // confirmation par le fichier, déduplication par id.
                self.merge_chat(parse_chat(&text, CHAT_LIMIT));
                self.state.chat_error = None;
            }
            Err(e) => {
                self.state.chat_error = Some(format!("chat.jsonl illisible : {e}"));
            }
        }
    }

    /// Charge `eve-system.json` (T10 F1). Absent au démarrage : état
    /// d'attente propre ; disparu ensuite : dernières valeurs
    /// conservées (la fraîcheur basculera en « silencieux »). Chaque
    /// nouvel échantillon (generated_at différent) alimente les
    /// historiques sparkline CPU et RAM effective.
    fn load_system(&mut self) {
        let p = Self::path("eve-system.json");
        match std::fs::read_to_string(&p) {
            Ok(text) => match parse_eve_system(&text) {
                Ok(sys) => {
                    let key = sys.generated_at.map(|g| g.timestamp_millis());
                    self.cpu_history.push(key, sys.cpu.global_pct);
                    self.ram_history.push(key, sys.memory.ram_pct_effective());
                    self.system = Some(sys);
                    self.system_error = None;
                }
                Err(e) => {
                    self.system_error = Some(e);
                }
            },
            Err(_) => {
                if self.system.is_none() {
                    self.system_error = None;
                }
            }
        }
    }

    /// Charge `eve-info.json` (T12 F3a). Absent au démarrage :
    /// état d'attente propre ; disparu ensuite : dernières
    /// valeurs conservées. Les éditeurs sont synchronisés sans
    /// jamais écraser des modifications locales.
    fn load_eve_info(&mut self) {
        let p = Self::path("eve-info.json");
        match std::fs::read_to_string(&p) {
            Ok(text) => match parse_eve_info(&text) {
                Ok(info) => {
                    for file in &info.config_files {
                        match self.editors.get_mut(&file.key) {
                            Some(editor) => editor.sync_from_info(
                                file.content.clone(),
                                file.sha256.clone(),
                                file.truncated,
                            ),
                            None => {
                                self.editors.insert(
                                    file.key.clone(),
                                    ui_logic::EditorState::new(
                                        file.content.clone(),
                                        file.sha256.clone(),
                                        file.truncated,
                                    ),
                                );
                            }
                        }
                    }
                    self.eve_info = Some(info);
                    self.eve_info_error = None;
                    self.apply_dev_t12_state();
                }
                Err(e) => {
                    self.eve_info_error = Some(e);
                }
            },
            Err(_) => {
                if self.eve_info.is_none() {
                    self.eve_info_error = None;
                }
            }
        }
    }

    /// Démarre l'envoi `eve_file_write` de l'éditeur `key`
    /// (id UUID, même patron que les messages de chat).
    /// Charge l'historique des commandes VM
    /// (`eve-commands.jsonl`, T13 F3b). Absent au demarrage :
    /// historique vide ; lecture impossible ensuite : dernier
    /// historique conserve (le serveur reecrit atomiquement).
    fn load_eve_commands(&mut self) {
        let p = Self::path("eve-commands.jsonl");
        if let Ok(text) = std::fs::read_to_string(&p) {
            self.eve_commands = parse_eve_commands(&text);
            // Resultat arrive pendant une deconnexion : la
            // console Running se reconcilie sur l'historique.
            self.eve_panel.console.apply_history(&self.eve_commands);
        }
    }

    /// Demarre l'execution d'une commande VM : id UUID, machine
    /// a etats console, envoi WS `eve_command`. Un envoi refuse
    /// par la machine (vide/en cours) ne part pas.
    fn start_eve_command(&mut self) {
        let id = uuid::Uuid::new_v4().to_string();
        if let Some(cmd) = self.eve_panel.console.begin(id.clone(), Utc::now()) {
            let _ = self.chat_tx.send(ChatCmd::EveCommand { id, cmd });
        }
    }

    /// Arrete la commande VM en cours (bouton Arrêter) : la
    /// machine passe en « Arrêt en cours… », envoi WS
    /// `eve_command_cancel` du meme id. Canal mort : meme
    /// traitement qu'un SendFailed (retour Running + message).
    fn stop_eve_command(&mut self) {
        if let Some(id) = self.eve_panel.console.request_stop() {
            if self
                .chat_tx
                .send(ChatCmd::EveCommandCancel { id: id.clone() })
                .is_err()
            {
                self.eve_panel.console.apply_send_failed(&id);
            }
        }
    }

    /// Etat console injecte pour les captures de preuve (dev
    /// uniquement,
    /// `EVE_T13_STATE=done|error|running|stopping|stopped`) :
    /// applique une fois au demarrage, aucun envoi reel.
    /// `EVE_T13_EXPAND=1` deplie la derniere ligne d'historique.
    fn apply_dev_t13_state(&mut self) {
        if self.t13_state_applied {
            return;
        }
        self.t13_state_applied = true;
        if dev_t13_expand() {
            self.eve_panel.history_open = true;
            if let Some(last) = self.eve_commands.last() {
                self.eve_panel.history_expanded.insert(last.id.clone());
            }
        }
        let Some(state) = dev_t13_state() else {
            return;
        };
        self.eve_panel.tab = ui_logic::EveTab::Console;
        let console = &mut self.eve_panel.console;
        console.input = "echo preuve-t13".to_string();
        let now = Utc::now();
        match state.as_str() {
            "done" => {
                if console.begin("capture-t13".to_string(), now).is_some() {
                    let result = crate::data::EveCommandResult {
                        id: "capture-t13".to_string(),
                        exit: Some(0),
                        stdout: "preuve-t13\n".to_string(),
                        stderr: String::new(),
                        duration_ms: 12,
                        truncated: false,
                        error: None,
                    };
                    console.apply_result(&result);
                }
            }
            "error" => {
                if console.begin("capture-t13".to_string(), now).is_some() {
                    console.apply_send_failed("capture-t13");
                }
            }
            "stopping" => {
                if console.begin("capture-t13".to_string(), now).is_some() {
                    console.request_stop();
                }
            }
            "stopped" => {
                if console.begin("capture-t13".to_string(), now).is_some() {
                    console.request_stop();
                    let result = crate::data::EveCommandResult {
                        id: "capture-t13".to_string(),
                        exit: None,
                        stdout: "partiel\n".to_string(),
                        stderr: String::new(),
                        duration_ms: 42000,
                        truncated: false,
                        error: Some("arrêtée par l'utilisateur".to_string()),
                    };
                    console.apply_result(&result);
                }
            }
            "running" => {
                let _ = console.begin("capture-t13".to_string(), now);
            }
            _ => {}
        }
    }

    /// Preuve aller-retour reelle (dev uniquement,
    /// `EVE_T13_CMD=<commande>`) : execute la commande une fois
    /// le chat connecte, via le vrai chemin console.
    fn dev_t13_autorun_tick(&mut self) {
        if self.t13_autorun_done || !self.chat_connected {
            return;
        }
        let Some(cmd) = dev_t13_cmd() else {
            return;
        };
        let ready = self
            .connected_since
            .map(|since| since.elapsed() >= Duration::from_secs(1))
            .unwrap_or(false);
        if !ready {
            return;
        }
        self.eve_panel.tab = ui_logic::EveTab::Console;
        self.eve_panel.console.input = cmd;
        self.t13_autorun_done = true;
        self.start_eve_command();
    }

    fn start_eve_save(&mut self, key: &str) {
        let Some(editor) = self.editors.get_mut(key) else {
            return;
        };
        let id = uuid::Uuid::new_v4().to_string();
        let content = editor.buffer.clone();
        let base_sha256 = editor.base_sha256.clone();
        // `begin_save` memorise le snapshot de ce meme tampon.
        if editor.begin_save(id.clone()) {
            let _ = self.chat_tx.send(ChatCmd::EveFileWrite {
                id: id.clone(),
                path_key: key.to_string(),
                content,
                base_sha256,
            });
            self.save_pending.insert(
                id,
                SavePending {
                    key: key.to_string(),
                    since: Instant::now(),
                    waiting: false,
                },
            );
        }
    }

    /// Conflit -> Écraser : réémission avec le sha actuel de la
    /// VM comme base (machine à états `ui_logic`).
    fn start_eve_overwrite(&mut self, key: &str) {
        let Some(editor) = self.editors.get_mut(key) else {
            return;
        };
        let id = uuid::Uuid::new_v4().to_string();
        if let Some((content, base_sha256)) = editor.begin_overwrite(id.clone()) {
            let _ = self.chat_tx.send(ChatCmd::EveFileWrite {
                id: id.clone(),
                path_key: key.to_string(),
                content,
                base_sha256,
            });
            self.save_pending.insert(
                id,
                SavePending {
                    key: key.to_string(),
                    since: Instant::now(),
                    waiting: false,
                },
            );
        }
    }

    /// Déconnexion WS : le serveur purge son suivi des
    /// écritures en vol, aucun résultat final ne pourra plus
    /// être relayé. Les éditeurs en envoi ou en attente
    /// passent en erreur immédiate (réessai possible) au lieu
    /// d'attendre leur timeout.
    fn fail_pending_saves_on_disconnect(&mut self) {
        let pending: Vec<SavePending> = self.save_pending.drain().map(|(_, entry)| entry).collect();
        for entry in pending {
            if let Some(editor) = self.editors.get_mut(&entry.key) {
                editor.apply_disconnected();
            }
        }
    }

    /// Applique un résultat `eve_file_write_result` à l'éditeur
    /// émetteur (par id) ; un id inconnu est ignoré.
    fn apply_eve_result(&mut self, result: crate::data::EveFileWriteResult) {
        // `pending` : suivi conservé, horloge réarmée pour la phase
        // d'attente d'application (10 min) ; l'éditeur passe en
        // WaitingApplication. Les statuts finaux consomment le suivi.
        if result.status == crate::data::EveWriteStatus::Pending {
            let Some(key) = self.save_pending.get(&result.id).map(|e| e.key.clone()) else {
                return;
            };
            let applied = self
                .editors
                .get_mut(&key)
                .map(|editor| editor.apply_result(&result))
                .unwrap_or(false);
            if applied {
                if let Some(entry) = self.save_pending.get_mut(&result.id) {
                    // Réarmement uniquement à la transition vers
                    // l'attente : un pending dupliqué ne repousse
                    // pas le délai de 10 min.
                    if !entry.waiting {
                        entry.since = Instant::now();
                        entry.waiting = true;
                    }
                }
            }
            return;
        }
        let Some(entry) = self.save_pending.remove(&result.id) else {
            return;
        };
        if let Some(editor) = self.editors.get_mut(&entry.key) {
            if editor.apply_result(&result)
                && matches!(editor.save, ui_logic::SaveState::Conflict { .. })
            {
                self.t12_conflict_since = Some(Instant::now());
            }
        }
    }

    /// Recharger explicite : l'éditeur reprend le contenu
    /// `eve-info` courant du fichier.
    fn reload_eve_file(&mut self, key: &str) {
        let Some(file) = self
            .eve_info
            .as_ref()
            .and_then(|info| info.config_files.iter().find(|f| f.key == key))
            .cloned()
        else {
            return;
        };
        if let Some(editor) = self.editors.get_mut(key) {
            // Refuse pendant un envoi/conflit : le bouton est
            // deja inactif dans ces etats (ui_eve), ceci est la
            // ceinture de securite de la machine a etats.
            let _ = editor.force_reload(file.content, file.sha256, file.truncated);
        }
    }

    /// Applique l'action du panneau Eve (boutons, dialogue).
    fn handle_eve_action(&mut self, action: ui_eve::EvePanelAction) {
        match action {
            ui_eve::EvePanelAction::None => {}
            ui_eve::EvePanelAction::Save(key) => self.start_eve_save(&key),
            ui_eve::EvePanelAction::Reload(key) => self.reload_eve_file(&key),
            ui_eve::EvePanelAction::ConflictReload(key) => {
                if let Some(editor) = self.editors.get_mut(&key) {
                    editor.resolve_conflict_reload();
                }
                self.t12_conflict_since = None;
            }
            ui_eve::EvePanelAction::ConflictOverwrite(key) => {
                self.start_eve_overwrite(&key);
                self.t12_conflict_since = None;
            }
            ui_eve::EvePanelAction::ConflictCancel(key) => {
                if let Some(editor) = self.editors.get_mut(&key) {
                    editor.cancel_conflict();
                }
                self.t12_conflict_since = None;
            }
            ui_eve::EvePanelAction::RunCommand => self.start_eve_command(),
            ui_eve::EvePanelAction::StopCommand => self.stop_eve_command(),
        }
    }

    /// Timeouts de sauvegarde (15 s sans réponse du bridge, 10 min
    /// sans application par Eve après pending) et
    /// résolution automatique de conflit pour les preuves
    /// (dev uniquement, voir `dev_t12_conflict_action`).
    fn pump_eve_saves(&mut self, ctx: &egui::Context) {
        let timed_out: Vec<String> = self
            .save_pending
            .iter()
            .filter(|(_, entry)| eve_save_timed_out(entry.waiting, entry.since.elapsed()))
            .map(|(id, _)| id.clone())
            .collect();
        for id in timed_out {
            if let Some(entry) = self.save_pending.remove(&id) {
                if let Some(editor) = self.editors.get_mut(&entry.key) {
                    editor.apply_timeout();
                }
            }
            ctx.request_repaint();
        }
        if let (Some(action), Some(since)) = (dev_t12_conflict_action(), self.t12_conflict_since) {
            if since.elapsed() >= Duration::from_secs(3) {
                let key = self
                    .editors
                    .iter()
                    .find(|(_, e)| matches!(e.save, ui_logic::SaveState::Conflict { .. }))
                    .map(|(k, _)| k.clone());
                if let Some(key) = key {
                    match action.as_str() {
                        "overwrite" => {
                            self.handle_eve_action(ui_eve::EvePanelAction::ConflictOverwrite(key))
                        }
                        "reload" => {
                            self.handle_eve_action(ui_eve::EvePanelAction::ConflictReload(key))
                        }
                        _ => {}
                    }
                }
                self.t12_conflict_since = None;
            }
        }
    }

    /// État d'éditeur injecté pour les captures de preuve (dev
    /// uniquement, `EVE_T12_STATE`) : appliqué une fois, après
    /// le premier chargement d'`eve-info`.
    fn apply_dev_t12_state(&mut self) {
        if self.t12_state_applied {
            return;
        }
        let Some(state) = dev_t12_state() else {
            self.t12_state_applied = true;
            return;
        };
        self.t12_state_applied = true;
        let key = self.eve_panel.selected_key.clone();
        let Some(editor) = self.editors.get_mut(&key) else {
            return;
        };
        match state.as_str() {
            "modified" => {
                editor
                    .buffer
                    .push_str("Ligne de démonstration T12 (capture).\n");
            }
            "conflict" => {
                editor.buffer.push_str("Ma version de démonstration T12.\n");
                if editor.begin_save("capture-conflit".to_string()) {
                    let current = format!("{}Version VM de démonstration T12.\n", editor.loaded);
                    let result = crate::data::EveFileWriteResult {
                        id: "capture-conflit".to_string(),
                        status: crate::data::EveWriteStatus::Conflict,
                        new_sha256: None,
                        mtime: None,
                        backup_name: None,
                        current_content: Some(current),
                        current_sha256: Some("sha-vm-capture".to_string()),
                        current_truncated: false,
                        error: None,
                    };
                    editor.apply_result(&result);
                }
            }
            "waiting" => {
                editor
                    .buffer
                    .push_str("Ligne en attente de démonstration T12.\n");
                if editor.begin_save("capture-attente".to_string()) {
                    let result = crate::data::EveFileWriteResult {
                        id: "capture-attente".to_string(),
                        status: crate::data::EveWriteStatus::Pending,
                        new_sha256: None,
                        mtime: None,
                        backup_name: None,
                        current_content: None,
                        current_sha256: None,
                        current_truncated: false,
                        error: None,
                    };
                    editor.apply_result(&result);
                }
            }
            "saved" => {
                editor
                    .buffer
                    .push_str("Ligne enregistrée de démonstration T12.\n");
                if editor.begin_save("capture-succes".to_string()) {
                    let result = crate::data::EveFileWriteResult {
                        id: "capture-succes".to_string(),
                        status: crate::data::EveWriteStatus::Ok,
                        new_sha256: Some(editor.base_sha256.clone()),
                        mtime: None,
                        backup_name: Some("TOOLS.md.bak-20261221-123000".to_string()),
                        current_content: None,
                        current_sha256: None,
                        current_truncated: false,
                        error: None,
                    };
                    editor.apply_result(&result);
                }
            }
            "error" => {
                editor
                    .buffer
                    .push_str("Ligne en erreur de démonstration T12.\n");
                if editor.begin_save("capture-erreur".to_string()) {
                    let result = crate::data::EveFileWriteResult {
                        id: "capture-erreur".to_string(),
                        status: crate::data::EveWriteStatus::Error,
                        new_sha256: None,
                        mtime: None,
                        backup_name: None,
                        current_content: None,
                        current_sha256: None,
                        current_truncated: false,
                        error: Some("contenu refusé (démonstration)".to_string()),
                    };
                    editor.apply_result(&result);
                }
            }
            _ => {}
        }
    }

    /// Preuve aller-retour réelle (dev uniquement,
    /// `EVE_T12_AUTOSAVE=add|remove`) : ajoute ou retire la
    /// ligne marqueur dans TOOLS.md via le panneau, une fois le
    /// chat connecté et l'éditeur chargé.
    fn dev_t12_autosave_tick(&mut self) {
        if self.t12_autosave_done || !self.chat_connected {
            return;
        }
        let Some(mode) = dev_t12_autosave() else {
            return;
        };
        let delay = dev_t12_autosave_delay();
        let ready = self
            .connected_since
            .map(|since| since.elapsed() >= Duration::from_secs(delay))
            .unwrap_or(false);
        if !ready {
            return;
        }
        let Some(editor) = self.editors.get_mut("tools") else {
            return;
        };
        let marker_line = format!("{T12_MARKER}\n");
        match mode.as_str() {
            "add" => {
                if editor.is_modified() || editor.buffer.contains(T12_MARKER) {
                    return;
                }
                if !editor.buffer.ends_with('\n') {
                    editor.buffer.push('\n');
                }
                editor.buffer.push_str(&marker_line);
                self.t12_autosave_done = true;
                self.start_eve_save("tools");
            }
            "remove" => {
                if !editor.buffer.contains(T12_MARKER) {
                    return;
                }
                editor.buffer = editor.buffer.replace(&marker_line, "");
                self.t12_autosave_done = true;
                self.start_eve_save("tools");
            }
            _ => {}
        }
    }

    /// Temps réel : draine les événements du watcher et relit les sources
    /// touchées. Repli polling (1 s) si le watcher est inactif.
    fn pump(&mut self, ctx: &egui::Context) {
        // T05 M5 : relire le réglage d'animation Windows toutes les 10 s.
        if self.last_reduced_check.elapsed() >= Duration::from_secs(10) {
            self.last_reduced_check = Instant::now();
            let reduced = windows_reduced_motion();
            if reduced != self.reduced_motion {
                self.reduced_motion = reduced;
                apply_animation_time(ctx, reduced);
                ctx.request_repaint();
            }
        }
        self.drain_channels(ctx);
        self.pump_eve_saves(ctx);
        let mut dirty = false;
        if let Some(rx) = &self.watcher_rx {
            let mut kinds: Vec<SourceKind> = Vec::new();
            while let Ok(res) = rx.try_recv() {
                if let Ok(event) = res {
                    for path in &event.paths {
                        let kind = classify_path(path);
                        if kind != SourceKind::Other && !kinds.contains(&kind) {
                            kinds.push(kind);
                        }
                    }
                }
            }
            for kind in kinds {
                match kind {
                    SourceKind::Status => self.load_snapshot(),
                    SourceKind::Commands | SourceKind::Results => self.load_commands(),
                    SourceKind::Chat => self.load_chat(),
                    SourceKind::EveSystem => self.load_system(),
                    SourceKind::EveInfo => self.load_eve_info(),
                    SourceKind::EveCommands => self.load_eve_commands(),
                    SourceKind::Other => {}
                }
                dirty = true;
            }
        }
        if self.last_poll.elapsed() >= Duration::from_secs(1) {
            self.last_poll = Instant::now();
            if !self.watcher_active {
                if self.changed(&Self::path("status.json")) {
                    self.load_snapshot();
                    dirty = true;
                }
                let stamp = Self::results_stamp();
                if self.changed(&Self::path("commands.jsonl")) || stamp != self.results_stamp {
                    self.results_stamp = stamp;
                    self.load_commands();
                    dirty = true;
                }
                if self.changed(&Self::path("chat.jsonl")) {
                    self.load_chat();
                    dirty = true;
                }
                if self.changed(&Self::path("eve-system.json")) {
                    self.load_system();
                    dirty = true;
                }
                if self.changed(&Self::path("eve-info.json")) {
                    self.load_eve_info();
                    dirty = true;
                }
                if self.changed(&Self::path("eve-commands.jsonl")) {
                    self.load_eve_commands();
                    dirty = true;
                }
            }
            if self.state.snapshot.is_none()
                && self.last_api_try.elapsed() >= Duration::from_secs(10)
            {
                self.load_snapshot();
                dirty = true;
            }
        }
        if dirty {
            ctx.request_repaint();
        }
    }

    fn any_running(&self) -> bool {
        self.state
            .snapshot
            .as_ref()
            .map(|s| s.agents.iter().any(|a| a.status == AgentStatus::Running))
            .unwrap_or(false)
            || self
                .state
                .commands
                .iter()
                .any(|c| c.state == CmdState::Running)
            || matches!(self.exec_status, ExecStatus::Running { .. })
            || self
                .exec_lanes
                .as_ref()
                .map(|l| l.lanes.iter().any(|lane| lane.running_id.is_some()))
                .unwrap_or(false)
            || self.eve_panel.console.is_running()
            || self
                .eve_typing_until
                .map(|until| until > Instant::now())
                .unwrap_or(false)
    }
}

/// Repli : récupère le snapshot via l'API locale de la console web.
/// Le token est lu depuis le fichier local et n'est jamais journalisé.
fn fetch_api_snapshot() -> Result<Snapshot, String> {
    let token = std::fs::read_to_string(data_path("token.txt"))
        .map_err(|e| format!("token illisible : {e}"))?;
    let token = token.trim();
    let api_host = api_host();
    let mut stream = TcpStream::connect_timeout(
        &api_host
            .parse()
            .map_err(|e| format!("adresse API invalide : {e}"))?,
        Duration::from_secs(3),
    )
    .map_err(|e| format!("connexion refusée : {e}"))?;
    let req = format!(
        "GET /api/status HTTP/1.1\r\nHost: {api_host}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("envoi échoué : {e}"))?;
    let mut resp = String::new();
    stream
        .read_to_string(&mut resp)
        .map_err(|e| format!("lecture échouée : {e}"))?;
    let body = resp
        .split("\r\n\r\n")
        .nth(1)
        .ok_or_else(|| "réponse API malformée".to_string())?;
    parse_status(body).map_err(|_| "réponse API non reconnue comme snapshot".to_string())
}

// ---------------------------------------------------------------------------
// Rendu moderne
// ---------------------------------------------------------------------------

/// Slot anti-décalage T04 (S3) : rend le badge à sa largeur naturelle
/// puis complète jusqu'à `slot_w` — un changement de texte du badge ne
/// déplace pas ses voisins tant qu'il tient dans le slot. Retourne le
/// rect du badge rendu (couture de test).
fn badge_slot(ui: &mut egui::Ui, slot_w: f32, badge: &theme::Badge, pulse: f32) -> egui::Rect {
    let resp = ui.scope(|ui| draw_badge(ui, badge, pulse)).response;
    reserve_space(ui, slot_w, resp.rect.width());
    resp.rect
}

/// Complète la largeur déjà occupée jusqu'à `slot_w` (réserve S3).
fn reserve_space(ui: &mut egui::Ui, slot_w: f32, used_w: f32) {
    let extra = slot_w - used_w;
    if extra > 0.0 {
        ui.add_space(extra);
    }
}

/// Largeur mesurée d'un texte sur une ligne (police proportionnelle).
fn text_w(ui: &egui::Ui, text: &str, size: f32) -> f32 {
    ui.fonts(|f| {
        f.layout_no_wrap(
            text.to_string(),
            egui::FontId::new(size, egui::FontFamily::Proportional),
            TEXT,
        )
        .size()
        .x
    })
}

/// Largeur d'un texte mesurée avec le job du rendu strong (titre et
/// badges) : même `WidgetText` que le label rendu, pas une mesure
/// régulière approchée.
fn text_w_strong(ui: &egui::Ui, text: &str, size: f32) -> f32 {
    let wt = egui::WidgetText::from(egui::RichText::new(text).size(size).strong().color(TEXT));
    let job = wt.into_layout_job(ui.style(), egui::FontSelection::Default, egui::Align::Min);
    ui.fonts(|f| f.layout_job((*job).clone()).size().x)
}

/// Largeur nécessaire à la barre supérieure sur une rangée (T04
/// M3/S3) : somme exacte des empreintes rendues par
/// `top_bar_row1_render`, `top_bar_row2_render` et `top_bar_clock_render`. Textes mesurés
/// avec le job du rendu (titre et badges en strong, libellés et
/// bouton en régulier, horloge en monospace), badges au chrome
/// mesuré 33 px, slots S3 en empreinte complète (badge + réserve).
/// Espacements comptés un par un : SP_16 après le titre, 6
/// item_spacing fixes (après le titre, après chacun des 4 slots,
/// entre Rafraîchir et l'horloge) et un item_spacing par libellé
/// conditionnel présent. Un `add_space` de réserve n'ajoute pas
/// d'espacement propre (mesuré) : il est inclus dans le slot.
fn top_bar_needed_w(
    ui: &egui::Ui,
    presence_text: &str,
    chat_connected: bool,
    exec_label: &str,
    from_api: bool,
    watcher_active: bool,
) -> f32 {
    let presence_w = (text_w_strong(ui, presence_text, theme::SIZE_META) + theme::BADGE_CHROME_W)
        .max(theme::SLOT_PRESENCE_W);
    let chat_w = (text_w_strong(ui, &chat_badge(chat_connected).text, theme::SIZE_META)
        + theme::BADGE_CHROME_W)
        .max(theme::SLOT_CHAT_W);
    let exec_w = (text_w_strong(ui, exec_label, theme::SIZE_META) + theme::BADGE_CHROME_W)
        .max(theme::SLOT_EXEC_W);
    let labels_w = (if from_api {
        text_w(ui, "via API locale", SIZE_SECONDARY) + theme::BTN_GAP
    } else {
        0.0
    }) + (if !watcher_active {
        text_w(ui, "· polling (watcher inactif)", SIZE_SECONDARY) + theme::BTN_GAP
    } else {
        0.0
    });
    let clock_w = ui.fonts(|f| {
        f.layout_no_wrap(
            "00:00".to_string(),
            egui::FontId::new(SIZE_CARD_TITLE, egui::FontFamily::Monospace),
            TEXT,
        )
        .size()
        .x
    });
    let refresh_w = text_w(ui, "Rafraîchir", SIZE_BODY) + 2.0 * theme::SP_12;
    text_w_strong(ui, "Eve Console", SIZE_TITLE)
        + SP_16
        + presence_w
        + chat_w
        + exec_w
        + theme::SLOT_TOGGLE_W
        + labels_w
        + refresh_w
        + clock_w
        + 6.0 * theme::BTN_GAP
}

/// Rangée 1 du groupe gauche : titre, présence, chat (slots S3).
/// Retourne (rect présence, rect chat, rect de la rangée).
fn top_bar_row1_render(
    ui: &mut egui::Ui,
    presence: &theme::Badge,
    chat_connected: bool,
    pulse: f32,
) -> (egui::Rect, egui::Rect, egui::Rect) {
    let title = ui.label(
        egui::RichText::new("Eve Console")
            .size(SIZE_TITLE)
            .strong()
            .color(TEXT),
    );
    ui.add_space(SP_16);
    let presence_rect = badge_slot(ui, theme::SLOT_PRESENCE_W, presence, pulse);
    let chat_rect = badge_slot(ui, theme::SLOT_CHAT_W, &chat_badge(chat_connected), pulse);
    let rect = title.rect.union(presence_rect).union(chat_rect);
    (presence_rect, chat_rect, rect)
}

/// Rangée 2 du groupe gauche : exécuteur, bouton réservé, libellés
/// conditionnels en fin de rangée (S3). Retourne (clic bouton, rect
/// exécuteur, rect bouton, rect de la rangée).
#[allow(clippy::too_many_arguments)]
fn top_bar_row2_render(
    ui: &mut egui::Ui,
    exec_kind: ui_logic::ExecKind,
    exec_label: &str,
    exec_enabled: bool,
    from_api: bool,
    watcher_active: bool,
    pulse: f32,
) -> (bool, egui::Rect, egui::Rect, egui::Rect, egui::Id) {
    // S12 : rangée de boutons à BTN_GAP (8 px).
    ui.spacing_mut().item_spacing.x = theme::BTN_GAP;
    let exec_rect = badge_slot(
        ui,
        theme::SLOT_EXEC_W,
        &executor_badge(exec_kind, exec_label),
        pulse,
    );
    // S11 : l'objet du bouton est nommé (jamais « Désactiver » nu).
    let toggle_label = ui_logic::exec_toggle_label(exec_enabled);
    // T04 S3 : largeur réservée (Activer/Désactiver).
    let toggle_resp = ui
        .button(toggle_label)
        .on_hover_text("Activer ou désactiver l'exécuteur intégré de l'app");
    focus_ring_for(ui, &toggle_resp);
    reserve_space(ui, theme::SLOT_TOGGLE_W, toggle_resp.rect.width());
    let mut rect = exec_rect.union(toggle_resp.rect);
    // T04 S3 : libellés conditionnels en fin de rangée — leur
    // apparition ne déplace ni les badges ni l'horloge.
    if from_api {
        let label = ui.label(
            egui::RichText::new("via API locale")
                .size(SIZE_SECONDARY)
                .color(SECONDARY),
        );
        rect = rect.union(label.rect);
    }
    if !watcher_active {
        let label = ui.label(
            egui::RichText::new("· polling (watcher inactif)")
                .size(SIZE_SECONDARY)
                .color(SECONDARY),
        );
        rect = rect.union(label.rect);
    }
    (
        toggle_resp.clicked(),
        exec_rect,
        toggle_resp.rect,
        rect,
        toggle_resp.id,
    )
}

/// Groupe gauche de la barre supérieure (rects = couture de test).
#[allow(dead_code)]
struct TopBarLeft {
    toggle_clicked: bool,
    presence_rect: egui::Rect,
    chat_rect: egui::Rect,
    exec_rect: egui::Rect,
    toggle_rect: egui::Rect,
    rect: egui::Rect,
    /// Id du bouton exécuteur (premier focalisable : cible du
    /// secours de focus générique, fix diag vague).
    toggle_id: egui::Id,
}

/// Une tâche (S13) : icône d'état dessinée + libellé ; le libellé
/// AccessKit porte l'état en texte (« Tâche terminée : … »), jamais la
/// seule icône ni le barré. Non interactif (comportement inchangé).
fn task_row(ui: &mut egui::Ui, task: &crate::data::TaskItem) -> egui::Rect {
    let enabled = ui.is_enabled();
    let mut label_rect = egui::Rect::NOTHING;
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(theme::CHECK_SIZE, theme::CHECK_SIZE),
            egui::Sense::hover(),
        );
        let resp = if task.done {
            ui.painter()
                .circle_filled(rect.center(), theme::CHECK_SIZE / 2.0 - 1.0, GREEN);
            ui.painter().line_segment(
                [
                    rect.center() + egui::vec2(-3.5, 0.0),
                    rect.center() + egui::vec2(-1.0, 3.0),
                ],
                egui::Stroke::new(1.8_f32, BG),
            );
            ui.painter().line_segment(
                [
                    rect.center() + egui::vec2(-1.0, 3.0),
                    rect.center() + egui::vec2(3.5, -3.0),
                ],
                egui::Stroke::new(1.8_f32, BG),
            );
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&task.label)
                        .size(SIZE_BODY)
                        .color(SECONDARY)
                        .strikethrough(),
                )
                .wrap_mode(egui::TextWrapMode::Wrap),
            )
        } else {
            ui.painter().circle_stroke(
                rect.center(),
                theme::CHECK_SIZE / 2.0 - 1.5,
                egui::Stroke::new(1.5_f32, SECONDARY),
            );
            ui.add(
                egui::Label::new(egui::RichText::new(&task.label).size(SIZE_BODY).color(TEXT))
                    .wrap_mode(egui::TextWrapMode::Wrap),
            )
        };
        // S13 : libellé AccessKit complet (texte + état), rôle Label.
        label_rect = resp.rect;
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Label,
                enabled,
                ui_logic::task_a11y_label(task),
            )
        });
    });
    ui.add_space(SP_8);
    label_rect
}

/// État initial de la rubrique Sous-Agents. En build dev uniquement,
/// `EVE_T11_CAPTURE_STATE` injecte l'état voulu pour les captures de
/// preuve statiques (PrintWindow, aucun clic) ; en release, défauts.
fn capture_agents_view() -> AgentsViewState {
    #[cfg(debug_assertions)]
    {
        if let Ok(spec) = std::env::var("EVE_T11_CAPTURE_STATE") {
            return ui_logic::agents_view_from_capture_spec(&spec);
        }
    }
    AgentsViewState::default()
}

/// Ligne marqueur des preuves aller-retour T12 (dev uniquement).
const T12_MARKER: &str = "EVE-T12-MARKER ligne de preuve round-trip";

/// État initial du panneau Eve. En build dev uniquement,
/// `EVE_T12_TAB` / `EVE_T12_FILE` injectent l'onglet et le
/// fichier voulus pour les captures de preuve (PrintWindow,
/// aucun clic) ; en release, défauts.
fn capture_eve_panel() -> ui_eve::EvePanelState {
    let mut panel = ui_eve::EvePanelState::default();
    #[cfg(debug_assertions)]
    {
        panel.tab = parse_eve_tab(
            std::env::var("EVE_T13_TAB")
                .ok()
                .or_else(|| std::env::var("EVE_T12_TAB").ok())
                .as_deref(),
        );
        if let Ok(file) = std::env::var("EVE_T12_FILE") {
            if !file.trim().is_empty() {
                panel.selected_key = file.trim().to_string();
            }
        }
    }
    panel
}

#[cfg(debug_assertions)]
fn parse_eve_tab(raw: Option<&str>) -> ui_logic::EveTab {
    match raw {
        Some("config") => ui_logic::EveTab::Config,
        Some("tools") => ui_logic::EveTab::Tools,
        Some("console") => ui_logic::EveTab::Console,
        _ => ui_logic::EveTab::Settings,
    }
}

/// Etat console de capture (`EVE_T13_STATE`), dev uniquement.
fn dev_t13_state() -> Option<String> {
    #[cfg(debug_assertions)]
    {
        std::env::var("EVE_T13_STATE")
            .ok()
            .filter(|s| !s.trim().is_empty())
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

/// Commande reelle de preuve (`EVE_T13_CMD`), dev uniquement.
fn dev_t13_cmd() -> Option<String> {
    #[cfg(debug_assertions)]
    {
        std::env::var("EVE_T13_CMD")
            .ok()
            .filter(|s| !s.trim().is_empty())
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

/// Depliage historique de capture (`EVE_T13_EXPAND=1`), dev
/// uniquement.
fn dev_t13_expand() -> bool {
    #[cfg(debug_assertions)]
    {
        std::env::var("EVE_T13_EXPAND").is_ok_and(|v| v.trim() == "1")
    }
    #[cfg(not(debug_assertions))]
    {
        false
    }
}

/// Délai sans réponse du bridge avant erreur (phase envoi).
const EVE_SAVE_TIMEOUT_SECS: u64 = 15;
/// Délai sans application par Eve après `pending`.
const EVE_SAVE_WAITING_TIMEOUT_SECS: u64 = 600;

/// Timeout de sauvegarde par phase : 15 s en envoi, 10 min en
/// attente d'application (seam testé, voir `pump_eve_saves`).
fn eve_save_timed_out(waiting: bool, elapsed: Duration) -> bool {
    let limit = if waiting {
        EVE_SAVE_WAITING_TIMEOUT_SECS
    } else {
        EVE_SAVE_TIMEOUT_SECS
    };
    elapsed >= Duration::from_secs(limit)
}

/// État d'éditeur de capture (`EVE_T12_STATE`), dev uniquement.
fn dev_t12_state() -> Option<String> {
    #[cfg(debug_assertions)]
    {
        std::env::var("EVE_T12_STATE")
            .ok()
            .filter(|s| !s.trim().is_empty())
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

/// Défilement initial vers le panneau Eve (`EVE_T12_SCROLL=panel`),
/// dev uniquement (captures sans molette synthétique).
fn dev_t12_scroll_offset() -> Option<f32> {
    #[cfg(debug_assertions)]
    {
        match std::env::var("EVE_T12_SCROLL") {
            Ok(v) if v == "panel" => Some(120.0),
            Ok(v) => v.parse::<f32>().ok(),
            Err(_) => None,
        }
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

/// Aller-retour réel de preuve (`EVE_T12_AUTOSAVE=add|remove`),
/// dev uniquement.
fn dev_t12_autosave() -> Option<String> {
    #[cfg(debug_assertions)]
    {
        std::env::var("EVE_T12_AUTOSAVE")
            .ok()
            .filter(|s| !s.trim().is_empty())
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

fn dev_t12_autosave_delay() -> u64 {
    #[cfg(debug_assertions)]
    {
        std::env::var("EVE_T12_AUTOSAVE_DELAY_SECS")
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(1)
    }
    #[cfg(not(debug_assertions))]
    {
        1
    }
}

/// Résolution automatique du dialogue de conflit pour la preuve
/// du flux réel (`EVE_T12_CONFLICT_ACTION=overwrite|reload`),
/// dev uniquement.
fn dev_t12_conflict_action() -> Option<String> {
    #[cfg(debug_assertions)]
    {
        std::env::var("EVE_T12_CONFLICT_ACTION")
            .ok()
            .filter(|s| !s.trim().is_empty())
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

/// Rangée de filtres Sous-Agents (T11 F2) : boutons statut avec
/// compteurs libellés, bascule « Sessions SSH », recherche texte à
/// filtrage immédiat. Les compteurs agents suivent la recherche
/// courante ; le compteur SSH suit le filtre courant (+ recherche),
/// cohérent avec les sessions de la liste affichée. L'état vit dans
/// `ConsoleApp`.
fn agents_filter_row(ui: &mut egui::Ui, agents: &[crate::data::Agent], view: &mut AgentsViewState) {
    let counts = ui_logic::filter_counts(agents, view.filter, &view.query);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = SP_8;
        ui.spacing_mut().item_spacing.y = SP_4;
        for f in ui_logic::AgentFilter::ALL {
            let resp = filter_toggle_button(
                ui,
                &ui_logic::filter_button_label(f, counts.for_filter(f)),
                view.filter == f,
            );
            if resp.clicked() {
                view.filter = f;
            }
        }
        let resp = filter_toggle_button(ui, &ui_logic::ssh_toggle_label(counts.ssh), view.show_ssh);
        if resp.clicked() {
            view.show_ssh = !view.show_ssh;
        }
    });
    ui.add_space(SP_8);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = SP_8;
        ui.label(
            egui::RichText::new("Recherche :")
                .size(SIZE_SECONDARY)
                .color(SECONDARY),
        );
        let width = ui.available_width().max(0.0);
        let resp = ui.add_sized(
            egui::vec2(width, FILTER_BUTTON_MIN_H),
            egui::TextEdit::singleline(&mut view.query)
                .hint_text("Nom, tâche, avancement, commande SSH…"),
        );
        focus_ring_for(ui, &resp);
    });
}

/// Liste des tâches (S13) : à faire d'abord (ordre du snapshot), puis
/// les terminées sous un dépliable « Terminées (N) » replié par
/// défaut. `done_open` vit dans `ConsoleApp` (état stable entre frames).
fn tasks_list(
    ui: &mut egui::Ui,
    tasks: &[crate::data::TaskItem],
    done_open: &mut bool,
) -> Vec<egui::Rect> {
    let (open, done) = ui_logic::sort_tasks(tasks);
    let mut rects = Vec::new();
    for task in open {
        rects.push(task_row(ui, task));
    }
    if !done.is_empty() {
        let header = egui::CollapsingHeader::new(format!("Terminées ({})", done.len()))
            .id_salt("tasks-terminees")
            .open(Some(*done_open))
            .show_unindented(ui, |ui| {
                for task in &done {
                    rects.push(task_row(ui, task));
                }
            });
        if header.header_response.clicked() {
            *done_open = !*done_open;
        }
        focus_ring_for(ui, &header.header_response);
    }
    rects
}
/// Zone des tâches (couture de test fix diag features) : même
/// défilement que la production ; retourne le rect intérieur et
/// les rects des libellés (preuve de retour à la ligne).
fn tasks_zone(
    ui: &mut egui::Ui,
    tasks: Option<&[crate::data::TaskItem]>,
    done_open: &mut bool,
) -> (egui::Rect, Vec<egui::Rect>) {
    let mut label_rects = Vec::new();
    let out = egui::ScrollArea::vertical()
        .id_salt("tasks")
        .show(ui, |ui| {
            // Fix diag features (Must) : largeur bornée à la zone
            // visible, barre déduite — le libellé se replie au lieu
            // de passer sous le pouce (patron eve_zone).
            ui.set_max_width(ui_logic::scroll_content_width(
                ui.clip_rect().width(),
                ui.available_width(),
                theme::SCROLL_BAR_W,
            ));
            match tasks {
                Some(tasks) if !tasks.is_empty() => {
                    label_rects = tasks_list(ui, tasks, done_open);
                }
                Some(_) => {
                    ui.label(
                        egui::RichText::new("Aucune tâche dans le snapshot.")
                            .size(SIZE_SECONDARY)
                            .color(SECONDARY),
                    );
                }
                None => {
                    ui.label(
                        egui::RichText::new("Snapshot indisponible : tâches inconnues.")
                            .size(SIZE_SECONDARY)
                            .color(AMBER_TEXT),
                    );
                }
            }
        });
    (out.inner_rect, label_rects)
}

/// Zone des sous-agents (couture de test fix diag features) :
/// défilement borné en hauteur, indépendant des tâches (T04 M3).
fn agents_zone(
    ui: &mut egui::Ui,
    snapshot: Option<&Snapshot>,
    frame: &FrameInfo,
    expanded: &mut HashSet<AgentKey>,
    focus_prev: &mut Vec<(ui_agents::AgentFocusKey, egui::Id)>,
    view: &mut AgentsViewState,
    max_h: f32,
) -> egui::Rect {
    egui::ScrollArea::vertical()
        .id_salt("agents")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
        // Fix diag features (S1) : pas de rétrécissement en largeur
        // — sinon le pouce se pose sur le bord droit du contenu
        // étroit (bouton de l'état vide).
        .auto_shrink([false, true])
        .max_height(max_h)
        .show(ui, |ui| {
            ui.set_max_width(ui_logic::scroll_content_width(
                ui.clip_rect().width(),
                ui.available_width(),
                theme::SCROLL_BAR_W,
            ));
            ui_agents::show(ui, snapshot, frame, expanded, focus_prev, view);
        })
        .inner_rect
}

/// Zone du chat (couture de test fix diag features) : messages
/// épinglés en bas, hauteur garantie par l'appelant (T04 M3).
/// Retourne (rect intérieur, texte à renvoyer, rect du libellé
/// d'état vide).
fn chat_zone(
    ui: &mut egui::Ui,
    chat: &[ChatMsg],
    now: chrono::DateTime<Utc>,
    max_h: f32,
) -> (egui::Rect, Option<String>, Option<egui::Rect>) {
    let mut resend = None;
    let mut empty_rect = None;
    let out = egui::ScrollArea::vertical()
        .id_salt("chat")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
        .stick_to_bottom(true)
        // Fix diag features (S1) : pas de rétrécissement en largeur
        // — sinon le pouce recouvre la fin de « Aucun message. ».
        .auto_shrink([false, true])
        .max_height(max_h)
        .show(ui, |ui| {
            ui.set_max_width(ui_logic::scroll_content_width(
                ui.clip_rect().width(),
                ui.available_width(),
                theme::SCROLL_BAR_W,
            ));
            if chat.is_empty() {
                empty_rect = Some(
                    ui.label(
                        egui::RichText::new("Aucun message.")
                            .size(SIZE_SECONDARY)
                            .color(SECONDARY),
                    )
                    .rect,
                );
            }
            for msg in chat {
                if ui_chat::bubble(ui, msg, now) {
                    resend = Some(msg.text.clone());
                }
                ui.add_space(SP_8);
            }
        });
    (out.inner_rect, resend, empty_rect)
}

/// Groupe horloge de la barre supérieure (ancré à droite). Retourne
/// (clic Rafraîchir, rect bouton, rect horloge).
fn top_bar_clock_render(ui: &mut egui::Ui, clock_text: &str) -> (bool, egui::Rect, egui::Rect) {
    let mut clicked = false;
    let mut refresh_rect = egui::Rect::NOTHING;
    let mut clock_rect = egui::Rect::NOTHING;
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        // S12 : écart Rafraîchir/horloge à BTN_GAP (8 px).
        ui.spacing_mut().item_spacing.x = theme::BTN_GAP;
        let clock = ui.label(
            egui::RichText::new(clock_text)
                .monospace()
                .size(SIZE_CARD_TITLE)
                .color(TEXT),
        );
        clock_rect = clock.rect;
        let refresh = ui
            .button("Rafraîchir")
            .on_hover_text("Relire statut, commandes et chat");
        focus_ring_for(ui, &refresh);
        refresh_rect = refresh.rect;
        clicked = refresh.clicked();
    });
    (clicked, refresh_rect, clock_rect)
}

/// Résultat d'une frame de barre supérieure (couture de test T04).
#[allow(dead_code)]
struct TopBarOutcome {
    toggle_clicked: bool,
    refresh_clicked: bool,
    one_line: bool,
    left: TopBarLeft,
    left_end_x: f32,
    refresh_rect: egui::Rect,
    clock_rect: egui::Rect,
}

/// Barre supérieure complète : une rangée si `top_bar_needed_w`
/// tient dans la largeur disponible, sinon deux rangées explicites
/// (titre/présence/chat, puis exécuteur/bouton/libellés avec
/// l'horloge ancrée à droite sur la même rangée) — jamais de
/// chevauchement, et la hauteur reste bornée à 820x520. À la
/// fenêtre minimale (820, disponible 788), la rangée 1 tient en
/// 502 px et la rangée 2 en 752 px horloge incluse, libellés
/// dégradés compris.
#[allow(clippy::too_many_arguments)]
fn top_bar_render(
    ui: &mut egui::Ui,
    presence: &theme::Badge,
    chat_connected: bool,
    exec_kind: ui_logic::ExecKind,
    exec_label: &str,
    exec_enabled: bool,
    from_api: bool,
    watcher_active: bool,
    pulse: f32,
    clock_text: &str,
) -> TopBarOutcome {
    let needed = top_bar_needed_w(
        ui,
        &presence.text,
        chat_connected,
        exec_label,
        from_api,
        watcher_active,
    );
    let one_line = ui.available_width() >= needed;
    if one_line {
        let mut outcome = None;
        ui.horizontal(|ui| {
            let (presence_rect, chat_rect, rect1) =
                top_bar_row1_render(ui, presence, chat_connected, pulse);
            let (toggle_clicked, exec_rect, toggle_rect, rect2, toggle_id) = top_bar_row2_render(
                ui,
                exec_kind,
                exec_label,
                exec_enabled,
                from_api,
                watcher_active,
                pulse,
            );
            let left_end_x = ui.cursor().min.x;
            let (refresh_clicked, refresh_rect, clock_rect) = top_bar_clock_render(ui, clock_text);
            outcome = Some(TopBarOutcome {
                toggle_clicked,
                refresh_clicked,
                one_line: true,
                left: TopBarLeft {
                    toggle_clicked,
                    presence_rect,
                    chat_rect,
                    exec_rect,
                    toggle_rect,
                    rect: rect1.union(rect2),
                    toggle_id,
                },
                left_end_x,
                refresh_rect,
                clock_rect,
            });
        });
        outcome.expect("barre supérieure une rangée")
    } else {
        let mut row1 = None;
        ui.horizontal(|ui| {
            row1 = Some(top_bar_row1_render(ui, presence, chat_connected, pulse));
        });
        let (presence_rect, chat_rect, rect1) = row1.expect("rangée 1");
        let mut row2 = None;
        ui.horizontal(|ui| {
            let (toggle_clicked, exec_rect, toggle_rect, rect2, toggle_id) = top_bar_row2_render(
                ui,
                exec_kind,
                exec_label,
                exec_enabled,
                from_api,
                watcher_active,
                pulse,
            );
            let left_end_x = ui.cursor().min.x;
            let (refresh_clicked, refresh_rect, clock_rect) = top_bar_clock_render(ui, clock_text);
            row2 = Some((
                toggle_clicked,
                exec_rect,
                toggle_rect,
                rect2,
                toggle_id,
                left_end_x,
                refresh_clicked,
                refresh_rect,
                clock_rect,
            ));
        });
        let (
            toggle_clicked,
            exec_rect,
            toggle_rect,
            rect2,
            toggle_id,
            left_end_x,
            refresh_clicked,
            refresh_rect,
            clock_rect,
        ) = row2.expect("rangée 2");
        TopBarOutcome {
            toggle_clicked,
            refresh_clicked,
            one_line: false,
            left: TopBarLeft {
                toggle_clicked,
                presence_rect,
                chat_rect,
                exec_rect,
                toggle_rect,
                rect: rect1.union(rect2),
                toggle_id,
            },
            left_end_x,
            refresh_rect,
            clock_rect,
        }
    }
}

/// Contrôle segmenté Activité/Eve (T10). Le badge rouge sur
/// « Activité » (échecs commandes + agents) garde les échecs
/// visibles depuis la vue Eve.
fn view_segmented(ui: &mut egui::Ui, view: &mut CentralView, alert_count: usize) {
    egui::Frame::new()
        .fill(theme::SURFACE)
        .stroke(egui::Stroke::new(1.0_f32, theme::BORDER_STRONG))
        .corner_radius(theme::RADIUS_CONTROL)
        .inner_margin(egui::Margin::symmetric(SP_8 as i8, 2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = SP_8;
                let act = ui.selectable_value(view, CentralView::Activity, "Activité");
                focus_ring_for(ui, &act);
                if alert_count > 0 {
                    let pill = widgets::pill_frame(theme::RED_SOLID, theme::RED_SOLID, 1.0_f32)
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(alert_count.to_string())
                                    .size(theme::SIZE_META)
                                    .strong()
                                    .color(theme::ON_ACCENT),
                            );
                        })
                        .response
                        .on_hover_text(ui_logic::activity_alert_label(alert_count));
                    // Fix diag features (S2) : le compte d'alertes est
                    // porté par l'arbre AccessKit, pas seulement par le
                    // survol — lisible au lecteur d'écran depuis Eve.
                    pill.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::WidgetType::Label,
                            true,
                            ui_logic::activity_alert_label(alert_count),
                        )
                    });
                }
                let eve = ui.selectable_value(view, CentralView::Eve, "Eve");
                focus_ring_for(ui, &eve);
            });
        });
}

/// Zone Système de la vue Eve (T10 F1) : défilement borné au même
/// budget que les commandes — le chat épinglé en dessous garde sa
/// hauteur garantie (T04). Retourne le rect intérieur du
/// défilement (couture du test layout 820 vue Eve).
#[cfg(test)]
fn eve_system_zone(
    ui: &mut egui::Ui,
    system: Option<&EveSystem>,
    cpu_hist: &[f64],
    ram_hist: &[f64],
    now: chrono::DateTime<Utc>,
    error: Option<&str>,
    max_h: f32,
) -> egui::Rect {
    egui::ScrollArea::vertical()
        .id_salt("eve-system")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
        .min_scrolled_height(theme::CMDS_FLOOR_H)
        .max_height(max_h)
        .show(ui, |ui| {
            // Fix 820 : la largeur du contenu est bornée à la zone
            // visible (clip), sinon un enfant large gonfle la
            // largeur de contenu du défilement (il suit le contenu
            // en largeur) puis la colonne centrale entière, et la
            // saisie passe hors écran à droite.
            let avail = ui.clip_rect().width().min(ui.available_width());
            ui.set_max_width(avail);
            widgets::card(ui, egui::Id::new("eve-system-card"), false, |ui| {
                ui_system::show(ui, system, cpu_hist, ram_hist, now, error);
            });
        })
        .inner_rect
}

/// Compteur de fraîcheur du panneau Eve (en-tête de section).
fn eve_info_counter(info: Option<&EveInfo>, now: chrono::DateTime<Utc>) -> String {
    match info {
        None => "en attente du bridge".to_string(),
        Some(info) => match info.generated_at {
            Some(gen) => relative_time(gen, now),
            None => "fraîcheur inconnue".to_string(),
        },
    }
}

/// Zone Eve complète (T12 F3a) : Système en tête (T10), puis le
/// panneau Eve (onglets Settings / Configuration / Outils &
/// Skills), dans le même budget borné que les commandes — le
/// chat épinglé en dessous garde sa hauteur garantie (T04).
/// Un seul défilement borné : à 820x520 le panneau défile dans
/// la zone, la saisie reste entière. Retourne le rect intérieur
/// (couture du test layout 820 panneau) et l'action du panneau.
#[allow(clippy::too_many_arguments)]
fn eve_zone(
    ui: &mut egui::Ui,
    system: Option<&EveSystem>,
    cpu_hist: &[f64],
    ram_hist: &[f64],
    now: chrono::DateTime<Utc>,
    system_error: Option<&str>,
    info: Option<&EveInfo>,
    info_error: Option<&str>,
    editors: &mut HashMap<String, ui_logic::EditorState>,
    panel: &mut ui_eve::EvePanelState,
    history: &[EveCommandHistoryEntry],
    max_h: f32,
) -> (egui::Rect, ui_eve::EvePanelAction) {
    let mut action = ui_eve::EvePanelAction::None;
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt("eve-zone")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
        .min_scrolled_height(theme::CMDS_FLOOR_H)
        .max_height(max_h);
    // Preuve par capture (dev uniquement) : défilement initial
    // vers le panneau Eve, sans souris ni molette synthétique.
    if let Some(offset) = dev_t12_scroll_offset() {
        scroll = scroll.vertical_scroll_offset(offset);
    }
    let rect = scroll
        .show(ui, |ui| {
            // Fix 820 : largeur bornée à la zone visible (clip),
            // barre de défilement déduite — un contenu qui remplit
            // exactement le viewport élargirait la colonne de la
            // largeur de la barre (cliquet ScrollArea).
            ui.set_max_width(ui_logic::scroll_content_width(
                ui.clip_rect().width(),
                ui.available_width(),
                theme::SCROLL_BAR_W,
            ));
            widgets::card(ui, egui::Id::new("eve-system-card"), false, |ui| {
                ui_system::show(ui, system, cpu_hist, ram_hist, now, system_error);
            });
            ui.add_space(SP_8);
            section_header(ui, "Panneau Eve", &eve_info_counter(info, now));
            ui.add_space(SP_4);
            widgets::card(ui, egui::Id::new("eve-panel-card"), false, |ui| {
                action = ui_eve::show(ui, info, info_error, editors, panel, history, now);
            });
        })
        .inner_rect;
    (rect, action)
}

/// Rangée d'en-tête chat (T04 S3) : compteur et indicateur de
/// saisie à largeur réservée, libellé reconnexion en fin de
/// rangée. Retourne (rect en-tête, rect indicateur, rect
/// reconnexion éventuel).
fn chat_header_row(
    ui: &mut egui::Ui,
    chat_count: usize,
    typing_now: bool,
    chat_connected: bool,
) -> (egui::Rect, egui::Rect, Option<egui::Rect>) {
    let mut header_rect = egui::Rect::NOTHING;
    let mut typing_rect = egui::Rect::NOTHING;
    let mut reconnect_rect = None;
    ui.horizontal(|ui| {
        // T04 S3 : en-tête à largeur réservée — le compteur qui
        // change de chiffres ne déplace pas l'indicateur.
        let header = ui
            .scope(|ui| section_header(ui, "Chat", &ui_logic::chat_counter_label(chat_count)))
            .response;
        header_rect = header.rect;
        reserve_space(ui, theme::SLOT_CHAT_HEADER_W, header.rect.width());
        // T04 S3 : emplacement réservé pour « Eve écrit… » — son
        // apparition ne déplace pas le libellé reconnexion.
        let typing = ui
            .scope(|ui| {
                if typing_now {
                    ui.label(
                        egui::RichText::new("Eve écrit…")
                            .size(SIZE_SECONDARY)
                            .color(GREEN_TEXT),
                    );
                }
            })
            .response;
        typing_rect = typing.rect;
        reserve_space(ui, theme::SLOT_TYPING_W, typing.rect.width());
        if !chat_connected {
            // Fix 820 : libellé tronqué à la largeur restante de la
            // rangée (texte complet au survol, badge chat de la
            // barre supérieure en doublon) — en pleine largeur il
            // élargissait la colonne centrale au-delà du clip et
            // poussait la saisie hors écran à droite.
            let label = ui
                .add(
                    egui::Label::new(
                        egui::RichText::new("reconnexion au serveur de chat…")
                            .size(SIZE_SECONDARY)
                            .color(AMBER_TEXT),
                    )
                    .truncate(),
                )
                .on_hover_text("reconnexion au serveur de chat…");
            reconnect_rect = Some(label.rect);
        }
    });
    (header_rect, typing_rect, reconnect_rect)
}

/// Rects rendus par l'en-tête du défilement Commandes (couture de
/// test 820 px : aucun rect ne doit dépasser la zone centrale).
struct CommandsHeadRects {
    executor: Option<egui::Rect>,
    note_details: Vec<egui::Rect>,
}

/// En-tête du défilement Commandes : statut exécuteur, notes
/// d'exécution structurées (M2) et lignes invalides. Extrait de
/// `update` pour le test headless 820 px (fix diag vague).
fn commands_scroll_head(
    ui: &mut egui::Ui,
    exec_status: &ExecStatus,
    exec_notes: &[(String, chrono::DateTime<chrono::FixedOffset>)],
    invalid_count: usize,
    invalid_notes: &[String],
    pulse: f32,
) -> CommandsHeadRects {
    let mut rects = CommandsHeadRects {
        executor: None,
        note_details: Vec::new(),
    };
    // Fix diag vague : la largeur du contenu du défilement est bornée
    // à la zone visible (clip), sinon un enfant large gonfle la
    // largeur de contenu d'une frame à l'autre et les lignes
    // suivantes sont coupées au bord droit à 820 px. La borne vaut
    // aussi pour les cartes rendues après cet en-tête.
    let avail = ui.clip_rect().width().min(ui.available_width());
    ui.set_max_width(avail);
    let executor_line = |ui: &mut egui::Ui, color: egui::Color32, text: &str| {
        ui.allocate_ui_with_layout(
            egui::Vec2::new(avail, ui.spacing().interact_size.y),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.add(
                    egui::Label::new(egui::RichText::new(text).size(SIZE_SECONDARY).color(color))
                        .wrap_mode(egui::TextWrapMode::Wrap),
                )
                .rect
            },
        )
        .inner
    };
    match exec_status {
        ExecStatus::PausedEveRun => {
            rects.executor = Some(executor_line(
                ui,
                VIOLET_TEXT,
                "Terminal eve-run actif : exécuteur de l'app en pause (anti-doublon). Ferme eve-run (Ctrl+C) pour basculer sur l'app.",
            ));
            ui.add_space(SP_4);
        }
        ExecStatus::HeldByOther => {
            rects.executor = Some(executor_line(
                ui,
                SECONDARY,
                "Exécuteur détenu par une autre instance de l'app.",
            ));
            ui.add_space(SP_4);
        }
        ExecStatus::Disabled => {
            rects.executor = Some(executor_line(
                ui,
                RED_TEXT,
                "Exécuteur désactivé : les commandes d'Eve ne s'exécuteront pas via l'app.",
            ));
            ui.add_space(SP_4);
        }
        _ => {}
    }
    for (note, at) in exec_notes {
        // M2 : note structurée — badge de type (échec rouge
        // plein, succès vert, expirée ambre) + heure locale ;
        // l'id ne vit qu'en détail.
        let (kind, detail) = ui_logic::exec_note_badge(note);
        let badge = match kind {
            ui_logic::ExecNoteKind::Success => cmd_badge(&CmdState::Success, None),
            ui_logic::ExecNoteKind::Failure(code) => cmd_badge(&CmdState::Failed(code), None),
            ui_logic::ExecNoteKind::Expired => {
                cmd_badge(&CmdState::Pending, Some(theme::CMD_EXPIRY_SECS + 1))
            }
            ui_logic::ExecNoteKind::Info => theme::badge_exec_info(),
        };
        let time_text = ui_logic::exec_note_hhmm(*at);
        let time_w = {
            let wt = egui::WidgetText::from(
                egui::RichText::new(&time_text)
                    .size(SIZE_SECONDARY)
                    .color(SECONDARY),
            );
            let job =
                wt.into_layout_job(ui.style(), egui::FontSelection::Default, egui::Align::Min);
            ui.fonts(|f| f.layout_job((*job).clone()).size().x)
        };
        let badge_w = badge_size(ui, &badge).x;
        // Fix diag vague : le détail prend la largeur restante
        // mesurée (badge + heure réservés), tronqué avec ellipse,
        // texte complet au survol — jamais coupé au bord.
        let detail_w = (avail - badge_w - time_w - 2.0 * SP_8).max(0.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = SP_8;
            draw_badge(ui, &badge, pulse);
            ui.label(
                egui::RichText::new(&time_text)
                    .size(SIZE_SECONDARY)
                    .color(SECONDARY),
            );
            if let Some(detail) = &detail {
                let row_h = badge_size(ui, &badge).y;
                // Fix diag features (S5) : le résumé peint porte
                // l'id court (8 caractères) ; l'id complet reste en
                // détail — survol et libellé AccessKit.
                let summary = ui_logic::exec_note_summary(detail);
                let resp = ui
                    .allocate_ui_with_layout(
                        egui::Vec2::new(detail_w, row_h),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&summary)
                                        .size(SIZE_SECONDARY)
                                        .color(SECONDARY),
                                )
                                .truncate(),
                            )
                        },
                    )
                    .inner
                    .on_hover_text(detail);
                resp.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Label, true, detail.clone())
                });
                rects.note_details.push(resp.rect);
            }
        });
    }
    if invalid_count > 0 {
        let wrapped = |ui: &mut egui::Ui, text: String| {
            ui.allocate_ui_with_layout(
                egui::Vec2::new(avail, ui.spacing().interact_size.y),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(text)
                                .size(SIZE_SECONDARY)
                                .color(RED_TEXT),
                        )
                        .wrap_mode(egui::TextWrapMode::Wrap),
                    )
                },
            );
        };
        wrapped(
            ui,
            format!(
                "{} ligne(s) de commande invalide(s) ignorée(s)",
                invalid_count
            ),
        );
        for note in invalid_notes {
            wrapped(ui, note.clone());
        }
    }
    if !exec_notes.is_empty() || invalid_count > 0 {
        ui.add_space(SP_4);
    }
    rects
}

impl ConsoleApp {
    /// Fermeture de l'app (spec Q7) : Shutdown tue les voies par
    /// arbre et écrit les `.exit` 130, join borné à 10 s (jamais de
    /// hang infini à la fermeture). Idempotent (on_exit puis Drop).
    fn shutdown_executor(&mut self) {
        if let Some(handle) = self.exec_handle.take() {
            let _ = self.exec_tx.send(ExecControl::Shutdown);
            let deadline = Instant::now() + Duration::from_secs(10);
            while !handle.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(25));
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for ConsoleApp {
    fn drop(&mut self) {
        self.shutdown_executor();
    }
}

impl eframe::App for ConsoleApp {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shutdown_executor();
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pump(ctx);
        let running = self.any_running();
        // T05 M5 : 50 ms seulement si activité + mouvement autorisé,
        // sinon tick 1 s (horloge et durées continuent de s'actualiser).
        ctx.request_repaint_after(ui_logic::repaint_interval(running, self.reduced_motion));
        let now = Utc::now();
        let time = ctx.input(|i| i.time);
        let pulse = ui_logic::pulse_at(time, self.reduced_motion);
        let frame = FrameInfo {
            now,
            pulse,
            time,
            reduced_motion: self.reduced_motion,
        };

        egui::TopBottomPanel::top("top")
            .frame(
                egui::Frame::new()
                    .fill(PANEL)
                    .inner_margin(egui::Margin::symmetric(CARD_PADDING as i8, SP_8 as i8)),
            )
            .show(ctx, |ui| {
                // T04 S3/M3 : une rangée si la largeur exacte de
                // `top_bar_needed_w` tient, sinon horloge sur une
                // seconde rangée — jamais de chevauchement.
                let presence = presence_badge(&ui_logic::presence_kind(
                    self.chat_connected,
                    self.eve_online_ws,
                    self.state.snapshot.as_ref(),
                    now,
                ));
                // T15 15c : badge filtré par le statut actif
                // (snapshot périmé jamais annoncé).
                let (exec_kind, exec_label) =
                    ui_logic::executor_badge_parts(&self.exec_status, self.exec_lanes.as_ref());
                let clock_text = ui_logic::format_clock(Local::now());
                let outcome = top_bar_render(
                    ui,
                    &presence,
                    self.chat_connected,
                    exec_kind,
                    &exec_label,
                    self.exec_enabled,
                    self.state.snapshot_from_api,
                    self.watcher_active,
                    pulse,
                    &clock_text,
                );
                self.toggle_id = outcome.left.toggle_id;
                if outcome.toggle_clicked {
                    self.exec_enabled = !self.exec_enabled;
                    let _ = self
                        .exec_tx
                        .send(ExecControl::SetEnabled(self.exec_enabled));
                }
                if outcome.refresh_clicked {
                    self.reload_all();
                }
                if let Some(err) = &self.state.snapshot_error {
                    ui.add_space(SP_4);
                    ui.colored_label(RED_TEXT, err);
                }
            });

        egui::SidePanel::left("left")
            .resizable(true)
            // T04 M3 : bornes 320..=560, défaut 450 conservé.
            .width_range(theme::PANEL_MIN_W..=theme::PANEL_MAX_W)
            .default_width(theme::PANEL_DEFAULT_W)
            .frame(
                egui::Frame::new()
                    .fill(BG)
                    .inner_margin(egui::Margin::same(CARD_PADDING as i8)),
            )
            .show(ctx, |ui| {
                // S4 : compteur agents libellé (SSH exclues du compte).
                let agents_label = self
                    .state
                    .snapshot
                    .as_ref()
                    .map(|s| ui_logic::agents_counter_label(&s.agents))
                    .unwrap_or_else(|| ui_logic::agents_counter_label(&[]));
                section_header(ui, "Sous-agents", &agents_label);
                // T11 F2 : rangée de filtres + recherche (état en session).
                let agents_slice: &[crate::data::Agent] = self
                    .state
                    .snapshot
                    .as_ref()
                    .map(|s| s.agents.as_slice())
                    .unwrap_or(&[]);
                agents_filter_row(ui, agents_slice, &mut self.agents_view);
                ui.add_space(SP_8);
                // T04 M3 : les agents cèdent avant les tâches
                // (TASKS_MIN_H garanti, défilements indépendants).
                let agents_budget = ui.available_height() - theme::TASKS_CHROME_H;
                let agents_lh = ui_logic::layout_heights(agents_budget);
                agents_zone(
                    ui,
                    self.state.snapshot.as_ref(),
                    &frame,
                    &mut self.expanded_agents,
                    &mut self.agents_focus_prev,
                    &mut self.agents_view,
                    agents_lh.agents_max,
                );

                ui.add_space(SP_16);
                // S4 : compteur tâches libellé ; snapshot absent :
                // « tâches inconnues » (l'état indisponible du corps
                // reste inchangé).
                let tasks_label = self
                    .state
                    .snapshot
                    .as_ref()
                    .map(|s| ui_logic::tasks_counter_label(&s.tasks))
                    .unwrap_or_else(|| "tâches inconnues".to_string());
                section_header(ui, "Tâches", &tasks_label);
                let mut tasks_done_open = self.tasks_done_open;
                tasks_zone(
                    ui,
                    self.state.snapshot.as_ref().map(|s| s.tasks.as_slice()),
                    &mut tasks_done_open,
                );
                self.tasks_done_open = tasks_done_open;
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG)
                    .inner_margin(egui::Margin::same(CARD_PADDING as i8)),
            )
            .show(ctx, |ui| {
                if self.view == CentralView::Eve {
                    // T10 fix 820 : la vue Eve ajoute le chrome du
                    // segmenté au budget T04 ; densité verticale
                    // resserrée pour que chat >= 160 px et saisie
                    // entière tiennent à 820x520 (M3).
                    ui.spacing_mut().item_spacing.y = SP_4;
                }
                // T10 : contrôle segmenté Activité/Eve. Le badge rouge
                // sur « Activité » (échecs commandes + agents) garde
                // les échecs visibles depuis la vue Eve.
                let alert_count = ui_logic::activity_alert_count(
                    &self.state.commands,
                    self.state
                        .snapshot
                        .as_ref()
                        .map(|s| s.agents.as_slice())
                        .unwrap_or(&[]),
                );
                view_segmented(ui, &mut self.view, alert_count);
                ui.add_space(SP_8);
                match self.view {
                    CentralView::Activity => {
                        section_header(
                            ui,
                            "Commandes Eve Run",
                            &ui_logic::commands_counter_label(&self.state.commands),
                        );
                        if let Some(err) = &self.state.commands_error {
                            ui.colored_label(RED_TEXT, err);
                        }
                    }
                    CentralView::Eve => {
                        section_header(
                            ui,
                            "Système Eve",
                            &ui_system::freshness_counter(self.system.as_ref(), now),
                        );
                    }
                }
                // T04 M3 : budget des deux défilements centraux. Les
                // notes d'exécuteur vivent dans le défilement des
                // commandes : leur nombre ne doit pas écraser le chat.
                let chat_error_h = if self.state.chat_error.is_some() {
                    theme::CHAT_ERROR_RESERVE_H
                } else {
                    0.0
                };
                let scroll_budget = ui.available_height()
                    - theme::CHAT_HEADER_RESERVE_H
                    - theme::CHAT_INPUT_RESERVE_H
                    - chat_error_h;
                let central_lh = ui_logic::layout_heights(scroll_budget);
                match self.view {
                    CentralView::Activity => {
                        egui::ScrollArea::vertical()
                            .id_salt("commands")
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                            )
                            // Le minimum egui (64) écraserait cmds_max=48 :
                            // le plancher T04 doit rester effectif.
                            .min_scrolled_height(theme::CMDS_FLOOR_H)
                            .max_height(central_lh.cmds_max)
                            .show(ui, |ui| {
                                // T04 M3 : statut exécuteur dans le défilement —
                                // sa hauteur variable ne doit pas écraser le chat.
                                commands_scroll_head(
                                    ui,
                                    &self.exec_status,
                                    &self.exec_notes,
                                    self.invalid_count,
                                    &self.invalid_notes,
                                    pulse,
                                );

                                let actions = ui_commands::show(
                                    ui,
                                    &self.state.commands,
                                    self.exec_lanes.as_ref(),
                                    &self.exec_status,
                                    &frame,
                                    &self.cmd_mtimes,
                                    &mut self.cmd_ui,
                                );
                                if let Some(lane) = actions.stop_lane {
                                    let _ = self.exec_tx.send(ExecControl::StopLane(lane));
                                }
                                if actions.stop_all {
                                    let _ = self.exec_tx.send(ExecControl::StopAll);
                                }
                            });
                    }
                    CentralView::Eve => {
                        // Vue Eve : Système en tête (T10 F1), même budget
                        // borné que les commandes — le chat épinglé en
                        // dessous garde sa hauteur garantie (T04).
                        let cpu_hist = self.cpu_history.values();
                        let ram_hist = self.ram_history.values();
                        // T12 F3a : Système en tête puis panneau Eve,
                        // même budget borné (chat garanti T04).
                        let (_zone_rect, eve_action) = eve_zone(
                            ui,
                            self.system.as_ref(),
                            &cpu_hist,
                            &ram_hist,
                            now,
                            self.system_error.as_deref(),
                            self.eve_info.as_ref(),
                            self.eve_info_error.as_deref(),
                            &mut self.editors,
                            &mut self.eve_panel,
                            &self.eve_commands,
                            central_lh.cmds_max,
                        );
                        self.handle_eve_action(eve_action);
                    }
                }

                ui.add_space(SP_8);
                let typing_now = self
                    .eve_typing_until
                    .map(|until| until > Instant::now())
                    .unwrap_or(false);
                chat_header_row(ui, self.state.chat.len(), typing_now, self.chat_connected);
                if let Some(err) = &self.state.chat_error {
                    ui.colored_label(RED_TEXT, err);
                }
                // Clavier : Entrée envoie, Alt+Entrée / Ctrl+J / Maj+Entrée = nouvelle ligne.
                // (Le collage multiligne passe par les événements Paste d'egui, sans Entrée.)
                let mut want_send = false;
                if self.input_focused {
                    let newline = ctx.input_mut(|inp| {
                        inp.consume_key(egui::Modifiers::ALT, egui::Key::Enter)
                            || inp.consume_key(egui::Modifiers::CTRL, egui::Key::J)
                            || inp.consume_key(egui::Modifiers::SHIFT, egui::Key::Enter)
                    });
                    if newline {
                        insert_newline_at_cursor(ctx, self.input_id, &mut self.input);
                    } else if ctx
                        .input_mut(|inp| inp.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
                    {
                        want_send = true;
                    }
                }
                // T04 M3 : chat garanti (CHAT_MIN_H), saisie
                // toujours visible — les commandes ont cédé avant.
                let chat_max_h =
                    (ui.available_height() - theme::CHAT_INPUT_RESERVE_H).max(theme::CHAT_MIN_H);
                let (_chat_rect, mut resend_text, _empty_rect) =
                    chat_zone(ui, &self.state.chat, now, chat_max_h);
                ui.add_space(SP_8);
                let send_enabled = self.chat_connected && ui_logic::can_send(&self.input);
                let outcome = chat_input_row(
                    ui,
                    &mut self.input,
                    self.input_id,
                    self.input_focused,
                    send_enabled,
                );
                let response = outcome.response;
                self.input_focused = response.has_focus();
                if outcome.changed
                    && self.chat_connected
                    && ui_logic::can_send(&self.input)
                    && self
                        .last_typing_sent
                        .map(|t| t.elapsed() >= Duration::from_secs(2))
                        .unwrap_or(true)
                {
                    self.last_typing_sent = Some(Instant::now());
                    let _ = self.chat_tx.send(ChatCmd::Typing);
                }
                if outcome.want_send {
                    want_send = true;
                }
                if want_send && send_enabled {
                    let text = std::mem::take(&mut self.input);
                    self.send_chat_message(text);
                    response.request_focus();
                }
                // Hors connexion : want_send est ignoré, brouillon conservé.
                if let Some(text) = resend_text.take() {
                    if self.chat_connected {
                        self.state.chat.retain(|m| !(m.failed && m.text == text));
                        self.send_chat_message(text);
                    }
                }
            });
        focus_rescue(ctx, &mut self.prev_focused, self.input_id, self.toggle_id);
    }
}

/// Rangée de saisie du chat (appel production) : champ + bouton
/// Envoyer, bornée à la zone centrale visible. Un contenu
/// ScrollArea plus large que le viewport élargit le max_rect du
/// panneau central (donc `available_width`) au-delà du bord droit
/// réel ; le rect enfant explicite (clip moins les marges du
/// panneau) rétablit la largeur interne vraie pour la rangée.
fn chat_input_row(
    ui: &mut egui::Ui,
    input: &mut String,
    input_id: egui::Id,
    focused: bool,
    send_enabled: bool,
) -> ui_chat::InputOutcome {
    let inner_w = (ui.clip_rect().width() - 2.0 * CARD_PADDING).max(0.0);
    let rect =
        egui::Rect::from_min_size(ui.cursor().min, egui::vec2(inner_w, ui.available_height()));
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        ui.horizontal(|ui| ui_chat::input_row(ui, input, input_id, focused, send_enabled))
            .inner
    })
    .inner
}

/// Secours de focus générique (fix diag vague, S1 résiduel) : quand
/// l'élément focalisé disparaît d'une liste vivante sans transfert
/// de section (commandes, tâches), egui efface le focus en fin de
/// frame et l'anneau devient invisible. Si le focus a disparu sans
/// geste volontaire (Échap, clic, champ de saisie), il passe au
/// premier élément focalisable suivant — l'anneau reste visible et
/// la navigation Tab repart de là. Le transfert fin par section
/// (survivant le plus proche) est fait par `ui_agents::show`.
fn focus_rescue(
    ctx: &egui::Context,
    prev_focused: &mut Option<egui::Id>,
    chat_input_id: egui::Id,
    fallback_id: egui::Id,
) {
    let focused_now = ctx.memory(|m| m.focused());
    if focused_now.is_none() {
        if let Some(lost) = *prev_focused {
            let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));
            let clicked = ctx.input(|i| i.pointer.any_click());
            if lost != chat_input_id && !escape && !clicked && fallback_id != egui::Id::NULL {
                // egui 0.32 n'expose pas de navigation de focus
                // programmatique : le secours vise le premier
                // focalisable connu (bouton exécuteur).
                ctx.memory_mut(|m| m.request_focus(fallback_id));
            }
        }
    }
    *prev_focused = focused_now;
}

/// Insère un saut de ligne à la position du curseur du champ de saisie.
fn insert_newline_at_cursor(ctx: &egui::Context, id: egui::Id, input: &mut String) {
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let char_idx = state
        .cursor
        .char_range()
        .map(|r| r.primary.index)
        .unwrap_or_else(|| input.chars().count());
    let byte_idx = input
        .char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(input.len());
    input.insert(byte_idx, '\n');
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(
            egui::text::CCursor::new(char_idx + 1),
        )));
    state.store(ctx, id);
}

/// Lit le réglage Windows « animations » (T05 M5) : `true` si
/// l'utilisateur a désactivé les animations (reduced-motion).
/// FFI directe `SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION =
/// 0x1042)`, aucun crate ajouté ; lecture seule, jamais d'écriture.
/// Hors Windows ou si l'appel échoue : `false` (animations supposées
/// actives, comportement v4).
fn windows_reduced_motion() -> bool {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" {
            fn SystemParametersInfoW(
                ui_action: u32,
                ui_param: u32,
                pv_param: *mut core::ffi::c_void,
                f_win_ini: u32,
            ) -> i32;
        }
        const SPI_GETCLIENTAREAANIMATION: u32 = 0x1042;
        let mut enabled: i32 = 1;
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                &mut enabled as *mut i32 as *mut core::ffi::c_void,
                0,
            )
        };
        ok != 0 && enabled == 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Applique la durée de transition egui selon reduced-motion :
/// 0 (instantané) si activé, 180 ms sinon.
fn apply_animation_time(ctx: &egui::Context, reduced_motion: bool) {
    let mut style = (*ctx.style()).clone();
    style.animation_time = ui_logic::animation_time(reduced_motion);
    ctx.set_style(style);
}

/// Taille de fenêtre initiale. En build dev uniquement,
/// `EVE_CONSOLE_WINDOW=820x520` lance l'instance à la taille
/// minimale (preuves T10 sans redimensionnement manuel) ; en
/// release, défaut taille v4, aucune lecture d'environnement.
fn initial_window_size() -> [f32; 2] {
    #[cfg(debug_assertions)]
    {
        parse_window_size(std::env::var("EVE_CONSOLE_WINDOW").ok().as_deref())
    }
    #[cfg(not(debug_assertions))]
    {
        [theme::WIN_W, theme::WIN_H]
    }
}

#[cfg(debug_assertions)]
fn parse_window_size(raw: Option<&str>) -> [f32; 2] {
    if let Some(spec) = raw {
        if let Some((w, h)) = spec.split_once('x') {
            if let (Ok(w), Ok(h)) = (w.trim().parse::<f32>(), h.trim().parse::<f32>()) {
                if w >= theme::WIN_MIN_W && h >= theme::WIN_MIN_H {
                    return [w, h];
                }
            }
        }
    }
    [theme::WIN_W, theme::WIN_H]
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(initial_window_size())
            .with_min_inner_size([theme::WIN_MIN_W, theme::WIN_MIN_H])
            .with_title("Eve Console"),
        ..Default::default()
    };
    eframe::run_native(
        "Eve Console",
        options,
        Box::new(|cc| {
            theme::apply_style(&cc.egui_ctx);
            Ok(Box::new(ConsoleApp::new(&cc.egui_ctx)))
        }),
    )
}

#[cfg(test)]
mod tests_t04 {
    use super::*;

    fn run_frame(size: egui::Vec2, mut build: impl FnMut(&egui::Context)) {
        let ctx = egui::Context::default();
        theme::apply_style(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        };
        // Deux frames : la première installe les états (panneaux, scrolls).
        let _ = ctx.run(input.clone(), |ctx| build(ctx));
        let _ = ctx.run(input, |ctx| build(ctx));
    }

    fn assert_close(a: f32, b: f32, what: &str) {
        assert!((a - b).abs() <= 0.5, "{what}: {a} vs {b}");
    }

    /// Barre supérieure de production (même frame, même
    /// `top_bar_render`) rendue à la largeur totale donnée.
    #[allow(clippy::too_many_arguments)]
    fn top_bar_at(
        width: f32,
        presence: &theme::Badge,
        chat_connected: bool,
        exec_status: &ExecStatus,
        from_api: bool,
        watcher_active: bool,
    ) -> TopBarOutcome {
        let mut got = None;
        run_frame(egui::vec2(width, 200.0), |ctx| {
            egui::TopBottomPanel::top("top")
                .frame(
                    egui::Frame::new()
                        .fill(PANEL)
                        .inner_margin(egui::Margin::symmetric(CARD_PADDING as i8, SP_8 as i8)),
                )
                .show(ctx, |ui| {
                    let (exec_kind, exec_label) = ui_logic::executor_parts(exec_status);
                    got = Some(top_bar_render(
                        ui,
                        presence,
                        chat_connected,
                        exec_kind,
                        &exec_label,
                        true,
                        from_api,
                        watcher_active,
                        0.5,
                        "05:38",
                    ));
                });
        });
        got.expect("barre supérieure rendue")
    }

    fn needed_w(
        presence: &theme::Badge,
        chat_connected: bool,
        exec_status: &ExecStatus,
        from_api: bool,
        watcher_active: bool,
    ) -> f32 {
        let mut needed = 0.0_f32;
        run_frame(egui::vec2(2400.0, 200.0), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let (_, exec_label) = ui_logic::executor_parts(exec_status);
                needed = top_bar_needed_w(
                    ui,
                    &presence.text,
                    chat_connected,
                    &exec_label,
                    from_api,
                    watcher_active,
                );
            });
        });
        needed
    }

    #[test]
    fn seuil_barre_superieure_exact() {
        // T04 M3 (correctif review) : au seuil exact, une rangée
        // sans intersection entre le bloc de gauche (libellés
        // conditionnels inclus) et Rafraîchir ; à seuil-1, deux
        // rangées. La frame de production retire 2*CARD_PADDING.
        let cases: [(theme::Badge, bool, ExecStatus, bool, bool); 2] = [
            (
                presence_badge(&ui_logic::PresenceKind::Online),
                true,
                ExecStatus::Ready,
                false,
                true,
            ),
            (
                presence_badge(&ui_logic::PresenceKind::Stale("il y a 59 min".to_string())),
                false,
                ExecStatus::HeldByOther,
                true,
                false,
            ),
        ];
        for (presence, connected, status, from_api, watcher) in &cases {
            let needed = needed_w(presence, *connected, status, *from_api, *watcher);
            let at = top_bar_at(
                needed + 2.0 * CARD_PADDING,
                presence,
                *connected,
                status,
                *from_api,
                *watcher,
            );
            assert!(at.one_line, "au seuil {needed}: deux rangées");
            assert!(
                at.refresh_rect.min.x >= at.left_end_x - 0.5,
                "au seuil: Rafraîchir {} chevauche la gauche {}",
                at.refresh_rect.min.x,
                at.left_end_x
            );
            assert!(
                at.refresh_rect.min.x - at.left_end_x <= 2.0,
                "au seuil: écart {} trop grand (seuil surestimé)",
                at.refresh_rect.min.x - at.left_end_x
            );
            assert!(
                !at.left.rect.intersects(at.refresh_rect),
                "au seuil: gauche {:?} et Rafraîchir {:?} se croisent",
                at.left.rect,
                at.refresh_rect
            );
            let below = top_bar_at(
                needed + 2.0 * CARD_PADDING - 1.0,
                presence,
                *connected,
                status,
                *from_api,
                *watcher,
            );
            assert!(!below.one_line, "à seuil-1: une rangée");
            assert!(
                below.refresh_rect.min.y > below.left.presence_rect.max.y,
                "à seuil-1: horloge {:?} pas sur la rangée 2",
                below.refresh_rect
            );
            assert!(
                below.refresh_rect.min.x >= below.left_end_x - 0.5,
                "à seuil-1: Rafraîchir {} chevauche la rangée 2 {}",
                below.refresh_rect.min.x,
                below.left_end_x
            );
            assert!(
                !below.left.rect.intersects(below.refresh_rect),
                "à seuil-1: chevauchement gauche/horloge"
            );
        }
    }

    #[test]
    fn slots_sans_decalage_bascules_reelles() {
        // T04 S3 : bascules réelles les plus larges (présence Stale,
        // chat en reconnexion, exécuteur détenu/pause) — les voisins
        // et l'horloge ne bougent pas, à 1240 en une rangée.
        let variants: [(theme::Badge, bool, ExecStatus); 4] = [
            (
                presence_badge(&ui_logic::PresenceKind::Online),
                true,
                ExecStatus::Ready,
            ),
            (
                presence_badge(&ui_logic::PresenceKind::Stale("il y a 59 min".to_string())),
                false,
                ExecStatus::HeldByOther,
            ),
            (
                presence_badge(&ui_logic::PresenceKind::NoData),
                false,
                ExecStatus::PausedEveRun,
            ),
            (
                presence_badge(&ui_logic::PresenceKind::Offline),
                true,
                ExecStatus::Disabled,
            ),
        ];
        let mut reference: Option<(f32, f32, f32, f32, f32)> = None;
        for (presence, connected, status) in &variants {
            let out = top_bar_at(1240.0, presence, *connected, status, false, true);
            assert!(out.one_line, "1240: deux rangées pour {:?}", presence.text);
            let xs = (
                out.left.chat_rect.min.x,
                out.left.exec_rect.min.x,
                out.left.toggle_rect.min.x,
                out.refresh_rect.min.x,
                out.clock_rect.min.x,
            );
            match reference {
                None => reference = Some(xs),
                Some(r) => {
                    assert_close(xs.0, r.0, "chat décalé");
                    assert_close(xs.1, r.1, "exécuteur décalé");
                    assert_close(xs.2, r.2, "bouton décalé");
                    assert_close(xs.3, r.3, "Rafraîchir décalé");
                    assert_close(xs.4, r.4, "horloge décalée");
                }
            }
        }
        // Les deux libellés dégradés (API locale + polling) ajoutent
        // 238 px : à 1240 la barre passe en deux rangées sans
        // chevauchement — le critère S3 « aucun voisin ne bouge »
        // prime sur la rangée unique, et les voisins de gauche
        // restent à leur place dans la rangée enroulée.
        let degraded = top_bar_at(
            1240.0,
            &presence_badge(&ui_logic::PresenceKind::Online),
            true,
            &ExecStatus::Ready,
            true,
            false,
        );
        assert!(!degraded.one_line, "1240 dégradé: une rangée");
        assert!(
            !degraded.left.rect.intersects(degraded.refresh_rect),
            "1240 dégradé: chevauchement"
        );
        // En mode deux rangées, les libellés dégradés ne déplacent
        // pas les voisins de leur rangée (comparaison à mode égal,
        // 1000 px : deux rangées avec et sans libellés).
        let plain_two = top_bar_at(
            1000.0,
            &presence_badge(&ui_logic::PresenceKind::Online),
            true,
            &ExecStatus::Ready,
            false,
            true,
        );
        let degraded_two = top_bar_at(
            1000.0,
            &presence_badge(&ui_logic::PresenceKind::Online),
            true,
            &ExecStatus::Ready,
            true,
            false,
        );
        assert!(!plain_two.one_line && !degraded_two.one_line);
        assert_close(
            degraded_two.left.chat_rect.min.x,
            plain_two.left.chat_rect.min.x,
            "chat décalé (dégradé)",
        );
        assert_close(
            degraded_two.left.exec_rect.min.x,
            plain_two.left.exec_rect.min.x,
            "exécuteur décalé (dégradé)",
        );
        assert_close(
            degraded_two.left.toggle_rect.min.x,
            plain_two.left.toggle_rect.min.x,
            "bouton décalé (dégradé)",
        );
    }

    #[test]
    fn en_tete_chat_sans_decalage() {
        // T04 S3 : compteur 9 -> 100 -> 999 et « Eve écrit… »
        // on/off ne déplacent ni l'indicateur ni la reconnexion.
        let variants: [(usize, bool, bool); 4] = [
            (9, false, false),
            (100, false, false),
            (999, true, false),
            (9, true, false),
        ];
        let mut typing_x: Option<f32> = None;
        let mut reconnect_x: Option<f32> = None;
        for (count, typing_now, connected) in variants {
            let mut got = (egui::Rect::NOTHING, egui::Rect::NOTHING, None);
            run_frame(egui::vec2(800.0, 200.0), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    got = chat_header_row(ui, count, typing_now, connected);
                });
            });
            match typing_x {
                None => typing_x = Some(got.1.min.x),
                Some(x) => assert_close(got.1.min.x, x, "indicateur décalé"),
            }
            let rx = got.2.expect("reconnexion rendue").min.x;
            match reconnect_x {
                None => reconnect_x = Some(rx),
                Some(x) => assert_close(rx, x, "reconnexion décalée"),
            }
        }
    }

    #[test]
    fn reserves_chrome_mesure() {
        // T04 M3 (correctif review) : chaque réserve couvre le
        // chrome réellement rendu par les widgets de production,
        // espacements verticaux inclus — le test échoue si une
        // réserve devient insuffisante.
        let mut input_h = 0.0_f32;
        let mut header_h = 0.0_f32;
        let mut error_h = 0.0_f32;
        let mut draft = String::from("brouillon");
        run_frame(egui::vec2(900.0, 600.0), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let header = ui
                    .scope(|ui| {
                        chat_header_row(ui, 100, true, true);
                    })
                    .response;
                header_h = header.rect.height();
                error_h = ui.colored_label(RED_TEXT, "erreur chat").rect.height();
                let input = ui
                    .scope(|ui| {
                        ui_chat::input_row(
                            ui,
                            &mut draft,
                            egui::Id::new("chat-input"),
                            false,
                            true,
                        );
                    })
                    .response;
                input_h = input.rect.height();
            });
        });
        // Sous le chat : item_spacing 8 + add_space SP_8 + saisie.
        assert!(
            theme::CHAT_INPUT_RESERVE_H >= input_h + 2.0 * SP_8,
            "saisie {input_h} + espacements > réserve {}",
            theme::CHAT_INPUT_RESERVE_H
        );
        // Entre commandes et chat : item_spacing 8 + add_space
        // SP_8 + en-tête + item_spacing 8.
        assert!(
            theme::CHAT_HEADER_RESERVE_H >= header_h + 3.0 * SP_8,
            "en-tête {header_h} + espacements > réserve {}",
            theme::CHAT_HEADER_RESERVE_H
        );
        // Ligne d'erreur : label + item_spacing qui la suit.
        assert!(
            theme::CHAT_ERROR_RESERVE_H >= error_h + SP_8,
            "erreur {error_h} + espacement > réserve {}",
            theme::CHAT_ERROR_RESERVE_H
        );
        // Entre agents et tâches : item_spacing 8 + add_space
        // SP_16 + en-tête + item_spacing 8.
        assert!(
            theme::TASKS_CHROME_H >= header_h + SP_16 + 2.0 * SP_8,
            "en-tête tâches {header_h} + espacements > chrome {}",
            theme::TASKS_CHROME_H
        );
    }

    struct LayoutCapture {
        panel_w: f32,
        chat_rect: egui::Rect,
        input_rect: egui::Rect,
        button_rect: egui::Rect,
        tasks_rect: egui::Rect,
        cmds_rect: egui::Rect,
        error_rect: Option<egui::Rect>,
        one_line: bool,
        refresh_rect: egui::Rect,
        toggle_rect: egui::Rect,
        lh_cmds_max: f32,
        lh_chat_h: f32,
    }

    /// Composition 820 px fidèle à la production : mêmes frames et
    /// marges, même `top_bar_render`, mêmes réserves, vraie rangée
    /// de saisie `ui_chat::input_row`, état d'erreur chat optionnel.
    fn run_layout_820(height: f32, chat_error: bool) -> LayoutCapture {
        let mut cap = LayoutCapture {
            panel_w: 0.0,
            chat_rect: egui::Rect::NOTHING,
            input_rect: egui::Rect::NOTHING,
            button_rect: egui::Rect::NOTHING,
            tasks_rect: egui::Rect::NOTHING,
            cmds_rect: egui::Rect::NOTHING,
            error_rect: None,
            one_line: false,
            refresh_rect: egui::Rect::NOTHING,
            toggle_rect: egui::Rect::NOTHING,
            lh_cmds_max: 0.0,
            lh_chat_h: 0.0,
        };
        let mut draft = String::from("brouillon de test");
        run_frame(egui::vec2(820.0, height), |ctx| {
            egui::TopBottomPanel::top("top")
                .frame(
                    egui::Frame::new()
                        .fill(PANEL)
                        .inner_margin(egui::Margin::symmetric(CARD_PADDING as i8, SP_8 as i8)),
                )
                .show(ctx, |ui| {
                    let out = top_bar_render(
                        ui,
                        &presence_badge(&ui_logic::PresenceKind::Online),
                        true,
                        ui_logic::ExecKind::Ready,
                        "Exécuteur actif",
                        true,
                        false,
                        true,
                        0.5,
                        "05:38",
                    );
                    cap.one_line = out.one_line;
                    cap.refresh_rect = out.refresh_rect;
                    cap.toggle_rect = out.left.toggle_rect;
                });
            let side = egui::SidePanel::left("left")
                .resizable(true)
                .width_range(theme::PANEL_MIN_W..=theme::PANEL_MAX_W)
                .default_width(theme::PANEL_DEFAULT_W)
                .frame(
                    egui::Frame::new()
                        .fill(BG)
                        .inner_margin(egui::Margin::same(CARD_PADDING as i8)),
                )
                .show(ctx, |ui| {
                    section_header(ui, "Sous-agents", "1 en cours · 3 au total");
                    let budget = ui.available_height() - theme::TASKS_CHROME_H;
                    let lh = ui_logic::layout_heights(budget);
                    egui::ScrollArea::vertical()
                        .id_salt("agents")
                        .scroll_bar_visibility(
                            egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                        )
                        .max_height(lh.agents_max)
                        .show(ui, |ui| {
                            for i in 0..20 {
                                ui.label(format!("agent {i}"));
                            }
                        });
                    ui.add_space(SP_16);
                    section_header(ui, "Tâches", "3 à faire · 5 au total");
                    let out = egui::ScrollArea::vertical()
                        .id_salt("tasks")
                        .show(ui, |ui| {
                            for i in 0..10 {
                                ui.label(format!("tâche {i}"));
                            }
                        });
                    cap.tasks_rect = out.inner_rect;
                });
            cap.panel_w = side.response.rect.width();
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(BG)
                        .inner_margin(egui::Margin::same(CARD_PADDING as i8)),
                )
                .show(ctx, |ui| {
                    section_header(ui, "Commandes Eve Run", "10 commandes · 1 échec");
                    let chat_error_h = if chat_error {
                        theme::CHAT_ERROR_RESERVE_H
                    } else {
                        0.0
                    };
                    let budget = ui.available_height()
                        - theme::CHAT_HEADER_RESERVE_H
                        - theme::CHAT_INPUT_RESERVE_H
                        - chat_error_h;
                    let lh = ui_logic::layout_heights(budget);
                    cap.lh_cmds_max = lh.cmds_max;
                    cap.lh_chat_h = lh.chat_h;
                    let out = egui::ScrollArea::vertical()
                        .id_salt("commands")
                        .scroll_bar_visibility(
                            egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                        )
                        .min_scrolled_height(theme::CMDS_FLOOR_H)
                        .max_height(lh.cmds_max)
                        .show(ui, |ui| {
                            for i in 0..20 {
                                ui.label(format!("commande {i} sortie ligne"));
                            }
                        });
                    cap.cmds_rect = out.inner_rect;
                    ui.add_space(SP_8);
                    chat_header_row(ui, 100, true, true);
                    if chat_error {
                        cap.error_rect =
                            Some(ui.colored_label(RED_TEXT, "erreur chat de test").rect);
                    }
                    let out = egui::ScrollArea::vertical()
                        .id_salt("chat")
                        .scroll_bar_visibility(
                            egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                        )
                        .stick_to_bottom(true)
                        .max_height(
                            (ui.available_height() - theme::CHAT_INPUT_RESERVE_H)
                                .max(theme::CHAT_MIN_H),
                        )
                        .show(ui, |ui| {
                            for i in 0..20 {
                                ui.label(format!("message {i}"));
                                ui.add_space(SP_8);
                            }
                        });
                    cap.chat_rect = out.inner_rect;
                    ui.add_space(SP_8);
                    let send_enabled = ui_logic::can_send(&draft);
                    let outcome = chat_input_row(
                        ui,
                        &mut draft,
                        egui::Id::new("chat-input"),
                        false,
                        send_enabled,
                    );
                    cap.button_rect = outcome.button_rect;
                    let frame_rect = outcome.response.rect.expand2(egui::vec2(13.0, 9.0));
                    cap.input_rect = frame_rect.union(outcome.button_rect);
                });
        });
        cap
    }

    #[test]
    fn fenetre_reduite_820x520_layout() {
        // T04 M3 : à 820x520, panneau borné, chat >= CHAT_MIN_H,
        // saisie de production entièrement à l'écran, tâches >=
        // TASKS_MIN_H, aucun chevauchement barre supérieure.
        let cap = run_layout_820(520.0, false);
        assert!(
            (theme::PANEL_MIN_W..=theme::PANEL_MAX_W).contains(&cap.panel_w),
            "panneau = {}",
            cap.panel_w
        );
        assert!(!cap.one_line, "820: barre supérieure en une rangée");
        assert!(
            cap.chat_rect.height() >= theme::CHAT_MIN_H,
            "chat = {}",
            cap.chat_rect.height()
        );
        assert!(
            cap.input_rect.max.y <= 520.0 && cap.input_rect.min.y >= 0.0,
            "saisie hors écran: {:?}",
            cap.input_rect
        );
        assert!(
            cap.input_rect.max.x <= 820.0,
            "saisie déborde: {:?}",
            cap.input_rect
        );
        assert!(
            cap.button_rect.max.x <= 820.0 - CARD_PADDING + 0.5,
            "bouton Envoyer deborde: {:?}",
            cap.button_rect
        );
        assert!(
            cap.button_rect.min.x >= cap.panel_w + CARD_PADDING - 0.5,
            "bouton Envoyer hors zone: {:?}",
            cap.button_rect
        );
        assert!(
            cap.button_rect.height() >= 24.0 && cap.button_rect.width() >= 24.0,
            "cible bouton Envoyer trop petite: {:?}",
            cap.button_rect
        );
        assert!(
            cap.tasks_rect.height() >= theme::TASKS_MIN_H,
            "tâches = {}",
            cap.tasks_rect.height()
        );
        assert!(
            cap.cmds_rect.height() >= theme::CMDS_FLOOR_H,
            "commandes = {}",
            cap.cmds_rect.height()
        );
        assert!(
            cap.chat_rect.max.y <= cap.input_rect.min.y,
            "chat/saisie chevauchent"
        );
        assert!(
            !cap.toggle_rect.intersects(cap.refresh_rect),
            "bouton/horloge chevauchent: {:?} vs {:?}",
            cap.toggle_rect,
            cap.refresh_rect
        );
        assert!(
            cap.refresh_rect.max.x <= 820.0 && cap.toggle_rect.max.x <= 820.0,
            "barre supérieure déborde"
        );
    }

    struct EveLayoutCapture {
        panel_w: f32,
        clip_right: f32,
        avail_after_segmented: f32,
        avail_after_header: f32,
        avail_after_system: f32,
        avail_after_chat_header: f32,
        system_rect: egui::Rect,
        chat_rect: egui::Rect,
        input_rect: egui::Rect,
        send_rect: egui::Rect,
        send_text_rect: egui::Rect,
        reconnect_rect: Option<egui::Rect>,
        lh_cmds_max: f32,
    }

    /// Composition 820x520 vue Eve fidèle à la production : mêmes
    /// frames, `view_segmented` et `eve_system_zone` de production,
    /// fixture système réaliste (ligne hôte longue, pression RAM),
    /// bulles de production, vraie rangée de saisie. Chat déconnecté
    /// (libellé reconnexion visible, comme la capture fautive).
    fn run_layout_eve_820(chat_connected: bool) -> EveLayoutCapture {
        let sys = parse_eve_system(
            r#"{"schema":1,"generated_at":"2026-12-21T09:39:34+00:00","host":{"hostname":"htch-runtime","os":"Linux 6.8.0-101-generic","uptime_s":5097,"processes":214},"cpu":{"cores":2,"global_pct":42.0,"per_core_pct":[50.0,null],"load1":0.78,"load5":0.78,"load15":0.55},"memory":{"mem_total_kb":8189768,"balloon_kb":5688380,"mem_available_kb":781972,"mem_used_effective_pct":68.7385,"total_effective_kb":2501388,"used_effective_kb":1719416,"swap_total_kb":1048572,"swap_free_kb":566468,"swap_used_pct":45.98,"zswapped_kb":383484,"psi_memory_some_avg60":12.5,"psi_cpu_some_avg60":3.2,"ram_pressure_alert":true},"disks":[{"mount":"/","total_bytes":8053063680,"used_bytes":650268672,"free_bytes":7402795008},{"mount":"/mnt/donnees","total_bytes":21474836480,"used_bytes":10737418240,"free_bytes":10737418240}],"gpu":null}"#,
        )
        .expect("fixture systeme");
        let now = sys.generated_at.unwrap().with_timezone(&Utc) + chrono::Duration::seconds(5);
        let mk = |from_eve: bool, text: &str| ChatMsg {
            id: "m".into(),
            from_eve,
            ts: None,
            text: text.into(),
            pending: false,
            failed: false,
        };
        let msgs = vec![
            mk(true, "Voici le point sur le chantier en cours, avec le detail des verifications deja passees."),
            mk(false, "Parfait, continue sur la meme lancee et tiens-moi au courant des que la vague est terminee."),
            mk(true, "Bien recu, je poursuis et je reviens avec les preuves des que tout est vert."),
            mk(false, "Top, merci. Pense aussi a verifier la capture en fenetre reduite avant de conclure."),
            mk(true, "C'est note, la verification en 820x520 fait partie de la porte de sortie du ticket."),
            mk(false, "Super, on fait comme ca alors, a tout a l'heure pour le compte rendu complet."),
        ];
        let mut cap = EveLayoutCapture {
            panel_w: 0.0,
            clip_right: 0.0,
            avail_after_segmented: 0.0,
            avail_after_header: 0.0,
            avail_after_system: 0.0,
            avail_after_chat_header: 0.0,
            system_rect: egui::Rect::NOTHING,
            chat_rect: egui::Rect::NOTHING,
            input_rect: egui::Rect::NOTHING,
            send_rect: egui::Rect::NOTHING,
            send_text_rect: egui::Rect::NOTHING,
            reconnect_rect: None,
            lh_cmds_max: 0.0,
        };
        let mut view = CentralView::Eve;
        let mut draft = String::from("brouillon de test");
        let ctx = egui::Context::default();
        theme::apply_style(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(820.0, 520.0),
            )),
            ..Default::default()
        };
        let mut shapes = Vec::new();
        // Quatre frames : le cliquet de largeur ScrollArea (contenu
        // large -> max_rect) se stabilise d'une frame a l'autre.
        for _ in 0..4 {
            let out = ctx.run(input.clone(), |ctx| {
                egui::TopBottomPanel::top("top")
                    .frame(
                        egui::Frame::new()
                            .fill(PANEL)
                            .inner_margin(egui::Margin::symmetric(CARD_PADDING as i8, SP_8 as i8)),
                    )
                    .show(ctx, |ui| {
                        top_bar_render(
                            ui,
                            &presence_badge(&ui_logic::PresenceKind::Online),
                            false,
                            ui_logic::ExecKind::Ready,
                            "Exécuteur actif",
                            true,
                            false,
                            true,
                            0.5,
                            "05:38",
                        );
                    });
                let side = egui::SidePanel::left("left")
                    .resizable(true)
                    .width_range(theme::PANEL_MIN_W..=theme::PANEL_MAX_W)
                    .default_width(theme::PANEL_DEFAULT_W)
                    .frame(
                        egui::Frame::new()
                            .fill(BG)
                            .inner_margin(egui::Margin::same(CARD_PADDING as i8)),
                    )
                    .show(ctx, |ui| {
                        section_header(ui, "Sous-agents", "1 en cours · 3 au total");
                        let budget = ui.available_height() - theme::TASKS_CHROME_H;
                        let lh = ui_logic::layout_heights(budget);
                        egui::ScrollArea::vertical()
                            .id_salt("agents")
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                            )
                            .max_height(lh.agents_max)
                            .show(ui, |ui| {
                                // Fidélité production : les cartes
                                // agents contiennent des barres pleine
                                // largeur — sans elles le panneau se
                                // réduirait à 320 et le test ne
                                // prouverait rien à panneau 450.
                                ui.allocate_exact_size(
                                    egui::vec2(ui.available_width(), 4.0),
                                    egui::Sense::hover(),
                                );
                                for i in 0..20 {
                                    ui.label(format!("agent {i}"));
                                }
                            });
                        ui.add_space(SP_16);
                        section_header(ui, "Tâches", "3 à faire · 5 au total");
                        egui::ScrollArea::vertical()
                            .id_salt("tasks")
                            .show(ui, |ui| {
                                for i in 0..10 {
                                    ui.label(format!("tâche {i}"));
                                }
                            });
                    });
                cap.panel_w = side.response.rect.width();
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::new()
                            .fill(BG)
                            .inner_margin(egui::Margin::same(CARD_PADDING as i8)),
                    )
                    .show(ctx, |ui| {
                        cap.clip_right = ui.clip_rect().max.x;
                        // Miroir production : densité Eve resserrée.
                        ui.spacing_mut().item_spacing.y = SP_4;
                        view_segmented(ui, &mut view, 3);
                        cap.avail_after_segmented = ui.available_width();
                        ui.add_space(SP_8);
                        section_header(
                            ui,
                            "Système Eve",
                            &ui_system::freshness_counter(Some(&sys), now),
                        );
                        cap.avail_after_header = ui.available_width();
                        let budget = ui.available_height()
                            - theme::CHAT_HEADER_RESERVE_H
                            - theme::CHAT_INPUT_RESERVE_H;
                        let lh = ui_logic::layout_heights(budget);
                        cap.lh_cmds_max = lh.cmds_max;
                        cap.system_rect = eve_system_zone(
                            ui,
                            Some(&sys),
                            &[10.0, 42.0],
                            &[60.0, 68.7],
                            now,
                            None,
                            lh.cmds_max,
                        );
                        cap.avail_after_system = ui.available_width();
                        ui.add_space(SP_8);
                        let (_, _, reconnect) =
                            chat_header_row(ui, msgs.len(), true, chat_connected);
                        cap.reconnect_rect = reconnect;
                        cap.avail_after_chat_header = ui.available_width();
                        let out = egui::ScrollArea::vertical()
                            .id_salt("chat")
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                            )
                            .stick_to_bottom(true)
                            .max_height(
                                (ui.available_height() - theme::CHAT_INPUT_RESERVE_H)
                                    .max(theme::CHAT_MIN_H),
                            )
                            .show(ui, |ui| {
                                for msg in &msgs {
                                    ui_chat::bubble(ui, msg, now);
                                    ui.add_space(SP_8);
                                }
                            });
                        cap.chat_rect = out.inner_rect;
                        ui.add_space(SP_8);
                        let send_enabled = ui_logic::can_send(&draft);
                        // Alignement superviseur (merge T10) : la
                        // production appelle chat_input_row (saisie
                        // bornee fix-diag) ; le test miroir aussi.
                        let outcome = chat_input_row(
                            ui,
                            &mut draft,
                            egui::Id::new("chat-input"),
                            false,
                            send_enabled,
                        );
                        cap.input_rect = outcome
                            .response
                            .rect
                            .union(outcome.button_rect)
                            .expand2(egui::vec2(13.0, 9.0));
                    });
            });
            shapes = out.shapes;
        }
        // Bouton Envoyer : texte + fond (rect contenant le texte).
        for cs in &shapes {
            if let egui::Shape::Text(txt) = &cs.shape {
                if txt.galley.text() == "Envoyer" {
                    cap.send_text_rect = egui::Rect::from_min_size(txt.pos, txt.galley.size());
                }
            }
        }
        let mut best: Option<egui::Rect> = None;
        for cs in &shapes {
            if let egui::Shape::Rect(r) = &cs.shape {
                let rect = r.rect;
                if rect.contains(cap.send_text_rect.center())
                    && rect.height() >= 20.0
                    && rect.width() >= cap.send_text_rect.width()
                    && best.map(|b| rect.area() < b.area()).unwrap_or(true)
                {
                    best = Some(rect);
                }
            }
        }
        cap.send_rect = best.expect("fond du bouton Envoyer introuvable");
        cap
    }

    #[test]
    fn fenetre_reduite_820x520_vue_eve_layout() {
        // T10 (fix 820) : en vue Eve a 820x520, le contenu Systeme
        // ne doit pas elargir la colonne centrale : saisie et
        // bouton Envoyer entiers, chat >= CHAT_MIN_H, zone systeme
        // au plancher T04 defilante.
        let cap = run_layout_eve_820(false);
        eprintln!(
            "EVE820 panel={} clip_right={} avail seg={} head={} sys={} chathead={} system={:?} chat={:?} input={:?} send={:?} send_text={:?} cmds_max={}",
            cap.panel_w,
            cap.clip_right,
            cap.avail_after_segmented,
            cap.avail_after_header,
            cap.avail_after_system,
            cap.avail_after_chat_header,
            cap.system_rect,
            cap.chat_rect,
            cap.input_rect,
            cap.send_rect,
            cap.send_text_rect,
            cap.lh_cmds_max
        );
        assert!(
            cap.avail_after_system <= cap.avail_after_header + 0.5,
            "contenu Systeme elargit la colonne: avant={} apres={}",
            cap.avail_after_header,
            cap.avail_after_system
        );
        assert!(
            cap.system_rect.max.x <= cap.clip_right + 0.5,
            "zone systeme deborde: {:?} clip={}",
            cap.system_rect,
            cap.clip_right
        );
        assert!(
            cap.system_rect.height() >= theme::CMDS_FLOOR_H - 0.5,
            "zone systeme sous le plancher: {:?}",
            cap.system_rect
        );
        assert!(
            cap.chat_rect.height() >= theme::CHAT_MIN_H,
            "chat = {}",
            cap.chat_rect.height()
        );
        assert!(
            cap.chat_rect.max.x <= cap.clip_right + 0.5,
            "chat deborde: {:?} clip={}",
            cap.chat_rect,
            cap.clip_right
        );
        assert!(
            cap.input_rect.max.x <= 820.0,
            "saisie deborde: {:?}",
            cap.input_rect
        );
        assert!(
            cap.input_rect.max.y <= 520.0 - CARD_PADDING + 0.5 && cap.input_rect.min.y >= 0.0,
            "saisie hors ecran vertical: {:?}",
            cap.input_rect
        );
        assert!(
            cap.send_rect.max.x <= 820.0 - CARD_PADDING + 0.5,
            "bouton Envoyer tronque: {:?}",
            cap.send_rect
        );
        assert!(
            cap.send_rect.height() >= 24.0,
            "cible Envoyer = {}",
            cap.send_rect.height()
        );
        assert!(
            cap.chat_rect.max.y <= cap.input_rect.min.y,
            "chat/saisie chevauchent"
        );
        assert!(
            (cap.panel_w - theme::PANEL_DEFAULT_W).abs() <= 0.5,
            "panneau ecrase par le contenu central: {}",
            cap.panel_w
        );
        assert!(
            cap.avail_after_chat_header <= cap.avail_after_system + 0.5,
            "en-tete chat elargit la colonne: avant={} apres={}",
            cap.avail_after_system,
            cap.avail_after_chat_header
        );
        let reconnect = cap.reconnect_rect.expect("libelle reconnexion rendu");
        assert!(
            reconnect.max.x <= cap.clip_right + 0.5,
            "libelle reconnexion deborde: {:?} clip={}",
            reconnect,
            cap.clip_right
        );
        // Meme composition, chat connecte : saisie entiere aussi.
        let cap = run_layout_eve_820(true);
        assert!(
            cap.input_rect.max.x <= 820.0 && cap.input_rect.max.y <= 520.0 - CARD_PADDING + 0.5,
            "saisie connectee hors ecran: {:?}",
            cap.input_rect
        );
        assert!(
            cap.send_rect.max.x <= 820.0 - CARD_PADDING + 0.5 && cap.send_rect.height() >= 24.0,
            "bouton connecte tronque: {:?}",
            cap.send_rect
        );
        assert!(
            cap.chat_rect.height() >= theme::CHAT_MIN_H,
            "chat connecte = {}",
            cap.chat_rect.height()
        );
    }

    #[test]
    fn bouton_envoyer_visible_820_contenu_large() {
        // Round 2 (review Spec) : un contenu commandes plus large que
        // le viewport (meta carte longue) elargit le max_rect du
        // panneau central via le ScrollArea ; la saisie ne doit pas
        // etre calculee sur cette largeur gonflee : le bouton Envoyer
        // reste entierement dans la zone centrale visible aux
        // largeurs reelles 228/286/338/450.
        fn bouton_rect(out: &egui::FullOutput) -> Option<egui::Rect> {
            let mut r: Option<egui::Rect> = None;
            for cs in &out.shapes {
                if let egui::Shape::Rect(rs) = &cs.shape {
                    if rs.fill == crate::theme::ACCENT {
                        r = Some(match r {
                            None => rs.rect,
                            Some(p) => p.union(rs.rect),
                        });
                    }
                }
            }
            r
        }
        let now_utc = Utc::now();
        let ts_utc = now_utc - chrono::Duration::seconds(3540);
        let ts = ts_utc.fixed_offset();
        let notes = vec![
            (
                "Commande 1797847491234567890 terminee avec succes".to_string(),
                ts,
            ),
            (
                "Commande 1797847361234567890 terminee avec succes".to_string(),
                ts,
            ),
        ];
        let frame = FrameInfo {
            now: now_utc,
            pulse: 0.85,
            time: 1.0,
            reduced_motion: false,
        };
        let commands = vec![crate::data::CommandRun {
            id: "1797847491234567890".to_string(),
            ts: Some(ts),
            cmd: "cargo test --workspace --all-features avec un argument tres long de demonstration pour depasser la largeur disponible".to_string(),
            state: CmdState::Success,
            excerpt: "sortie de demonstration avec une ligne suffisamment longue pour tester le retour a la ligne dans la carte".to_string(),
            meta: None,
        }];
        let msgs = vec![
            crate::data::ChatMsg { id: "m1".to_string(), from_eve: true, text: "Message de demonstration assez long pour remplir une bulle de chat sur plusieurs lignes dans le panneau central de la fenetre reduite".to_string(), ts: Some(ts), pending: false, failed: false },
            crate::data::ChatMsg { id: "m2".to_string(), from_eve: false, text: "Reponse courte".to_string(), ts: Some(ts), pending: false, failed: false },
        ];
        for (window_w, side_w, inner_w) in [
            (820.0_f32, 560.0_f32, 228.0_f32),
            (820.0, 502.0, 286.0),
            (820.0, 450.0, 338.0),
            (932.0, 450.0, 450.0),
        ] {
            let ctx = egui::Context::default();
            theme::apply_style(&ctx);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(window_w, 520.0),
                )),
                ..Default::default()
            };
            let mut cmd_ui = ui_commands::CmdUiState::default();
            let mut mtimes = std::collections::HashMap::new();
            mtimes.insert(
                "1797847491234567890".to_string(),
                ts_utc + chrono::Duration::seconds(3539),
            );
            let mut draft = String::from("brouillon");
            let mut cmds_content_w = 0.0_f32;
            let mut te = egui::Rect::NOTHING;
            let mut out_last = None;
            for _ in 0..4 {
                let out = ctx.run(input.clone(), |ctx| {
                    egui::SidePanel::left("left")
                        .exact_width(side_w)
                        .frame(
                            egui::Frame::new()
                                .fill(BG)
                                .inner_margin(egui::Margin::same(CARD_PADDING as i8)),
                        )
                        .show(ctx, |ui| {
                            ui.label("agents");
                        });
                    egui::CentralPanel::default()
                        .frame(
                            egui::Frame::new()
                                .fill(BG)
                                .inner_margin(egui::Margin::same(CARD_PADDING as i8)),
                        )
                        .show(ctx, |ui| {
                            section_header(
                                ui,
                                "Commandes Eve Run",
                                "10 commandes \u{00b7} 1 \u{00e9}chec",
                            );
                            let out = egui::ScrollArea::vertical()
                                .id_salt("commands")
                                .scroll_bar_visibility(
                                    egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                                )
                                .min_scrolled_height(theme::CMDS_FLOOR_H)
                                .max_height(120.0)
                                .show(ui, |ui| {
                                    commands_scroll_head(
                                        ui,
                                        &ExecStatus::Ready,
                                        &notes,
                                        0,
                                        &[],
                                        0.85,
                                    );
                                    ui_commands::show(
                                        ui,
                                        &commands,
                                        None,
                                        &ExecStatus::Ready,
                                        &frame,
                                        &mtimes,
                                        &mut cmd_ui,
                                    );
                                });
                            cmds_content_w = out.content_size.x;
                            ui.add_space(SP_8);
                            chat_header_row(ui, 100, true, true);
                            egui::ScrollArea::vertical()
                                .id_salt("chat")
                                .scroll_bar_visibility(
                                    egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                                )
                                .stick_to_bottom(true)
                                .max_height(160.0)
                                .show(ui, |ui| {
                                    for m in &msgs {
                                        ui_chat::bubble(ui, m, now_utc);
                                        ui.add_space(SP_8);
                                    }
                                });
                            ui.add_space(SP_8);
                            let outcome = chat_input_row(
                                ui,
                                &mut draft,
                                egui::Id::new("chat-input"),
                                false,
                                true,
                            );
                            te = outcome.response.rect;
                        });
                });
                out_last = Some(out);
            }
            let out = out_last.unwrap();
            // Precondition (228/286/338) : le contenu commandes depasse
            // le viewport du defilement (largeur interne moins la
            // barre de defilement) â€” c'est lui qui gonfle le
            // max_rect parent. A 450 le contenu tient dans le
            // viewport : largeur de non-regression.
            if inner_w < 450.0 {
                assert!(
                    cmds_content_w > inner_w - theme::SCROLL_BAR_W - 0.5,
                    "largeur {inner_w} : precondition absente, contenu commandes {cmds_content_w} ne gonfle pas"
                );
            }
            let bord_droit = window_w - CARD_PADDING;
            let bord_gauche = side_w + CARD_PADDING;
            let btn = bouton_rect(&out).expect("bouton Envoyer peint");
            assert!(
                btn.max.x <= bord_droit + 0.5,
                "largeur {inner_w} : bouton Envoyer depasse le bord droit {bord_droit} : {btn:?}"
            );
            assert!(
                btn.min.x >= bord_gauche - 0.5,
                "largeur {inner_w} : bouton Envoyer hors zone a gauche : {btn:?}"
            );
            assert!(
                btn.height() >= 24.0,
                "largeur {inner_w} : cible bouton hauteur {}",
                btn.height()
            );
            assert!(
                btn.width() >= 24.0,
                "largeur {inner_w} : cible bouton largeur {}",
                btn.width()
            );
            assert!(
                te.max.x <= btn.min.x + 0.5,
                "largeur {inner_w} : champ {te:?} chevauche le bouton {btn:?}"
            );
            assert!(
                te.max.x + 13.0 <= bord_droit + 0.5,
                "largeur {inner_w} : cadre de saisie depasse le bord droit : champ {te:?}"
            );
        }
    }

    #[test]
    fn fenetre_820_erreur_chat_coin_documente() {
        // T04 M3 : avec une erreur chat à 820x520, le budget passe
        // sous 208 (plancher commandes 48 + chat 160) : le chat
        // garde son minimum et les commandes leur plancher, la
        // saisie reste au moins partiellement visible — coin
        // transitoire documenté dans `layout_heights`. Dès que la
        // hauteur le permet (640), la saisie est entière.
        let cap = run_layout_820(520.0, true);
        assert_eq!(cap.lh_chat_h, theme::CHAT_MIN_H);
        assert_eq!(cap.lh_cmds_max, theme::CMDS_FLOOR_H);
        assert!(
            cap.chat_rect.height() >= theme::CHAT_MIN_H,
            "chat erreur = {}",
            cap.chat_rect.height()
        );
        assert!(
            cap.cmds_rect.height() >= theme::CMDS_FLOOR_H,
            "commandes erreur = {}",
            cap.cmds_rect.height()
        );
        let error = cap.error_rect.expect("erreur rendue");
        assert!(
            error.max.y <= cap.chat_rect.min.y,
            "erreur/chat chevauchent"
        );
        assert!(
            cap.chat_rect.max.y <= cap.input_rect.min.y,
            "chat/saisie chevauchent"
        );
        assert!(
            cap.input_rect.min.y < 520.0,
            "saisie entièrement hors écran: {:?}",
            cap.input_rect
        );
        let tall = run_layout_820(640.0, true);
        assert!(
            tall.input_rect.max.y <= 640.0 - CARD_PADDING,
            "saisie 640 hors zone: {:?}",
            tall.input_rect
        );
        assert!(
            tall.chat_rect.height() >= theme::CHAT_MIN_H,
            "chat 640 = {}",
            tall.chat_rect.height()
        );
    }

    #[test]
    fn commandes_820_executeur_note_et_carte_dans_la_zone() {
        // Fix diag vague : aux largeurs centrales de 820 px (338 et
        // 286 panneau elargi), la ligne executeur, le detail de note
        // et la carte commande restent dans la zone (aucun texte
        // coupe au bord droit).
        for width in [338.0_f32, 286.0] {
            let ctx = egui::Context::default();
            theme::apply_style(&ctx);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width + 32.0, 520.0),
                )),
                ..Default::default()
            };
            let at = chrono::Local::now().fixed_offset();
            let notes = vec![("Commande 1797803933460123456789 expiree".to_string(), at)];
            let invalid = vec![
                "ligne invalide tres longue de demonstration qui ne doit pas deborder".to_string(),
            ];
            let frame = FrameInfo {
                now: Utc::now(),
                pulse: 0.85,
                time: 1.0,
                reduced_motion: false,
            };
            let commands = vec![crate::data::CommandRun {
                id: "1797803933460123456789".to_string(),
                ts: Some(at),
                cmd: "cargo test --workspace --all-features avec un argument tres long de demonstration pour depasser la largeur".to_string(),
                state: CmdState::Failed(1),
                excerpt: "sortie de demonstration avec une ligne suffisamment longue pour tester le retour a la ligne dans la carte".to_string(),
                meta: None,
            }];
            let mut cmd_ui = ui_commands::CmdUiState::default();
            let mtimes = std::collections::HashMap::new();
            let mut head = CommandsHeadRects {
                executor: None,
                note_details: Vec::new(),
            };
            let mut cards_rect = egui::Rect::NOTHING;
            let mut texts: Vec<(String, egui::Rect)> = Vec::new();
            for _ in 0..3 {
                let out = ctx.run(input.clone(), |ctx| {
                    egui::CentralPanel::default()
                        .frame(
                            egui::Frame::new()
                                .fill(BG)
                                .inner_margin(egui::Margin::same(CARD_PADDING as i8)),
                        )
                        .show(ctx, |ui| {
                            section_header(
                                ui,
                                "Commandes Eve Run",
                                "10 commandes \u{00b7} 1 \u{00e9}chec",
                            );
                            egui::ScrollArea::vertical()
                                .id_salt("commands")
                                .scroll_bar_visibility(
                                    egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                                )
                                .min_scrolled_height(theme::CMDS_FLOOR_H)
                                .max_height(300.0)
                                .show(ui, |ui| {
                                    head = commands_scroll_head(
                                        ui,
                                        &ExecStatus::HeldByOther,
                                        &notes,
                                        1,
                                        &invalid,
                                        0.85,
                                    );
                                    let resp = ui.scope(|ui| {
                                        ui_commands::show(
                                            ui,
                                            &commands,
                                            None,
                                            &ExecStatus::HeldByOther,
                                            &frame,
                                            &mtimes,
                                            &mut cmd_ui,
                                        )
                                    });
                                    cards_rect = resp.response.rect;
                                });
                        });
                });
                texts = out
                    .shapes
                    .iter()
                    .filter_map(|cs| match &cs.shape {
                        egui::Shape::Text(ts) => Some((
                            ts.galley.text().to_owned(),
                            egui::Rect::from_min_size(ts.pos, ts.galley.size()),
                        )),
                        _ => None,
                    })
                    .collect();
            }
            let right = width + 16.0;
            let executor = head.executor.expect("ligne executeur rendue");
            assert!(
                executor.max.x <= right + 0.5,
                "largeur {width} : executeur deborde {:?}",
                executor
            );
            assert!(!head.note_details.is_empty(), "detail de note rendu");
            for detail in &head.note_details {
                assert!(
                    detail.max.x <= right + 0.5,
                    "largeur {width} : detail de note deborde {:?}",
                    detail
                );
            }
            assert!(
                cards_rect.max.x <= right + 0.5,
                "largeur {width} : carte commande deborde {:?}",
                cards_rect
            );
            for (t, r) in &texts {
                assert!(
                    r.max.x <= right + 0.5,
                    "largeur {width} : texte {t:?} deborde {:?}",
                    r
                );
            }
        }
    }

    #[test]
    fn focus_rescue_au_churn_sans_geste() {
        // Fix diag vague : un bouton focalise disparait (churn
        // commandes) sans Echap ni clic — le secours rend le focus
        // visible au lieu de le laisser perdu.
        let ctx = egui::Context::default();
        theme::apply_style(&ctx);
        let input_id = egui::Id::new("chat-input");
        let mut prev_focused: Option<egui::Id> = None;
        let mut deux_id = egui::Id::NULL;
        let mut un_id = egui::Id::NULL;
        let run = |ctx: &egui::Context,
                   time: f64,
                   avec_deux: bool,
                   escape: bool,
                   prev: &mut Option<egui::Id>,
                   deux: &mut egui::Id,
                   un_id_out: &mut egui::Id|
         -> Option<egui::Rect> {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(450.0, 300.0),
                )),
                time: Some(time),
                ..Default::default()
            };
            if escape {
                input.events = vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }];
            }
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let un = ui.button("Un");
                    *un_id_out = un.id;
                    focus_ring_for(ui, &un);
                    if avec_deux {
                        let d = ui.button("Deux");
                        *deux = d.id;
                        focus_ring_for(ui, &d);
                    }
                });
                focus_rescue(ctx, prev, input_id, *un_id_out);
            });
            ctx.data(|d| d.get_temp::<(f64, egui::Rect)>(egui::Id::new("eve_focus_within_rect")))
                .and_then(|(t, r)| if t == time { Some(r) } else { None })
        };
        let _ = run(
            &ctx,
            1.0,
            true,
            false,
            &mut prev_focused,
            &mut deux_id,
            &mut un_id,
        );
        ctx.memory_mut(|m| m.request_focus(deux_id));
        let ring = run(
            &ctx,
            2.0,
            true,
            false,
            &mut prev_focused,
            &mut deux_id,
            &mut un_id,
        );
        assert!(ring.is_some(), "anneau sur Deux avant churn");
        // Churn : Deux disparait. egui efface le focus en fin de
        // frame ; le secours agit a la frame suivante.
        let _ = run(
            &ctx,
            3.0,
            false,
            false,
            &mut prev_focused,
            &mut deux_id,
            &mut un_id,
        );
        let _ = run(
            &ctx,
            4.0,
            false,
            false,
            &mut prev_focused,
            &mut deux_id,
            &mut un_id,
        );
        let ring = run(
            &ctx,
            5.0,
            false,
            false,
            &mut prev_focused,
            &mut deux_id,
            &mut un_id,
        );
        assert!(ring.is_some(), "anneau doit revenir apres churn");
        assert!(
            ctx.memory(|m| m.focused()).is_some(),
            "focus doit etre restaure apres churn"
        );
        // Echap volontaire : aucun secours force.
        let ctx2 = egui::Context::default();
        theme::apply_style(&ctx2);
        let mut prev2: Option<egui::Id> = None;
        let mut deux2 = egui::Id::NULL;
        let mut un2 = egui::Id::NULL;
        let _ = run(&ctx2, 1.0, true, false, &mut prev2, &mut deux2, &mut un2);
        ctx2.memory_mut(|m| m.request_focus(deux2));
        let _ = run(&ctx2, 2.0, true, false, &mut prev2, &mut deux2, &mut un2);
        let _ = run(&ctx2, 3.0, true, true, &mut prev2, &mut deux2, &mut un2);
        let _ = run(&ctx2, 4.0, true, false, &mut prev2, &mut deux2, &mut un2);
        assert!(
            ctx2.memory(|m| m.focused()).is_none(),
            "Echap volontaire : le focus ne doit pas etre force"
        );
        // Clic volontaire : le focus perdu apres un clic ne doit pas
        // etre force au premier focalisable (garde clic, main.rs
        // focus_rescue).
        let ctx3 = egui::Context::default();
        theme::apply_style(&ctx3);
        let mut prev3: Option<egui::Id> = None;
        let mut deux3 = egui::Id::NULL;
        let mut un3 = egui::Id::NULL;
        let run_click = |ctx: &egui::Context,
                         time: f64,
                         avec_deux: bool,
                         events: Vec<egui::Event>,
                         prev: &mut Option<egui::Id>,
                         deux: &mut egui::Id,
                         un_id_out: &mut egui::Id| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(450.0, 300.0),
                )),
                time: Some(time),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let un = ui.button("Un");
                    *un_id_out = un.id;
                    focus_ring_for(ui, &un);
                    if avec_deux {
                        let d = ui.button("Deux");
                        *deux = d.id;
                        focus_ring_for(ui, &d);
                    }
                });
                focus_rescue(ctx, prev, input_id, *un_id_out);
            });
        };
        let pos = egui::pos2(400.0, 250.0);
        run_click(
            &ctx3,
            1.0,
            true,
            Vec::new(),
            &mut prev3,
            &mut deux3,
            &mut un3,
        );
        ctx3.memory_mut(|m| m.request_focus(deux3));
        run_click(
            &ctx3,
            2.0,
            true,
            Vec::new(),
            &mut prev3,
            &mut deux3,
            &mut un3,
        );
        // Churn + appui souris sur une zone vide, relache a la frame
        // du secours : le clic bloque le transfert force.
        run_click(
            &ctx3,
            3.0,
            false,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            &mut prev3,
            &mut deux3,
            &mut un3,
        );
        run_click(
            &ctx3,
            3.2,
            false,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut prev3,
            &mut deux3,
            &mut un3,
        );
        assert!(
            ctx3.memory(|m| m.focused()).is_none(),
            "clic volontaire : le focus ne doit pas etre force"
        );
        run_click(
            &ctx3,
            3.4,
            false,
            Vec::new(),
            &mut prev3,
            &mut deux3,
            &mut un3,
        );
        assert!(
            ctx3.memory(|m| m.focused()).is_none(),
            "clic volontaire : aucun secours differe"
        );
        // Champ de saisie : sa disparition ne doit pas forcer le
        // focus au premier focalisable (garde lost == chat_input_id).
        let ctx4 = egui::Context::default();
        theme::apply_style(&ctx4);
        let mut prev4: Option<egui::Id> = None;
        let mut un4 = egui::Id::NULL;
        let mut draft4 = String::new();
        let run_input = |ctx: &egui::Context,
                         time: f64,
                         avec_input: bool,
                         prev: &mut Option<egui::Id>,
                         un_id_out: &mut egui::Id,
                         draft: &mut String| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(450.0, 300.0),
                )),
                time: Some(time),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let un = ui.button("Un");
                    *un_id_out = un.id;
                    focus_ring_for(ui, &un);
                    if avec_input {
                        let resp = ui.add(egui::TextEdit::singleline(draft).id(input_id));
                        focus_ring_for(ui, &resp);
                    }
                });
                focus_rescue(ctx, prev, input_id, *un_id_out);
            });
        };
        run_input(&ctx4, 1.0, true, &mut prev4, &mut un4, &mut draft4);
        ctx4.memory_mut(|m| m.request_focus(input_id));
        run_input(&ctx4, 2.0, true, &mut prev4, &mut un4, &mut draft4);
        assert_eq!(
            ctx4.memory(|m| m.focused()),
            Some(input_id),
            "champ focalise avant retrait"
        );
        run_input(&ctx4, 3.0, false, &mut prev4, &mut un4, &mut draft4);
        run_input(&ctx4, 4.0, false, &mut prev4, &mut un4, &mut draft4);
        run_input(&ctx4, 5.0, false, &mut prev4, &mut un4, &mut draft4);
        assert!(
            ctx4.memory(|m| m.focused()).is_none(),
            "retrait du champ de saisie : aucun focus force"
        );
    }

    // --- T08 : taches AccessKit, espacement boutons (S13/S12) ---

    #[test]
    fn boutons_espacement_8_et_cible_24() {
        assert_eq!(theme::BTN_GAP, 8.0);
        let out = top_bar_at(
            1240.0,
            &presence_badge(&ui_logic::PresenceKind::Online),
            true,
            &ExecStatus::Ready,
            false,
            true,
        );
        assert!(out.one_line, "1240 : deux rangees");
        let gap_toggle = out.left.toggle_rect.min.x - out.left.exec_rect.max.x;
        assert!(
            gap_toggle >= theme::BTN_GAP - 0.5,
            "ecart executeur->bouton = {gap_toggle}"
        );
        assert!(
            out.left.toggle_rect.height() >= 24.0,
            "cible bouton = {}",
            out.left.toggle_rect.height()
        );
        let gap_clock = out.clock_rect.min.x - out.refresh_rect.max.x;
        assert!(
            gap_clock >= theme::BTN_GAP - 0.5,
            "ecart Rafraichir->horloge = {gap_clock}"
        );
        assert!(
            out.refresh_rect.height() >= 24.0,
            "cible Rafraichir = {}",
            out.refresh_rect.height()
        );
    }

    #[test]
    fn taches_accesskit_libelles_et_repli() {
        use crate::data::TaskItem;
        let tasks = vec![
            TaskItem {
                label: "Alpha terminee".into(),
                done: true,
            },
            TaskItem {
                label: "Bravo a faire".into(),
                done: false,
            },
            TaskItem {
                label: "Charlie terminee".into(),
                done: true,
            },
            TaskItem {
                label: "Delta a faire".into(),
                done: false,
            },
        ];
        // Arbre AccessKit reconstruit depuis les mises a jour
        // incrementales d'egui, puis parcouru en profondeur : l'ordre
        // obtenu est l'ordre de lecture du lecteur d'ecran.
        let labels = |open: bool| -> Vec<String> {
            let ctx = egui::Context::default();
            theme::apply_style(&ctx);
            ctx.enable_accesskit();
            let mut done_open = open;
            let mut nodes: std::collections::HashMap<
                egui::accesskit::NodeId,
                egui::accesskit::Node,
            > = std::collections::HashMap::new();
            let mut root: Option<egui::accesskit::NodeId> = None;
            for frame in 0..5 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(600.0, 600.0),
                    )),
                    time: Some(frame as f64 * 0.25),
                    ..Default::default()
                };
                let out = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        tasks_list(ui, &tasks, &mut done_open);
                    });
                });
                if let Some(update) = out.platform_output.accesskit_update {
                    if let Some(tree) = &update.tree {
                        root = Some(tree.root);
                    }
                    for (id, node) in update.nodes {
                        nodes.insert(id, node);
                    }
                }
            }
            fn walk(
                id: egui::accesskit::NodeId,
                nodes: &std::collections::HashMap<egui::accesskit::NodeId, egui::accesskit::Node>,
                out: &mut Vec<String>,
            ) {
                if let Some(node) = nodes.get(&id) {
                    // egui met le texte d'un Label dans `value`, celui
                    // d'un bouton dans `label` : lire les deux.
                    if let Some(label) = node.label().or_else(|| node.value()) {
                        out.push(label.to_string());
                    }
                    for child in node.children() {
                        walk(*child, nodes, out);
                    }
                }
            }
            let mut ordered = Vec::new();
            if let Some(root) = root {
                walk(root, &nodes, &mut ordered);
            }
            ordered
        };
        let closed = labels(false);
        assert!(
            closed.iter().any(|l| l == "Tâche à faire : Bravo a faire"),
            "repli : libelle AccessKit ouvert absent : {closed:?}"
        );
        assert!(
            closed.iter().any(|l| l == "Terminées (2)"),
            "repli : en-tete Terminées absent : {closed:?}"
        );
        assert!(
            !closed.iter().any(|l| l.contains("Alpha")),
            "repli : tache terminee exposee : {closed:?}"
        );
        let pos_bravo = closed
            .iter()
            .position(|l| l.contains("Bravo"))
            .expect("Bravo");
        let pos_head = closed
            .iter()
            .position(|l| l == "Terminées (2)")
            .expect("en-tete");
        assert!(
            pos_bravo < pos_head,
            "a faire avant les terminees : {closed:?}"
        );
        let opened = labels(true);
        assert!(
            opened
                .iter()
                .any(|l| l == "Tâche terminée : Alpha terminee"),
            "deplie : libelle AccessKit termine absent : {opened:?}"
        );
        assert!(
            opened
                .iter()
                .any(|l| l == "Tâche terminée : Charlie terminee"),
            "deplie : seconde terminee absente : {opened:?}"
        );
    }

    // --- Fix diag features : bornes de défilement, alerte AccessKit,
    // dialogue de conflit, résumé d'id ---

    fn painted_texts(out: &egui::FullOutput) -> Vec<(String, egui::Rect)> {
        out.shapes
            .iter()
            .filter_map(|cs| match &cs.shape {
                egui::Shape::Text(ts) => Some((
                    ts.galley.text().to_owned(),
                    egui::Rect::from_min_size(ts.pos, ts.galley.size()),
                )),
                _ => None,
            })
            .collect()
    }

    fn collect_accesskit(
        out: &egui::FullOutput,
        nodes: &mut std::collections::HashMap<egui::accesskit::NodeId, egui::accesskit::Node>,
        root: &mut Option<egui::accesskit::NodeId>,
        focus: &mut Option<egui::accesskit::NodeId>,
    ) {
        if let Some(update) = &out.platform_output.accesskit_update {
            if let Some(tree) = &update.tree {
                *root = Some(tree.root);
            }
            *focus = Some(update.focus);
            for (id, node) in &update.nodes {
                nodes.insert(*id, node.clone());
            }
        }
    }

    fn walk_accesskit_labels(
        id: egui::accesskit::NodeId,
        nodes: &std::collections::HashMap<egui::accesskit::NodeId, egui::accesskit::Node>,
        out: &mut Vec<String>,
    ) {
        if let Some(node) = nodes.get(&id) {
            if let Some(label) = node.label().or_else(|| node.value()) {
                out.push(label.to_string());
            }
            for child in node.children() {
                walk_accesskit_labels(*child, nodes, out);
            }
        }
    }

    fn accesskit_focus_label(
        focus: Option<egui::accesskit::NodeId>,
        nodes: &std::collections::HashMap<egui::accesskit::NodeId, egui::accesskit::Node>,
    ) -> Option<String> {
        focus
            .and_then(|id| nodes.get(&id))
            .and_then(|node| node.label().or_else(|| node.value()))
            .map(|label| label.to_string())
    }

    fn key_event(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn taches_libelle_long_wrappe_sans_passer_sous_la_barre() {
        use crate::data::TaskItem;
        let tasks = vec![
            TaskItem {
                label: "Vérifier le badge Envoyer à 820x520 dans la vue Eve déconnectée et contrôler le retour à la ligne du libellé".into(),
                done: false,
            },
            TaskItem {
                label: "Courte".into(),
                done: false,
            },
        ];
        for width in [820.0_f32, 1240.0] {
            let ctx = egui::Context::default();
            theme::apply_style(&ctx);
            let mut inner = egui::Rect::NOTHING;
            let mut label_rects: Vec<egui::Rect> = Vec::new();
            for _ in 0..4 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 520.0),
                    )),
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    egui::SidePanel::left("left")
                        .resizable(true)
                        .width_range(theme::PANEL_MIN_W..=theme::PANEL_MAX_W)
                        .default_width(theme::PANEL_DEFAULT_W)
                        .frame(
                            egui::Frame::new()
                                .fill(BG)
                                .inner_margin(egui::Margin::same(CARD_PADDING as i8)),
                        )
                        .show(ctx, |ui| {
                            section_header(ui, "Tâches", "2 à faire · 2 au total");
                            let mut done_open = false;
                            let (rect, rects) = tasks_zone(ui, Some(&tasks), &mut done_open);
                            inner = rect;
                            label_rects = rects;
                        });
                });
            }
            assert_eq!(
                label_rects.len(),
                2,
                "largeur {width} : libellés {label_rects:?}"
            );
            let (long_rect, short_rect) = (label_rects[0], label_rects[1]);
            assert!(
                long_rect.height() > short_rect.height() * 1.5,
                "largeur {width} : libellé long non wrappé {long_rect:?} vs {short_rect:?}"
            );
            assert!(
                long_rect.max.x <= inner.max.x - theme::SCROLL_BAR_W + 0.5,
                "largeur {width} : libellé sous la barre {long_rect:?} inner {inner:?}"
            );
        }
    }

    #[test]
    fn agents_vide_bouton_filtres_entier_hors_barre() {
        use crate::data::{Agent, AgentKind};
        let snapshot = Snapshot {
            generated_at: None,
            agents: vec![Agent {
                name: "Worker test".into(),
                task: "Tache de test".into(),
                status: AgentStatus::Running,
                started_at: None,
                progress: String::new(),
                kind: AgentKind::Agent,
                parent: None,
                command: None,
                worktree: None,
                branch: None,
                exit_code: None,
                duration_s: Some(120),
                ssh_id: None,
                machine: None,
            }],
            tasks: Vec::new(),
        };
        let frame = FrameInfo {
            now: Utc::now(),
            pulse: 0.85,
            time: 1.0,
            reduced_motion: false,
        };
        let mut view = AgentsViewState {
            filter: ui_logic::AgentFilter::Failed,
            ..AgentsViewState::default()
        };
        let mut expanded = HashSet::new();
        let mut focus_prev = Vec::new();
        let ctx = egui::Context::default();
        theme::apply_style(&ctx);
        let mut scope_rect = egui::Rect::NOTHING;
        let mut avail_w = 0.0;
        let mut texts: Vec<(String, egui::Rect)> = Vec::new();
        for _ in 0..4 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(820.0, 520.0),
                )),
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| {
                egui::SidePanel::left("left")
                    .resizable(true)
                    .width_range(theme::PANEL_MIN_W..=theme::PANEL_MAX_W)
                    .default_width(theme::PANEL_DEFAULT_W)
                    .frame(
                        egui::Frame::new()
                            .fill(BG)
                            .inner_margin(egui::Margin::same(CARD_PADDING as i8)),
                    )
                    .show(ctx, |ui| {
                        section_header(ui, "Sous-agents", "1 en cours · 1 au total");
                        agents_filter_row(ui, &snapshot.agents, &mut view);
                        ui.add_space(SP_8);
                        avail_w = ui.available_width();
                        let scoped = ui.scope(|ui| {
                            agents_zone(
                                ui,
                                Some(&snapshot),
                                &frame,
                                &mut expanded,
                                &mut focus_prev,
                                &mut view,
                                300.0,
                            )
                        });
                        scope_rect = scoped.response.rect;
                    });
            });
            texts = painted_texts(&out);
        }
        assert!(
            scope_rect.width() >= avail_w - 0.5,
            "défilement agents rétréci : scope {scope_rect:?} dispo {avail_w}"
        );
        let reset = texts
            .iter()
            .find(|(t, _)| t == "Réinitialiser les filtres")
            .map(|(_, r)| *r)
            .expect("bouton reset peint");
        assert!(
            reset.max.x + 14.0 <= scope_rect.max.x - theme::SCROLL_BAR_W + 0.5,
            "bouton sous la barre : {reset:?} scope {scope_rect:?}"
        );
    }

    #[test]
    fn chat_vide_aucun_message_entier_hors_barre() {
        let ctx = egui::Context::default();
        theme::apply_style(&ctx);
        let mut scope_rect = egui::Rect::NOTHING;
        let mut empty_rect = None;
        let mut avail_w = 0.0;
        for _ in 0..4 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(820.0, 520.0),
                )),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::new()
                            .fill(BG)
                            .inner_margin(egui::Margin::same(CARD_PADDING as i8)),
                    )
                    .show(ctx, |ui| {
                        avail_w = ui.available_width();
                        let scoped = ui.scope(|ui| chat_zone(ui, &[], Utc::now(), 200.0));
                        scope_rect = scoped.response.rect;
                        empty_rect = scoped.inner.2;
                    });
            });
        }
        let empty = empty_rect.expect("libellé Aucun message rendu");

        assert!(
            scope_rect.width() >= avail_w - 0.5,
            "défilement chat rétréci : scope {scope_rect:?} dispo {avail_w}"
        );
        assert!(
            empty.max.x <= scope_rect.max.x - theme::SCROLL_BAR_W + 0.5,
            "Aucun message sous la barre : {empty:?} scope {scope_rect:?}"
        );
    }

    #[test]
    fn segmented_alerte_accesskit_libelle() {
        let labels = |alert_count: usize| -> Vec<String> {
            let ctx = egui::Context::default();
            theme::apply_style(&ctx);
            ctx.enable_accesskit();
            let mut view = CentralView::Eve;
            let mut nodes: std::collections::HashMap<
                egui::accesskit::NodeId,
                egui::accesskit::Node,
            > = std::collections::HashMap::new();
            let mut root = None;
            let mut focus = None;
            for f in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(820.0, 520.0),
                    )),
                    time: Some(f as f64 * 0.25),
                    ..Default::default()
                };
                let out = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        view_segmented(ui, &mut view, alert_count);
                    });
                });
                collect_accesskit(&out, &mut nodes, &mut root, &mut focus);
            }
            let mut ordered = Vec::new();
            if let Some(root) = root {
                walk_accesskit_labels(root, &nodes, &mut ordered);
            }
            ordered
        };
        let with_alerts = labels(4);
        assert!(
            with_alerts
                .iter()
                .any(|l| l == "4 alerte(s) dans Activité (échec ou blocage)"),
            "libellé alerte absent : {with_alerts:?}"
        );
        let without = labels(0);
        assert!(
            !without.iter().any(|l| l.contains("alerte(s)")),
            "alerte fantôme sans compteur : {without:?}"
        );
    }

    fn conflict_editors_fixture() -> (crate::data::EveInfo, HashMap<String, ui_logic::EditorState>)
    {
        let info = eve_info_fixture_t12();
        let mut editors = editors_from_info(&info);
        let ed = editors.get_mut("tools").unwrap();
        ed.buffer.push_str("ma version\n");
        assert!(ed.begin_save("w-conf".into()));
        let conflict = crate::data::EveFileWriteResult {
            id: "w-conf".into(),
            status: crate::data::EveWriteStatus::Conflict,
            new_sha256: None,
            mtime: None,
            backup_name: None,
            current_content: Some("version VM\n".into()),
            current_sha256: Some("sha-vm".into()),
            current_truncated: false,
            error: None,
        };
        assert!(ed.apply_result(&conflict));
        (info, editors)
    }

    fn conflict_frame(
        ctx: &egui::Context,
        info: &crate::data::EveInfo,
        editors: &mut HashMap<String, ui_logic::EditorState>,
        panel: &mut ui_eve::EvePanelState,
        events: Vec<egui::Event>,
        time: f64,
    ) -> (ui_eve::EvePanelAction, egui::FullOutput) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1240.0, 800.0),
            )),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut action = ui_eve::EvePanelAction::None;
        let out = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                action = ui_eve::show(ui, Some(info), None, editors, panel, &[], Utc::now());
            });
        });
        (action, out)
    }

    fn conflict_panel() -> ui_eve::EvePanelState {
        ui_eve::EvePanelState {
            tab: ui_logic::EveTab::Config,
            selected_key: "tools".to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn dialogue_conflit_focus_initial_sur_recharger() {
        let (info, mut editors) = conflict_editors_fixture();
        let ctx = egui::Context::default();
        theme::apply_style(&ctx);
        ctx.enable_accesskit();
        let mut panel = conflict_panel();
        let mut nodes: std::collections::HashMap<egui::accesskit::NodeId, egui::accesskit::Node> =
            std::collections::HashMap::new();
        let mut root = None;
        let mut focus = None;
        for f in 0..3 {
            let (_action, out) = conflict_frame(
                &ctx,
                &info,
                &mut editors,
                &mut panel,
                Vec::new(),
                f as f64 * 0.25,
            );
            collect_accesskit(&out, &mut nodes, &mut root, &mut focus);
        }
        assert_eq!(
            accesskit_focus_label(focus, &nodes).as_deref(),
            Some("Recharger la version VM"),
            "focus initial du dialogue"
        );
        // Tab déplace le focus ; le dialogue ne le reprend pas ensuite.
        let (_action, out) = conflict_frame(
            &ctx,
            &info,
            &mut editors,
            &mut panel,
            vec![key_event(egui::Key::Tab)],
            1.0,
        );
        collect_accesskit(&out, &mut nodes, &mut root, &mut focus);
        let after_tab = accesskit_focus_label(focus, &nodes);
        assert!(
            after_tab.is_some() && after_tab.as_deref() != Some("Recharger la version VM"),
            "Tab doit déplacer le focus : {after_tab:?}"
        );
        let (_action, out) =
            conflict_frame(&ctx, &info, &mut editors, &mut panel, Vec::new(), 1.25);
        collect_accesskit(&out, &mut nodes, &mut root, &mut focus);
        assert_eq!(
            accesskit_focus_label(focus, &nodes),
            after_tab,
            "le dialogue reprend le focus après Tab"
        );
    }

    #[test]
    fn dialogue_conflit_echap_annule_sans_resoudre() {
        let (info, mut editors) = conflict_editors_fixture();
        let base_before = editors["tools"].base_sha256.clone();
        let buffer_before = editors["tools"].buffer.clone();
        let ctx = egui::Context::default();
        theme::apply_style(&ctx);
        let mut panel = conflict_panel();
        for f in 0..2 {
            let _ = conflict_frame(
                &ctx,
                &info,
                &mut editors,
                &mut panel,
                Vec::new(),
                f as f64 * 0.25,
            );
        }
        let (action, _out) = conflict_frame(
            &ctx,
            &info,
            &mut editors,
            &mut panel,
            vec![key_event(egui::Key::Escape)],
            1.0,
        );
        assert_eq!(
            action,
            ui_eve::EvePanelAction::ConflictCancel("tools".to_string()),
            "Échap doit valoir Annuler"
        );
        let ed = &editors["tools"];
        assert!(
            matches!(ed.save, ui_logic::SaveState::Conflict { .. }),
            "Échap a résolu le conflit : {:?}",
            ed.save
        );
        assert_eq!(ed.buffer, buffer_before, "tampon modifié par Échap");
        assert_eq!(ed.base_sha256, base_before, "base modifiée par Échap");
    }

    #[test]
    fn notes_exec_resume_id_court_detail_complet() {
        let id = "179846753026198330-5145-24563";
        let notes = vec![(
            format!("Commande {id} terminée (code 0)"),
            chrono::Local::now().fixed_offset(),
        )];
        let ctx = egui::Context::default();
        theme::apply_style(&ctx);
        ctx.enable_accesskit();
        let mut nodes: std::collections::HashMap<egui::accesskit::NodeId, egui::accesskit::Node> =
            std::collections::HashMap::new();
        let mut root = None;
        let mut focus = None;
        let mut texts: Vec<(String, egui::Rect)> = Vec::new();
        for f in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(820.0, 520.0),
                )),
                time: Some(f as f64 * 0.25),
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::new()
                            .fill(BG)
                            .inner_margin(egui::Margin::same(CARD_PADDING as i8)),
                    )
                    .show(ctx, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("commands")
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                            )
                            .min_scrolled_height(theme::CMDS_FLOOR_H)
                            .max_height(300.0)
                            .show(ui, |ui| {
                                commands_scroll_head(ui, &ExecStatus::Ready, &notes, 0, &[], 0.5);
                            });
                    });
            });
            texts = painted_texts(&out);
            collect_accesskit(&out, &mut nodes, &mut root, &mut focus);
        }
        assert!(
            texts.iter().any(|(t, _)| t == "commande 17984675…"),
            "résumé court absent : {texts:?}"
        );
        assert!(
            !texts.iter().any(|(t, _)| t.contains(id)),
            "id complet peint dans le résumé : {texts:?}"
        );
        let mut labels = Vec::new();
        if let Some(root) = root {
            walk_accesskit_labels(root, &nodes, &mut labels);
        }
        assert!(
            labels.iter().any(|l| l == &format!("commande {id}")),
            "détail complet absent de l'arbre AccessKit : {labels:?}"
        );
    }

    // --- T11 : preuves headless AccessKit (aucune fenêtre, aucun clic) ---

    #[test]
    fn agents_filtres_accesskit_sans_souris() {
        use crate::data::{Agent, AgentKind, Snapshot};
        let mk = |name: &str, status: AgentStatus| Agent {
            name: name.into(),
            task: "Tache".into(),
            status,
            started_at: None,
            progress: String::new(),
            kind: AgentKind::Agent,
            parent: None,
            command: None,
            worktree: None,
            branch: None,
            exit_code: None,
            duration_s: None,
            ssh_id: None,
            machine: None,
        };
        let snapshot = Snapshot {
            generated_at: None,
            agents: vec![
                mk("Worker Run", AgentStatus::Running),
                mk("Worker Fail", AgentStatus::Failed),
                mk("Worker Done", AgentStatus::Done),
            ],
            tasks: Vec::new(),
        };
        // Même reconstruction d'arbre AccessKit que le test T08.
        let labels = |view: &AgentsViewState| -> Vec<String> {
            let ctx = egui::Context::default();
            theme::apply_style(&ctx);
            ctx.enable_accesskit();
            let mut view = view.clone();
            let mut expanded = HashSet::new();
            let frame = FrameInfo {
                now: chrono::Utc::now(),
                pulse: 0.85,
                time: 1.0,
                reduced_motion: false,
            };
            let mut nodes: std::collections::HashMap<
                egui::accesskit::NodeId,
                egui::accesskit::Node,
            > = std::collections::HashMap::new();
            let mut root: Option<egui::accesskit::NodeId> = None;
            for f in 0..5 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(600.0, 900.0),
                    )),
                    time: Some(f as f64 * 0.25),
                    ..Default::default()
                };
                let out = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        agents_filter_row(ui, &snapshot.agents, &mut view);
                        ui_agents::show(
                            ui,
                            Some(&snapshot),
                            &frame,
                            &mut expanded,
                            &mut Vec::new(),
                            &mut view,
                        );
                    });
                });
                if let Some(update) = out.platform_output.accesskit_update {
                    if let Some(tree) = &update.tree {
                        root = Some(tree.root);
                    }
                    for (id, node) in update.nodes {
                        nodes.insert(id, node);
                    }
                }
            }
            fn walk(
                id: egui::accesskit::NodeId,
                nodes: &std::collections::HashMap<egui::accesskit::NodeId, egui::accesskit::Node>,
                out: &mut Vec<String>,
            ) {
                if let Some(node) = nodes.get(&id) {
                    if let Some(label) = node.label().or_else(|| node.value()) {
                        out.push(label.to_string());
                    }
                    for child in node.children() {
                        walk(*child, nodes, out);
                    }
                }
            }
            let mut ordered = Vec::new();
            if let Some(root) = root {
                walk(root, &nodes, &mut ordered);
            }
            ordered
        };
        // Vue Tous : boutons libellés avec compteurs, historique replié.
        let tous = labels(&AgentsViewState::default());
        for attendu in [
            "Tous · 3",
            "En cours · 1",
            "Échecs · 1",
            "Bloqués · 0",
            "Terminés · 1",
            "Sessions SSH · 0",
        ] {
            assert!(
                tous.iter().any(|l| l == attendu),
                "bouton AccessKit absent {attendu} : {tous:?}"
            );
        }
        assert!(
            tous.iter().any(|l| l.contains("Actifs et échecs (2)")),
            "groupe actifs absent : {tous:?}"
        );
        assert!(
            tous.iter().any(|l| l.contains("Historique (1 terminé)")),
            "en-tête historique absent : {tous:?}"
        );
        assert!(
            !tous.iter().any(|l| l == "Worker Done"),
            "terminé exposé malgré repli : {tous:?}"
        );
        assert!(
            tous.iter().any(|l| l == "Worker Fail"),
            "échec absent des actifs : {tous:?}"
        );
        // Historique déplié par état injecté (aucun clic) : terminé exposé.
        let deplie = labels(&AgentsViewState {
            history_open: true,
            ..AgentsViewState::default()
        });
        assert!(
            deplie.iter().any(|l| l == "Worker Done"),
            "historique déplié sans terminé : {deplie:?}"
        );
        // Filtre Échecs par état injecté : seul l'échec est exposé.
        let echecs = labels(&AgentsViewState {
            filter: ui_logic::AgentFilter::Failed,
            ..AgentsViewState::default()
        });
        assert!(
            echecs.iter().any(|l| l == "Worker Fail"),
            "filtre échecs sans échec : {echecs:?}"
        );
        assert!(
            !echecs.iter().any(|l| l == "Worker Run"),
            "filtre échecs expose un en-cours : {echecs:?}"
        );
    }

    // --- T12 F3a : panneau Eve (layout 820 + AccessKit) ---

    fn eve_info_fixture_t12() -> crate::data::EveInfo {
        crate::data::parse_eve_info(
            r##"{"schema":1,"generated_at":"2026-12-21T09:44:19+00:00",
            "settings":{"agent_name":"Eve","model":"Muse Spark","timezone":"Europe/Paris","proactivity":"Messages proactifs légers.","hostname":"htch-runtime","os":"Ubuntu 24.04.5 LTS"},
            "config_files":[
              {"key":"agents","name":"AGENTS.md","path":"~/AGENTS.md","size_bytes":21812,"mtime":"2026-12-21T09:43:08+00:00","sha256":"d62ce702bb350000","content":"# AGENTS\n"},
              {"key":"tools","name":"TOOLS.md","path":"~/TOOLS.md","size_bytes":15051,"mtime":"2026-12-21T02:36:28+00:00","sha256":"02b928ae40fb0000","content":"# TOOLS\nligne un\nligne deux\n"}
            ],
            "skills":[{"name":"ui-review","description":"Review any user interface.","dir":"ui-review"}],
            "tools":[{"name":"rustc","version":"rustc 1.100.1"}]}"##,
        )
        .expect("fixture eve-info T12")
    }

    fn editors_from_info(
        info: &crate::data::EveInfo,
    ) -> std::collections::HashMap<String, ui_logic::EditorState> {
        info.config_files
            .iter()
            .map(|f| {
                (
                    f.key.clone(),
                    ui_logic::EditorState::new(f.content.clone(), f.sha256.clone(), f.truncated),
                )
            })
            .collect()
    }

    #[test]
    fn fenetre_reduite_820x520_vue_eve_panneau_layout() {
        // T12 : vue Eve avec panneau Eve ouvert (Configuration,
        // éditeur modifié, ligne très longue) à 820x520 — le chat
        // épinglé garde >= 160 px, la saisie reste entière et le
        // bouton Envoyer visible (garantie T04 inchangée).
        let info = eve_info_fixture_t12();
        let sys = parse_eve_system(
            r#"{"schema":1,"generated_at":"2026-12-21T09:39:34+00:00","host":{"hostname":"htch-runtime","os":"Linux","uptime_s":5097,"processes":214},"cpu":{"cores":2,"global_pct":42.0,"per_core_pct":[50.0,null]},"memory":{"mem_total_kb":8189768,"mem_available_kb":781972,"mem_used_effective_pct":68.7},"disks":[{"mount":"/","total_bytes":8053063680,"used_bytes":650268672,"free_bytes":7402795008}],"gpu":null}"#,
        )
        .expect("fixture système");
        let now = sys.generated_at.unwrap().with_timezone(&Utc) + chrono::Duration::seconds(5);
        let mut editors = editors_from_info(&info);
        editors
            .get_mut("tools")
            .unwrap()
            .buffer
            .push_str("jeton-tres-long-sans-espace-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n");
        let mut panel = ui_eve::EvePanelState {
            tab: ui_logic::EveTab::Config,
            selected_key: "tools".to_string(),
            ..Default::default()
        };
        let mut view = CentralView::Eve;
        let mut draft = String::from("brouillon");
        let mut zone_rect = egui::Rect::NOTHING;
        let mut chat_rect = egui::Rect::NOTHING;
        let mut input_rect = egui::Rect::NOTHING;
        let mut clip_right = 0.0_f32;
        let mut avail_before_zone = 0.0_f32;
        let mut avail_after_zone = 0.0_f32;
        let ctx = egui::Context::default();
        theme::apply_style(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(820.0, 520.0),
            )),
            ..Default::default()
        };
        let mut shapes = Vec::new();
        for _ in 0..4 {
            let out = ctx.run(input.clone(), |ctx| {
                egui::TopBottomPanel::top("top")
                    .frame(
                        egui::Frame::new()
                            .fill(PANEL)
                            .inner_margin(egui::Margin::symmetric(CARD_PADDING as i8, SP_8 as i8)),
                    )
                    .show(ctx, |ui| {
                        top_bar_render(
                            ui,
                            &presence_badge(&ui_logic::PresenceKind::Online),
                            true,
                            ui_logic::ExecKind::Ready,
                            "Exécuteur actif",
                            true,
                            false,
                            true,
                            0.5,
                            "12:00",
                        );
                    });
                egui::SidePanel::left("left")
                    .resizable(true)
                    .width_range(theme::PANEL_MIN_W..=theme::PANEL_MAX_W)
                    .default_width(theme::PANEL_DEFAULT_W)
                    .frame(
                        egui::Frame::new()
                            .fill(BG)
                            .inner_margin(egui::Margin::same(CARD_PADDING as i8)),
                    )
                    .show(ctx, |ui| {
                        section_header(ui, "Sous-agents", "1 en cours · 3 au total");
                        ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), 4.0),
                            egui::Sense::hover(),
                        );
                    });
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::new()
                            .fill(BG)
                            .inner_margin(egui::Margin::same(CARD_PADDING as i8)),
                    )
                    .show(ctx, |ui| {
                        clip_right = ui.clip_rect().max.x;
                        ui.spacing_mut().item_spacing.y = SP_4;
                        view_segmented(ui, &mut view, 0);
                        ui.add_space(SP_8);
                        section_header(
                            ui,
                            "Système Eve",
                            &ui_system::freshness_counter(Some(&sys), now),
                        );
                        avail_before_zone = ui.available_width();
                        let budget = ui.available_height()
                            - theme::CHAT_HEADER_RESERVE_H
                            - theme::CHAT_INPUT_RESERVE_H;
                        let lh = ui_logic::layout_heights(budget);
                        let (rect, _action) = eve_zone(
                            ui,
                            Some(&sys),
                            &[10.0, 42.0],
                            &[60.0, 68.7],
                            now,
                            None,
                            Some(&info),
                            None,
                            &mut editors,
                            &mut panel,
                            &[],
                            lh.cmds_max,
                        );
                        zone_rect = rect;
                        avail_after_zone = ui.available_width();
                        ui.add_space(SP_8);
                        chat_header_row(ui, 3, false, true);
                        let out = egui::ScrollArea::vertical()
                            .id_salt("chat")
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                            )
                            .stick_to_bottom(true)
                            .max_height(
                                (ui.available_height() - theme::CHAT_INPUT_RESERVE_H)
                                    .max(theme::CHAT_MIN_H),
                            )
                            .show(ui, |ui| {
                                // Contenu plus haut que le viewport
                                // (comme la production) : le défilement
                                // alloue alors toute sa hauteur bornée.
                                for i in 0..6 {
                                    ui.label(format!(
                                        "message de démonstration {i} avec un texte assez long pour remplir la bulle sur plusieurs lignes dans le panneau central"
                                    ));
                                    ui.add_space(SP_8);
                                }
                            });
                        chat_rect = out.inner_rect;
                        ui.add_space(SP_8);
                        let outcome = chat_input_row(
                            ui,
                            &mut draft,
                            egui::Id::new("chat-input"),
                            false,
                            true,
                        );
                        input_rect = outcome
                            .response
                            .rect
                            .union(outcome.button_rect)
                            .expand2(egui::vec2(13.0, 9.0));
                    });
            });
            shapes = out.shapes;
        }
        let mut send_text_rect = egui::Rect::NOTHING;
        for cs in &shapes {
            if let egui::Shape::Text(txt) = &cs.shape {
                if txt.galley.text() == "Envoyer" {
                    send_text_rect = egui::Rect::from_min_size(txt.pos, txt.galley.size());
                }
            }
        }
        assert!(
            send_text_rect != egui::Rect::NOTHING,
            "bouton Envoyer introuvable"
        );
        assert!(
            chat_rect.height() >= theme::CHAT_MIN_H,
            "chat = {} (< 160)",
            chat_rect.height()
        );
        assert!(
            zone_rect.height() >= theme::CMDS_FLOOR_H - 0.5,
            "zone Eve sous le plancher : {zone_rect:?}"
        );
        assert!(
            zone_rect.max.x <= clip_right + 0.5,
            "zone Eve déborde : {zone_rect:?} clip={clip_right}"
        );
        assert!(
            avail_after_zone <= avail_before_zone + 0.5,
            "panneau Eve élargit la colonne : avant={avail_before_zone} après={avail_after_zone}"
        );
        assert!(
            input_rect.max.x <= 820.0 && input_rect.max.y <= 520.0 - CARD_PADDING + 0.5,
            "saisie hors écran : {input_rect:?}"
        );
        assert!(
            send_text_rect.max.x <= 820.0 - CARD_PADDING + 0.5 && send_text_rect.max.y <= 520.0,
            "bouton Envoyer tronqué : {send_text_rect:?}"
        );
        assert!(
            chat_rect.max.y <= input_rect.min.y,
            "chat/saisie chevauchent"
        );
    }

    #[test]
    fn panneau_eve_accesskit_onglets_boutons() {
        // T12 : onglets et boutons du panneau Eve nommés dans
        // l'arbre AccessKit (preuve headless, aucune souris).
        let info = eve_info_fixture_t12();
        let labels = |tab: ui_logic::EveTab,
                      editors: &mut std::collections::HashMap<String, ui_logic::EditorState>|
         -> Vec<String> {
            let ctx = egui::Context::default();
            theme::apply_style(&ctx);
            ctx.enable_accesskit();
            let mut panel = ui_eve::EvePanelState {
                tab,
                selected_key: "tools".to_string(),
                ..Default::default()
            };
            let now = Utc::now();
            let mut nodes: std::collections::HashMap<
                egui::accesskit::NodeId,
                egui::accesskit::Node,
            > = std::collections::HashMap::new();
            let mut root: Option<egui::accesskit::NodeId> = None;
            for f in 0..5 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 1000.0),
                    )),
                    time: Some(f as f64 * 0.25),
                    ..Default::default()
                };
                let out = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui_eve::show(ui, Some(&info), None, editors, &mut panel, &[], now);
                    });
                });
                if let Some(update) = out.platform_output.accesskit_update {
                    if let Some(tree) = &update.tree {
                        root = Some(tree.root);
                    }
                    for (id, node) in update.nodes {
                        nodes.insert(id, node);
                    }
                }
            }
            fn walk(
                id: egui::accesskit::NodeId,
                nodes: &std::collections::HashMap<egui::accesskit::NodeId, egui::accesskit::Node>,
                out: &mut Vec<String>,
            ) {
                if let Some(node) = nodes.get(&id) {
                    if let Some(label) = node.label().or_else(|| node.value()) {
                        out.push(label.to_string());
                    }
                    for child in node.children() {
                        walk(*child, nodes, out);
                    }
                }
            }
            let mut ordered = Vec::new();
            if let Some(root) = root {
                walk(root, &nodes, &mut ordered);
            }
            ordered
        };

        // Onglet Configuration, éditeur modifié.
        let mut editors = editors_from_info(&info);
        editors.get_mut("tools").unwrap().buffer.push_str("modif\n");
        let config_labels = labels(ui_logic::EveTab::Config, &mut editors);
        for attendu in [
            "Settings",
            "Configuration",
            "Outils & Skills",
            "Enregistrer",
            "Recharger (perd les modifications)",
            "TOOLS.md",
        ] {
            assert!(
                config_labels.iter().any(|l| l.contains(attendu)),
                "libellé AccessKit absent {attendu} : {config_labels:?}"
            );
        }

        // Dialogue de conflit : trois choix nommés.
        let mut editors = editors_from_info(&info);
        {
            let ed = editors.get_mut("tools").unwrap();
            ed.buffer.push_str("ma version\n");
            assert!(ed.begin_save("w-conf".into()));
            let mut conflict = crate::data::EveFileWriteResult {
                id: "w-conf".into(),
                status: crate::data::EveWriteStatus::Conflict,
                new_sha256: None,
                mtime: None,
                backup_name: None,
                current_content: Some("version VM\n".into()),
                current_sha256: Some("sha-vm".into()),
                current_truncated: false,
                error: None,
            };
            conflict.current_content = Some("version VM\n".into());
            assert!(ed.apply_result(&conflict));
        }
        let conflict_labels = labels(ui_logic::EveTab::Config, &mut editors);
        for attendu in [
            "Recharger la version VM",
            "Écraser avec ma version",
            "Annuler",
        ] {
            assert!(
                conflict_labels.iter().any(|l| l.contains(attendu)),
                "choix conflit absent {attendu} : {conflict_labels:?}"
            );
        }

        // Onglet Settings : boutons Éditer nommés par fichier.
        let mut editors = editors_from_info(&info);
        let settings_labels = labels(ui_logic::EveTab::Settings, &mut editors);
        assert!(
            settings_labels
                .iter()
                .any(|l| l.contains("Éditer IDENTITY.md")),
            "bouton Éditer absent : {settings_labels:?}"
        );
    }

    fn eve_commands_fixture_t13() -> Vec<crate::data::EveCommandHistoryEntry> {
        crate::data::parse_eve_commands(concat!(
            "{\"id\":\"h1\",\"ts\":\"2026-12-21T12:00:00+01:00\",\"cmd\":\"echo un\",\"exit\":0,\"duration_ms\":10,\"truncated\":false,\"stdout\":\"un\\n\",\"stderr\":\"\"}\n",
            "{\"id\":\"h2\",\"ts\":\"2026-12-21T12:01:00+01:00\",\"cmd\":\"exit 3\",\"exit\":3,\"duration_ms\":5,\"truncated\":false,\"stdout\":\"\",\"stderr\":\"boom\\n\"}\n",
        ))
    }

    fn console_done_t13() -> ui_logic::ConsoleState {
        let mut cs = ui_logic::ConsoleState {
            input: "echo preuve-t13".into(),
            ..Default::default()
        };
        let now = Utc::now();
        assert!(cs.begin("t13-done".into(), now).is_some());
        let result = crate::data::EveCommandResult {
            id: "t13-done".into(),
            exit: Some(0),
            stdout: "preuve-t13 jeton-tres-long-sans-espace-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n".into(),
            stderr: String::new(),
            duration_ms: 12,
            truncated: false,
            error: None,
        };
        assert!(cs.apply_result(&result));
        cs
    }

    #[test]
    fn fenetre_reduite_820x520_vue_eve_console_layout() {
        // T13 : vue Eve onglet Console VM (resultat Done, jeton
        // tres long, historique deplie) a 820x520 : chat >= 160,
        // saisie entiere, Envoyer visible, zone bornee (T04).
        let info = eve_info_fixture_t12();
        let sys = parse_eve_system(
            r#"{"schema":1,"generated_at":"2026-12-21T09:39:34+00:00","host":{"hostname":"htch-runtime","os":"Linux","uptime_s":5097,"processes":214},"cpu":{"cores":2,"global_pct":42.0,"per_core_pct":[50.0,null]},"memory":{"mem_total_kb":8189768,"mem_available_kb":781972,"mem_used_effective_pct":68.7},"disks":[{"mount":"/","total_bytes":8053063680,"used_bytes":650268672,"free_bytes":7402795008}],"gpu":null}"#,
        )
        .expect("fixture systeme");
        let now = sys.generated_at.unwrap().with_timezone(&Utc) + chrono::Duration::seconds(5);
        let mut editors = editors_from_info(&info);
        let history = eve_commands_fixture_t13();
        let mut panel = ui_eve::EvePanelState {
            tab: ui_logic::EveTab::Console,
            console: console_done_t13(),
            ..Default::default()
        };
        panel.history_expanded.insert("h2".to_string());
        let mut view = CentralView::Eve;
        let mut draft = String::from("brouillon");
        let mut zone_rect = egui::Rect::NOTHING;
        let mut chat_rect = egui::Rect::NOTHING;
        let mut input_rect = egui::Rect::NOTHING;
        let mut clip_right = 0.0_f32;
        let mut avail_before_zone = 0.0_f32;
        let mut avail_after_zone = 0.0_f32;
        let ctx = egui::Context::default();
        theme::apply_style(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(820.0, 520.0),
            )),
            ..Default::default()
        };
        let mut shapes = Vec::new();
        for _ in 0..4 {
            let out = ctx.run(input.clone(), |ctx| {
                egui::TopBottomPanel::top("top")
                    .frame(
                        egui::Frame::new()
                            .fill(PANEL)
                            .inner_margin(egui::Margin::symmetric(CARD_PADDING as i8, SP_8 as i8)),
                    )
                    .show(ctx, |ui| {
                        top_bar_render(
                            ui,
                            &presence_badge(&ui_logic::PresenceKind::Online),
                            true,
                            ui_logic::ExecKind::Ready,
                            "Exécuteur actif",
                            true,
                            false,
                            true,
                            0.5,
                            "12:00",
                        );
                    });
                egui::SidePanel::left("left")
                    .resizable(true)
                    .width_range(theme::PANEL_MIN_W..=theme::PANEL_MAX_W)
                    .default_width(theme::PANEL_DEFAULT_W)
                    .frame(
                        egui::Frame::new()
                            .fill(BG)
                            .inner_margin(egui::Margin::same(CARD_PADDING as i8)),
                    )
                    .show(ctx, |ui| {
                        section_header(ui, "Sous-agents", "1 en cours · 3 au total");
                        ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), 4.0),
                            egui::Sense::hover(),
                        );
                    });
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::new()
                            .fill(BG)
                            .inner_margin(egui::Margin::same(CARD_PADDING as i8)),
                    )
                    .show(ctx, |ui| {
                        clip_right = ui.clip_rect().max.x;
                        ui.spacing_mut().item_spacing.y = SP_4;
                        view_segmented(ui, &mut view, 0);
                        ui.add_space(SP_8);
                        section_header(
                            ui,
                            "Système Eve",
                            &ui_system::freshness_counter(Some(&sys), now),
                        );
                        avail_before_zone = ui.available_width();
                        let budget = ui.available_height()
                            - theme::CHAT_HEADER_RESERVE_H
                            - theme::CHAT_INPUT_RESERVE_H;
                        let lh = ui_logic::layout_heights(budget);
                        let (rect, _action) = eve_zone(
                            ui,
                            Some(&sys),
                            &[10.0, 42.0],
                            &[60.0, 68.7],
                            now,
                            None,
                            Some(&info),
                            None,
                            &mut editors,
                            &mut panel,
                            &history,
                            lh.cmds_max,
                        );
                        zone_rect = rect;
                        avail_after_zone = ui.available_width();
                        ui.add_space(SP_8);
                        chat_header_row(ui, 3, false, true);
                        let out = egui::ScrollArea::vertical()
                            .id_salt("chat")
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                            )
                            .stick_to_bottom(true)
                            .max_height(
                                (ui.available_height() - theme::CHAT_INPUT_RESERVE_H)
                                    .max(theme::CHAT_MIN_H),
                            )
                            .show(ui, |ui| {
                                for i in 0..6 {
                                    ui.label(format!(
                                        "message de demonstration {i} avec un texte assez long pour remplir la bulle sur plusieurs lignes dans le panneau central"
                                    ));
                                    ui.add_space(SP_8);
                                }
                            });
                        chat_rect = out.inner_rect;
                        ui.add_space(SP_8);
                        let outcome = chat_input_row(
                            ui,
                            &mut draft,
                            egui::Id::new("chat-input"),
                            false,
                            true,
                        );
                        input_rect = outcome
                            .response
                            .rect
                            .union(outcome.button_rect)
                            .expand2(egui::vec2(13.0, 9.0));
                    });
            });
            shapes = out.shapes;
        }
        let mut send_text_rect = egui::Rect::NOTHING;
        let mut exec_text_rect = egui::Rect::NOTHING;
        for cs in &shapes {
            if let egui::Shape::Text(txt) = &cs.shape {
                if txt.galley.text() == "Envoyer" {
                    send_text_rect = egui::Rect::from_min_size(txt.pos, txt.galley.size());
                }
                if txt.galley.text() == "Exécuter" {
                    exec_text_rect = egui::Rect::from_min_size(txt.pos, txt.galley.size());
                }
            }
        }
        assert!(
            send_text_rect != egui::Rect::NOTHING,
            "bouton Envoyer introuvable"
        );
        // Le bouton Executer vit sous le pli du scroll de la zone
        // (carte Systeme en tete) : sa forme est elaguee ici. Sa
        // borne en largeur est prouvee en rendu direct 820 ci-dessous.
        let _ = exec_text_rect;
        {
            let ctx2 = egui::Context::default();
            theme::apply_style(&ctx2);
            let input2 = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(820.0, 520.0),
                )),
                ..Default::default()
            };
            let mut exec_rect = egui::Rect::NOTHING;
            let mut panel2 = ui_eve::EvePanelState {
                tab: ui_logic::EveTab::Console,
                console: console_done_t13(),
                ..Default::default()
            };
            let mut editors2 = editors_from_info(&info);
            for _ in 0..3 {
                let out = ctx2.run(input2.clone(), |ctx| {
                    egui::CentralPanel::default()
                        .frame(
                            egui::Frame::new()
                                .fill(BG)
                                .inner_margin(egui::Margin::same(CARD_PADDING as i8)),
                        )
                        .show(ctx, |ui| {
                            ui_eve::show(
                                ui,
                                Some(&info),
                                None,
                                &mut editors2,
                                &mut panel2,
                                &history,
                                now,
                            );
                        });
                });
                for cs in &out.shapes {
                    if let egui::Shape::Text(txt) = &cs.shape {
                        if txt.galley.text() == "Exécuter" {
                            exec_rect = egui::Rect::from_min_size(txt.pos, txt.galley.size());
                        }
                    }
                }
            }
            assert!(
                exec_rect != egui::Rect::NOTHING,
                "bouton Exécuter introuvable (rendu direct)"
            );
            assert!(
                exec_rect.max.x <= 820.0 - CARD_PADDING + 0.5,
                "bouton Exécuter deborde en largeur : {exec_rect:?}"
            );
            assert!(
                exec_rect.height() >= 12.0,
                "bouton Exécuter tronque : {exec_rect:?}"
            );
        }
        assert!(
            chat_rect.height() >= theme::CHAT_MIN_H,
            "chat = {} (< 160)",
            chat_rect.height()
        );
        assert!(
            zone_rect.height() >= theme::CMDS_FLOOR_H - 0.5,
            "zone Eve sous le plancher : {zone_rect:?}"
        );
        assert!(
            zone_rect.max.x <= clip_right + 0.5,
            "zone Eve deborde : {zone_rect:?} clip={clip_right}"
        );
        assert!(
            avail_after_zone <= avail_before_zone + 0.5,
            "console elargit la colonne : avant={avail_before_zone} apres={avail_after_zone}"
        );
        assert!(
            input_rect.max.x <= 820.0 && input_rect.max.y <= 520.0 - CARD_PADDING + 0.5,
            "saisie hors ecran : {input_rect:?}"
        );
        assert!(
            send_text_rect.max.x <= 820.0 - CARD_PADDING + 0.5 && send_text_rect.max.y <= 520.0,
            "bouton Envoyer tronque : {send_text_rect:?}"
        );
        assert!(
            chat_rect.max.y <= input_rect.min.y,
            "chat/saisie chevauchent"
        );
    }

    #[test]
    fn console_vm_accesskit_libelles() {
        // T13 : saisie, Executer, sorties copiables et historique
        // nommes dans l'arbre AccessKit (headless, aucune souris).
        let info = eve_info_fixture_t12();
        let history = eve_commands_fixture_t13();
        let collect = |panel: &mut ui_eve::EvePanelState,
                       editors: &mut std::collections::HashMap<String, ui_logic::EditorState>|
         -> Vec<(String, bool)> {
            let ctx = egui::Context::default();
            theme::apply_style(&ctx);
            ctx.enable_accesskit();
            let now = Utc::now();
            let mut nodes: std::collections::HashMap<
                egui::accesskit::NodeId,
                egui::accesskit::Node,
            > = std::collections::HashMap::new();
            let mut root: Option<egui::accesskit::NodeId> = None;
            for f in 0..5 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 1400.0),
                    )),
                    time: Some(f as f64 * 0.25),
                    ..Default::default()
                };
                let out = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui_eve::show(ui, Some(&info), None, editors, panel, &history, now);
                    });
                });
                if let Some(update) = out.platform_output.accesskit_update {
                    if let Some(tree) = &update.tree {
                        root = Some(tree.root);
                    }
                    for (id, node) in update.nodes {
                        nodes.insert(id, node);
                    }
                }
            }
            fn walk(
                id: egui::accesskit::NodeId,
                nodes: &std::collections::HashMap<egui::accesskit::NodeId, egui::accesskit::Node>,
                out: &mut Vec<(String, bool)>,
            ) {
                if let Some(node) = nodes.get(&id) {
                    if let Some(label) = node.label().or_else(|| node.value()) {
                        out.push((label.to_string(), node.is_disabled()));
                    }
                    for child in node.children() {
                        walk(*child, nodes, out);
                    }
                }
            }
            let mut ordered = Vec::new();
            if let Some(root) = root {
                walk(root, &nodes, &mut ordered);
            }
            ordered
        };

        // Etat Done : resultat + historique deplie.
        let mut editors = editors_from_info(&info);
        let mut panel = ui_eve::EvePanelState {
            tab: ui_logic::EveTab::Console,
            console: console_done_t13(),
            ..Default::default()
        };
        panel.history_expanded.insert("h1".to_string());
        let labels = collect(&mut panel, &mut editors);
        for attendu in [
            "Console VM",
            "Commande VM",
            "Exécuter",
            "Succès · code 0",
            "Copier stdout",
            "Copier stderr",
            "Sortie stdout",
            "Historique",
            "Détails",
        ] {
            assert!(
                labels.iter().any(|l| l.0.contains(attendu)),
                "libelle AccessKit absent {attendu} : {labels:?}"
            );
        }

        // Etat Running : bouton Arrêter nomme (label widget explicite).
        let mut editors = editors_from_info(&info);
        let mut cs = ui_logic::ConsoleState {
            input: "sleep 60".into(),
            ..Default::default()
        };
        assert!(cs.begin("t13-run".into(), Utc::now()).is_some());
        let mut panel = ui_eve::EvePanelState {
            tab: ui_logic::EveTab::Console,
            console: cs,
            ..Default::default()
        };
        let labels = collect(&mut panel, &mut editors);
        for attendu in ["Arrêter", "Arrêter la commande VM", "Exécution"] {
            assert!(
                labels.iter().any(|l| l.0.contains(attendu)),
                "libelle Running absent {attendu} : {labels:?}"
            );
        }

        // Bouton Arreter actif annonce active en Running (Must diag UI).
        assert!(
            labels
                .iter()
                .any(|(l, disabled)| l == "Arrêter la commande VM" && !disabled),
            "bouton Arreter doit etre active en Running : {labels:?}"
        );

        // Etat stopping : bouton annonce desactive, nom
        // accessible conserve (le libelle visible "Arrêt en
        // cours…" n'apparait pas dans l'arbre, ecrase par le nom).
        let mut editors = editors_from_info(&info);
        let mut cs = ui_logic::ConsoleState {
            input: "sleep 60".into(),
            ..Default::default()
        };
        assert!(cs.begin("t13-stopping".into(), Utc::now()).is_some());
        assert!(cs.request_stop().is_some());
        let mut panel = ui_eve::EvePanelState {
            tab: ui_logic::EveTab::Console,
            console: cs,
            ..Default::default()
        };
        let labels = collect(&mut panel, &mut editors);
        assert!(
            labels
                .iter()
                .any(|(l, disabled)| l == "Arrêter la commande VM" && *disabled),
            "bouton Arreter doit etre annonce desactive en stopping : {labels:?}"
        );
        // Etat stopped : plus de bouton Arreter, badge "Arrêtée".
        let mut editors = editors_from_info(&info);
        let mut cs = ui_logic::ConsoleState {
            input: "sleep 60".into(),
            ..Default::default()
        };
        assert!(cs.begin("t13-stopped".into(), Utc::now()).is_some());
        assert!(cs.request_stop().is_some());
        let result = crate::data::EveCommandResult {
            id: "t13-stopped".into(),
            exit: None,
            stdout: String::new(),
            stderr: String::new(),
            duration_ms: 1000,
            truncated: false,
            error: Some("arrêtée par l'utilisateur".into()),
        };
        assert!(cs.apply_result(&result));
        let mut panel = ui_eve::EvePanelState {
            tab: ui_logic::EveTab::Console,
            console: cs,
            ..Default::default()
        };
        let labels = collect(&mut panel, &mut editors);
        assert!(
            labels.iter().all(|(l, _)| l != "Arrêter la commande VM"),
            "bouton Arreter present en stopped : {labels:?}"
        );
        assert!(
            labels.iter().any(|(l, _)| l.contains("Arrêtée")),
            "badge Arretee absent en stopped : {labels:?}"
        );

        // Etat Error (echec d'envoi) : message + Reessayer nommes.
        let mut editors = editors_from_info(&info);
        let mut cs = ui_logic::ConsoleState {
            input: "sleep 60".into(),
            ..Default::default()
        };
        let t0 = Utc::now();
        assert!(cs.begin("t13-err".into(), t0).is_some());
        assert!(cs.apply_send_failed("t13-err"));
        let mut panel = ui_eve::EvePanelState {
            tab: ui_logic::EveTab::Console,
            console: cs,
            ..Default::default()
        };
        let labels = collect(&mut panel, &mut editors);
        for attendu in ["envoi impossible", "Réessayer"] {
            assert!(
                labels.iter().any(|l| l.0.contains(attendu)),
                "libelle erreur absent {attendu} : {labels:?}"
            );
        }
    }
}

#[cfg(test)]
mod tests_t10_hooks {
    use super::*;

    #[cfg(debug_assertions)]
    #[test]
    fn hooks_dev_parsing() {
        // Parsers des hooks de preuve (dev uniquement, jamais en
        // release) : entrées invalides -> défauts production.
        assert_eq!(resolve_eve_dir(None, None, true), PathBuf::from(EVE_DIR));
        assert_eq!(
            resolve_eve_dir(Some("  "), None, true),
            PathBuf::from(EVE_DIR)
        );
        assert_eq!(
            resolve_eve_dir(Some(r"C:\eve-test"), None, true),
            PathBuf::from(r"C:\eve-test")
        );
        assert_eq!(parse_initial_view(Some("eve")), CentralView::Eve);
        assert_eq!(parse_initial_view(Some("autre")), CentralView::Activity);
        assert_eq!(parse_initial_view(None), CentralView::Activity);
        assert_eq!(parse_window_size(Some("820x520")), [820.0, 520.0]);
        assert_eq!(
            parse_window_size(Some("100x100")),
            [theme::WIN_W, theme::WIN_H]
        );
        assert_eq!(
            parse_window_size(Some("nimporte")),
            [theme::WIN_W, theme::WIN_H]
        );
        assert_eq!(parse_window_size(None), [theme::WIN_W, theme::WIN_H]);
    }

    #[test]
    fn delais_sauvegarde_par_phase() {
        // Phase envoi : 15 s sans réponse du bridge.
        assert!(!eve_save_timed_out(false, Duration::from_secs(14)));
        assert!(eve_save_timed_out(false, Duration::from_secs(15)));
        // Phase attente d'application : 10 min après pending.
        assert!(!eve_save_timed_out(true, Duration::from_secs(599)));
        assert!(eve_save_timed_out(true, Duration::from_secs(600)));
    }

    #[test]
    fn t16_resolution_chemins_migrants() {
        let prog = PathBuf::from(r"C:\ProgramData\Eve\data");
        let eve = PathBuf::from(EVE_DIR);
        let exists_prog = |p: &Path| p.starts_with(&prog);
        let exists_none = |_: &Path| false;
        // EVE_DATA_DIR défini : il gagne, fichier présent ou non.
        assert_eq!(
            resolve_data_path(
                "status.json",
                Some(r"D:\eve-data"),
                &prog,
                &eve,
                true,
                &exists_prog
            ),
            PathBuf::from(r"D:\eve-data\status.json")
        );
        // Migration faite (fichier dans ProgramData) : lu là-bas.
        assert_eq!(
            resolve_data_path("chat.jsonl", None, &prog, &eve, true, &exists_prog),
            prog.join("chat.jsonl")
        );
        // Avant migration : comportement historique Public.
        assert_eq!(
            resolve_data_path("chat.jsonl", None, &prog, &eve, true, &exists_none),
            eve.join("chat.jsonl")
        );
        // Instance dev isolée : jamais de fuite ProgramData.
        assert_eq!(
            resolve_data_path("token.txt", None, &prog, &eve, false, &exists_prog),
            eve.join("token.txt")
        );
        // EVE_DATA_DIR vide = non défini.
        assert_eq!(
            resolve_data_path("eve-info.json", Some("  "), &prog, &eve, true, &exists_none),
            eve.join("eve-info.json")
        );
        // Classification migrant / non migrant (canal exécuteur).
        for name in [
            "status.json",
            "chat.jsonl",
            "eve-system.json",
            "eve-info.json",
            "eve-commands.jsonl",
            "token.txt",
        ] {
            assert!(is_migrant_file(name), "{name}");
        }
        for name in [
            "commands.jsonl",
            "results",
            "executor.lock",
            "eve-run.alive",
        ] {
            assert!(!is_migrant_file(name), "{name}");
        }
    }

    #[test]
    fn eve_chat_dir_lu_en_release() {
        // Canal executeur personnalisable : EVE_CHAT_DIR vaut en
        // release comme en dev ; le hook dev EVE_CONSOLE_EVE_DIR ne
        // vaut qu'en debug et garde la priorite en dev.
        assert_eq!(resolve_eve_dir(None, None, false), PathBuf::from(EVE_DIR));
        assert_eq!(
            resolve_eve_dir(None, Some(r"D:\eve-exec"), false),
            PathBuf::from(r"D:\eve-exec")
        );
        assert_eq!(
            resolve_eve_dir(Some(r"C:\eve-test"), Some(r"D:\eve-exec"), false),
            PathBuf::from(r"D:\eve-exec"),
            "release : EVE_CONSOLE_EVE_DIR ignore"
        );
        assert_eq!(
            resolve_eve_dir(Some(r"C:\eve-test"), Some(r"D:\eve-exec"), true),
            PathBuf::from(r"C:\eve-test"),
            "dev : instance isolee prioritaire"
        );
        assert_eq!(
            resolve_eve_dir(None, Some("  "), false),
            PathBuf::from(EVE_DIR)
        );
    }

    #[test]
    fn defauts_production_sans_env() {
        // Sans variable de test dans l'environnement du processus,
        // les défauts production s'appliquent (en release : toujours,
        // aucune lecture d'environnement — voir les cfg ci-dessus).
        if std::env::var("EVE_CONSOLE_EVE_DIR").is_err()
            && crate::user_env::user_env_var("EVE_CHAT_DIR").is_none()
        {
            assert_eq!(eve_dir(), PathBuf::from(EVE_DIR));
        }
        if std::env::var("EVE_CONSOLE_WINDOW").is_err() {
            assert_eq!(initial_window_size(), [theme::WIN_W, theme::WIN_H]);
        }
        if std::env::var("EVE_CONSOLE_VIEW").is_err() {
            assert_eq!(initial_view(), CentralView::Activity);
        }
    }
}

#[cfg(test)]
mod tests_save_pending {
    use super::*;
    use crate::data::{EveFileWriteResult, EveWriteStatus};
    use ui_logic::{EditorState, SaveState};

    fn write_result(id: &str, status: EveWriteStatus) -> EveFileWriteResult {
        EveFileWriteResult {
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

    /// ConsoleApp sans threads ni fichiers : canaux factices,
    /// aucun spawn (contrairement à `ConsoleApp::new`).
    fn test_app() -> (ConsoleApp, std::sync::mpsc::Sender<ChatEvent>) {
        let (chat_event_tx, chat_rx) = std::sync::mpsc::channel();
        let (chat_tx, _chat_cmd_rx) = std::sync::mpsc::channel();
        let (_exec_event_tx, exec_rx) = std::sync::mpsc::channel();
        let (exec_tx, _exec_cmd_rx) = std::sync::mpsc::channel();
        let app = ConsoleApp {
            state: SourceState::default(),
            mtimes: HashMap::new(),
            results_stamp: None,
            last_poll: Instant::now(),
            last_api_try: Instant::now(),
            watcher_rx: None,
            _watcher: None,
            watcher_active: false,
            chat_rx,
            chat_tx,
            chat_connected: true,
            connected_since: Some(Instant::now()),
            eve_online_ws: None,
            eve_typing_until: None,
            input: String::new(),
            input_focused: false,
            input_id: egui::Id::new("chat-input"),
            last_typing_sent: None,
            autosend: None,
            autosend_done: true,
            exec_rx,
            exec_tx,
            exec_handle: None,
            exec_status: ExecStatus::HeldByOther,
            exec_lanes: None,
            exec_enabled: false,
            exec_notes: Vec::new(),
            invalid_notes: Vec::new(),
            invalid_count: 0,
            last_output_reload: Instant::now(),
            expanded_agents: HashSet::new(),
            agents_view: capture_agents_view(),
            cmd_ui: ui_commands::CmdUiState::default(),
            cmd_mtimes: HashMap::new(),
            reduced_motion: false,
            last_reduced_check: Instant::now(),
            tasks_done_open: false,
            agents_focus_prev: Vec::new(),
            prev_focused: None,
            toggle_id: egui::Id::NULL,
            view: CentralView::Activity,
            system: None,
            system_error: None,
            cpu_history: SparkHistory::default(),
            ram_history: SparkHistory::default(),
            eve_info: None,
            eve_info_error: None,
            eve_panel: capture_eve_panel(),
            editors: HashMap::new(),
            save_pending: HashMap::new(),
            t12_state_applied: true,
            t12_autosave_done: true,
            t12_conflict_since: None,
            eve_commands: Vec::new(),
            t13_state_applied: true,
            t13_autorun_done: true,
        };
        (app, chat_event_tx)
    }

    fn editor_en_envoi(id: &str) -> EditorState {
        let mut ed = EditorState::new("base\n".into(), "sha-base".into(), false);
        ed.buffer = "ma version\n".into();
        assert!(ed.begin_save(id.to_string()));
        ed
    }

    #[test]
    fn pending_retenu_rearmement_unique_puis_ok_consomme() {
        let (mut app, _tx) = test_app();
        app.editors
            .insert("tools".to_string(), editor_en_envoi("w1"));
        let debut = Instant::now() - Duration::from_secs(60);
        app.save_pending.insert(
            "w1".to_string(),
            SavePending {
                key: "tools".to_string(),
                since: debut,
                waiting: false,
            },
        );
        // Premier pending : suivi retenu, phase attente, horloge réarmée.
        app.apply_eve_result(write_result("w1", EveWriteStatus::Pending));
        let entry = app
            .save_pending
            .get("w1")
            .expect("suivi retenu après pending");
        assert!(entry.waiting);
        assert!(entry.since > debut, "horloge réarmée à la transition");
        assert!(matches!(
            app.editors["tools"].save,
            SaveState::WaitingApplication
        ));
        // Second pending : idempotent, l'horloge ne bouge plus.
        let debut_attente = Instant::now() - Duration::from_secs(120);
        app.save_pending.get_mut("w1").expect("suivi").since = debut_attente;
        app.apply_eve_result(write_result("w1", EveWriteStatus::Pending));
        assert_eq!(app.save_pending["w1"].since, debut_attente);
        assert!(matches!(
            app.editors["tools"].save,
            SaveState::WaitingApplication
        ));
        // ok final : suivi consommé, éditeur Saved.
        let mut ok = write_result("w1", EveWriteStatus::Ok);
        ok.new_sha256 = Some("sha-apres".to_string());
        app.apply_eve_result(ok);
        assert!(!app.save_pending.contains_key("w1"));
        assert!(matches!(app.editors["tools"].save, SaveState::Saved { .. }));
    }

    #[test]
    fn deconnexion_vide_les_envois_en_cours() {
        let (mut app, chat_event_tx) = test_app();
        // Éditeur en envoi (Saving, phase 15 s).
        app.editors
            .insert("tools".to_string(), editor_en_envoi("w1"));
        app.save_pending.insert(
            "w1".to_string(),
            SavePending {
                key: "tools".to_string(),
                since: Instant::now(),
                waiting: false,
            },
        );
        // Éditeur en attente d'application (après pending).
        app.editors
            .insert("soul".to_string(), editor_en_envoi("w2"));
        app.save_pending.insert(
            "w2".to_string(),
            SavePending {
                key: "soul".to_string(),
                since: Instant::now(),
                waiting: true,
            },
        );
        app.apply_eve_result(write_result("w2", EveWriteStatus::Pending));
        assert!(matches!(
            app.editors["soul"].save,
            SaveState::WaitingApplication
        ));
        // Déconnexion WS : les deux éditeurs passent en erreur
        // immédiate, le suivi est vidé (le serveur a purgé le sien).
        chat_event_tx
            .send(ChatEvent::Disconnected)
            .expect("envoi événement");
        app.drain_channels(&egui::Context::default());
        assert!(app.save_pending.is_empty());
        assert!(!app.chat_connected);
        for key in ["tools", "soul"] {
            let ed = &app.editors[key];
            match &ed.save {
                SaveState::Error(msg) => {
                    assert!(msg.contains("connexion perdue"), "{key} : {msg}");
                    assert!(msg.contains("réessai possible"), "{key} : {msg}");
                }
                other => panic!("{key} : attendu Error après déconnexion, reçu {other:?}"),
            }
            assert_eq!(ed.buffer, "ma version\n", "{key} : tampon conservé");
            assert!(ed.can_save(), "{key} : réessai possible");
        }
    }
    #[test]
    fn api_host_defaut_local_et_env() {
        assert_eq!(api_host_from(None), "127.0.0.1:8766");
        assert_eq!(api_host_from(Some("192.0.2.10")), "192.0.2.10:8766");
        assert_eq!(api_host_from(Some("192.0.2.10:9000")), "192.0.2.10:9000");
        assert_eq!(api_host_from(Some("invalide:0")), "127.0.0.1:8766");
    }
}
