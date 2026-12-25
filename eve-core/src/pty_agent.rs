//! Executant PTY cote agent VM (etape 8, point 8.1) : les shells vivent
//! dans l'agent unique, plus de relay separe pour le canal Core (le
//! relay 8767/8768 reste fallback prod, intact). Un thread manager
//! dedie possede toutes les `PtySession` (eve-pty, reutilisee telle
//! quelle : openpty/fork/setsid, InputQueue bornee controle preserve,
//! terminate groupes shell+foreground, Drop SIGKILL = zero orphelin,
//! PDEATHSIG si l'agent meurt). Le manager ne bloque jamais sur le
//! reseau : file d'evenements bornee, chunk de sortie en attente par
//! session = backpressure (on cesse de lire le master, le shell bloque
//! sur write, aucun octet perdu ni file illimitee).
#![cfg(unix)]

use crate::pty::{MAX_OUTPUT_CHUNK, SCROLLBACK_BYTES};
use eve_pty::pty::{InputQueue, PtySession};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// Evenement manager -> agent : (type, payload, prioritaire).
/// Prioritaire = etat (opened/exited/announce/error), sinon flux
/// (output/scrollback) qui passe apres panel/monitor/chat.
pub type PtyEvent = (String, Value, bool);

#[derive(Debug, Clone, Copy)]
pub struct PtyManagerConfig {
    /// Sans controleur attache : fermeture apres ce delai.
    pub detached_idle: Duration,
    /// Controleur attache mais aucune activite entree/sortie.
    pub attached_idle: Duration,
}

impl Default for PtyManagerConfig {
    fn default() -> Self {
        Self {
            detached_idle: Duration::from_secs(600),
            attached_idle: Duration::from_secs(3600),
        }
    }
}

impl PtyManagerConfig {
    /// Surcharge preuve/test : EVE_VM_AGENT_PTY_DETACHED_IDLE_S,
    /// EVE_VM_AGENT_PTY_IDLE_S (secondes, bornees 5..=86400).
    pub fn from_env() -> Self {
        let secs = |name: &str, default: u64| {
            std::env::var(name)
                .ok()
                .and_then(|v| v.trim().parse::<u64>().ok())
                .map(|v| v.clamp(5, 86_400))
                .unwrap_or(default)
        };
        Self {
            detached_idle: Duration::from_secs(secs("EVE_VM_AGENT_PTY_DETACHED_IDLE_S", 600)),
            attached_idle: Duration::from_secs(secs("EVE_VM_AGENT_PTY_IDLE_S", 3600)),
        }
    }
}

enum PtyCommand {
    Open {
        session_id: String,
        owner: String,
        cols: u16,
        rows: u16,
    },
    Input {
        session_id: String,
        data: Vec<u8>,
    },
    Resize {
        session_id: String,
        cols: u16,
        rows: u16,
    },
    Close {
        session_id: String,
        reason: String,
    },
    Controller {
        session_id: String,
        attached: bool,
    },
    Announce,
    Shutdown,
}

/// Poignee agent -> manager (file bornee, envois non bloquants).
#[derive(Clone)]
pub struct PtyManagerHandle {
    tx: std_mpsc::SyncSender<PtyCommand>,
}

impl PtyManagerHandle {
    fn send(&self, cmd: PtyCommand) -> bool {
        self.tx.try_send(cmd).is_ok()
    }
    pub fn open(&self, session_id: &str, owner: &str, cols: u16, rows: u16) -> bool {
        self.send(PtyCommand::Open {
            session_id: session_id.into(),
            owner: owner.into(),
            cols,
            rows,
        })
    }
    pub fn input(&self, session_id: &str, data: Vec<u8>) -> bool {
        self.send(PtyCommand::Input {
            session_id: session_id.into(),
            data,
        })
    }
    pub fn resize(&self, session_id: &str, cols: u16, rows: u16) -> bool {
        self.send(PtyCommand::Resize {
            session_id: session_id.into(),
            cols,
            rows,
        })
    }
    pub fn close(&self, session_id: &str, reason: &str) -> bool {
        self.send(PtyCommand::Close {
            session_id: session_id.into(),
            reason: reason.into(),
        })
    }
    pub fn controller(&self, session_id: &str, attached: bool) -> bool {
        self.send(PtyCommand::Controller {
            session_id: session_id.into(),
            attached,
        })
    }
    pub fn announce(&self) -> bool {
        self.send(PtyCommand::Announce)
    }
    pub fn shutdown(&self) -> bool {
        self.send(PtyCommand::Shutdown)
    }
}

struct AgentSession {
    id: String,
    owner: String,
    cols: u16,
    rows: u16,
    pty: PtySession,
    input: InputQueue,
    scrollback: Vec<u8>,
    scrollback_dropped: u64,
    seq: u64,
    last_activity: Instant,
    detached_since: Option<Instant>,
    pending_output: Option<(u64, Vec<u8>)>,
}

impl AgentSession {
    fn push_scrollback(&mut self, data: &[u8]) {
        self.scrollback.extend_from_slice(data);
        if self.scrollback.len() > SCROLLBACK_BYTES {
            let excess = self.scrollback.len() - SCROLLBACK_BYTES;
            self.scrollback.drain(..excess);
            self.scrollback_dropped += excess as u64;
        }
    }
    fn announce_view(&self) -> Value {
        json!({
            "session_id": self.id, "owner": self.owner, "pid": self.pty.pid(),
            "cols": self.cols, "rows": self.rows, "pty_seq": self.seq,
        })
    }
}

/// Demarre le thread manager. Les sessions survivent aux reconnexions
/// WSS de l'agent (le manager vit dans le processus agent, pas dans la
/// session reseau) ; a la reconnexion, `announce()` les redeclare au
/// Core sans doublon. File d'evenements bornee 64.
pub fn spawn_manager(config: PtyManagerConfig) -> (PtyManagerHandle, mpsc::Receiver<PtyEvent>) {
    let (cmd_tx, cmd_rx) = std_mpsc::sync_channel::<PtyCommand>(256);
    let (event_tx, event_rx) = mpsc::channel::<PtyEvent>(64);
    std::thread::Builder::new()
        .name("eve-pty-manager".into())
        .spawn(move || manager_loop(config, cmd_rx, event_tx))
        .expect("thread manager PTY");
    (PtyManagerHandle { tx: cmd_tx }, event_rx)
}

struct Manager {
    config: PtyManagerConfig,
    sessions: HashMap<String, AgentSession>,
    event_tx: mpsc::Sender<PtyEvent>,
    pending_state: VecDeque<PtyEvent>,
}

impl Manager {
    fn emit_state(&mut self, typ: &str, payload: Value) {
        let event = (typ.to_string(), payload, true);
        if self.pending_state.is_empty() && self.event_tx.try_send(event.clone()).is_ok() {
            return;
        }
        // Etat jamais perdu : file d'attente bornee par le nombre de
        // sessions (opened/exited par session), rejouee avant la sortie.
        if self.pending_state.len() < 128 {
            self.pending_state.push_back(event);
        }
    }
    fn flush_state(&mut self) {
        while let Some(event) = self.pending_state.front().cloned() {
            if self.event_tx.try_send(event).is_ok() {
                self.pending_state.pop_front();
            } else {
                break;
            }
        }
    }
    fn emit_scrollback(&mut self, session_id: &str) {
        let Some(s) = self.sessions.get(session_id) else {
            return;
        };
        let chunks: Vec<Vec<u8>> = if s.scrollback.is_empty() {
            vec![Vec::new()]
        } else {
            s.scrollback.chunks(16 * 1024).map(|c| c.to_vec()).collect()
        };
        let total = chunks.len();
        let (seq, dropped) = (s.seq, s.scrollback_dropped);
        for (i, chunk) in chunks.into_iter().enumerate() {
            let event = (
                "pty.scrollback".to_string(),
                json!({
                    "session_id": session_id, "pty_seq": seq,
                    "data_b64": crate::chat::base64_encode(&chunk),
                    "reset": i == 0, "final": i + 1 == total,
                    "dropped": dropped,
                }),
                false,
            );
            // Scrollback d'adoption : si la file est pleine, le Core
            // rattrapera au prochain rattachement/annonce ; jamais de
            // blocage du manager pour du rejeu.
            let _ = self.event_tx.try_send(event);
        }
    }
    fn announce(&mut self) {
        let views: Vec<Value> = self.sessions.values().map(|s| s.announce_view()).collect();
        let ids: Vec<String> = self.sessions.keys().cloned().collect();
        self.emit_state("pty.announce", json!({ "sessions": views }));
        for id in ids {
            self.emit_scrollback(&id);
        }
    }
    fn open(&mut self, session_id: String, owner: String, cols: u16, rows: u16) {
        if let Some(s) = self.sessions.get(&session_id) {
            if s.owner == owner {
                // Idempotent : meme shell, aucun doublon.
                let payload = json!({
                    "session_id": s.id, "pid": s.pty.pid(),
                    "cols": s.cols, "rows": s.rows, "reattached": true,
                });
                self.emit_state("pty.opened", payload);
                self.emit_scrollback(&session_id);
            } else {
                self.emit_state(
                    "pty.error",
                    json!({
                        "session_id": session_id,
                        "error": { "code": "not_found", "message": "Session PTY inconnue",
                                   "retryable": false, "details": null },
                    }),
                );
            }
            return;
        }
        match PtySession::spawn(cols, rows) {
            Ok(pty) => {
                let pid = pty.pid();
                eprintln!("eve-vm-agent: pty.open {session_id} pid={pid} {cols}x{rows}");
                self.sessions.insert(
                    session_id.clone(),
                    AgentSession {
                        id: session_id.clone(),
                        owner,
                        cols,
                        rows,
                        pty,
                        input: InputQueue::new(),
                        scrollback: Vec::new(),
                        scrollback_dropped: 0,
                        seq: 0,
                        last_activity: Instant::now(),
                        detached_since: None,
                        pending_output: None,
                    },
                );
                self.emit_state(
                    "pty.opened",
                    json!({
                        "session_id": session_id, "pid": pid,
                        "cols": cols, "rows": rows, "reattached": false,
                    }),
                );
            }
            Err(e) => {
                eprintln!("eve-vm-agent: pty.open {session_id} echoue: {e}");
                self.emit_state(
                    "pty.error",
                    json!({
                        "session_id": session_id,
                        "error": { "code": "internal",
                                   "message": "Spawn shell PTY echoue cote agent",
                                   "retryable": true, "details": null },
                    }),
                );
            }
        }
    }
    /// Termine une session (groupes shell+foreground) et emet exited.
    /// Bloquant borne par la grace de `terminate` (500 ms + SIGKILL).
    fn terminate(&mut self, session_id: &str, reason: &str) {
        let Some(mut s) = self.sessions.remove(session_id) else {
            return;
        };
        // Vider la sortie restante avant de tuer (prompt final, code).
        self.drain_output(&mut s, 8);
        let code = s.pty.terminate(Duration::from_millis(500));
        eprintln!(
            "eve-vm-agent: pty.exited {session_id} pid={} code={code} raison={reason}",
            s.pty.pid()
        );
        self.emit_state(
            "pty.exited",
            json!({
                "session_id": session_id, "exit_code": code, "reason": reason,
            }),
        );
        // Drop PtySession : SIGKILL groupes restants + reap + close.
    }
    fn drain_output(&mut self, s: &mut AgentSession, max_chunks: usize) {
        let mut buf = vec![0u8; MAX_OUTPUT_CHUNK];
        for _ in 0..max_chunks {
            if s.pending_output.is_some() {
                Self::flush_pending(&self.event_tx, s);
                if s.pending_output.is_some() {
                    return;
                }
            }
            match s.pty.read_available(&mut buf) {
                Ok(0) => return,
                Ok(n) => {
                    let data = buf[..n].to_vec();
                    s.seq += 1;
                    s.push_scrollback(&data);
                    s.pending_output = Some((s.seq, data));
                    Self::flush_pending(&self.event_tx, s);
                }
                Err(_) => return,
            }
        }
    }
    fn flush_pending(event_tx: &mpsc::Sender<PtyEvent>, s: &mut AgentSession) {
        let Some((seq, data)) = &s.pending_output else {
            return;
        };
        let event = (
            "pty.output".to_string(),
            json!({
                "session_id": s.id, "pty_seq": seq,
                "data_b64": crate::chat::base64_encode(data),
            }),
            false,
        );
        if event_tx.try_send(event).is_ok() {
            s.pending_output = None;
        }
        // File pleine : chunk conserve, lecture master suspendue
        // (backpressure jusqu'au shell), aucun octet perdu.
    }
    fn service(&mut self) {
        self.flush_state();
        let ids: Vec<String> = self.sessions.keys().cloned().collect();
        for id in ids {
            // Sortie naturelle du shell ?
            let exited = self.sessions.get_mut(&id).and_then(|s| s.pty.try_wait());
            if let Some(code) = exited {
                if let Some(mut s) = self.sessions.remove(&id) {
                    self.drain_output(&mut s, 16);
                    eprintln!(
                        "eve-vm-agent: pty.exited {id} pid={} code={code} raison=shell_exit",
                        s.pty.pid()
                    );
                    self.emit_state(
                        "pty.exited",
                        json!({
                            "session_id": id, "exit_code": code,
                            "reason": "shell_exit",
                        }),
                    );
                }
                continue;
            }
            // Idle : detache trop longtemps, ou attache sans activite.
            let idle_reason = self.sessions.get(&id).and_then(|s| {
                if let Some(since) = s.detached_since {
                    if since.elapsed() > self.config.detached_idle {
                        return Some("idle_detached");
                    }
                }
                if s.last_activity.elapsed() > self.config.attached_idle {
                    return Some("idle_timeout");
                }
                None
            });
            if let Some(reason) = idle_reason {
                self.terminate(&id, reason);
                continue;
            }
            let Some(s) = self.sessions.get_mut(&id) else {
                continue;
            };
            // Entree en file -> master (non bloquant, controle preserve).
            if !s.input.is_empty() {
                let pending = s.input.pending().to_vec();
                match s.pty.try_write_input(&pending) {
                    Ok(n) => s.input.consume(n),
                    Err(_) => s.input.clear(),
                }
            }
            // Sortie master -> evenement borne.
            if s.pending_output.is_some() {
                Self::flush_pending(&self.event_tx, s);
            } else if s.pty.readable(0) {
                let mut buf = vec![0u8; MAX_OUTPUT_CHUNK];
                if let Ok(n) = s.pty.read_available(&mut buf) {
                    if n > 0 {
                        let data = buf[..n].to_vec();
                        s.seq += 1;
                        s.last_activity = Instant::now();
                        s.push_scrollback(&data);
                        s.pending_output = Some((s.seq, data));
                        Self::flush_pending(&self.event_tx, s);
                    }
                }
            }
        }
    }
    fn handle(&mut self, cmd: PtyCommand) -> bool {
        match cmd {
            PtyCommand::Open {
                session_id,
                owner,
                cols,
                rows,
            } => self.open(session_id, owner, cols, rows),
            PtyCommand::Input { session_id, data } => {
                if let Some(s) = self.sessions.get_mut(&session_id) {
                    let dropped = s.input.enqueue(&data);
                    if dropped > 0 {
                        eprintln!(
                            "eve-vm-agent: pty.input {session_id} {dropped} octets bulk jetes (file pleine, controle preserve)"
                        );
                    }
                    s.last_activity = Instant::now();
                    s.detached_since = None;
                }
            }
            PtyCommand::Resize {
                session_id,
                cols,
                rows,
            } => {
                if let Some(s) = self.sessions.get_mut(&session_id) {
                    s.cols = cols;
                    s.rows = rows;
                    s.pty.resize(cols, rows);
                    s.last_activity = Instant::now();
                }
            }
            PtyCommand::Close { session_id, reason } => self.terminate(&session_id, &reason),
            PtyCommand::Controller {
                session_id,
                attached,
            } => {
                if let Some(s) = self.sessions.get_mut(&session_id) {
                    s.detached_since = if attached { None } else { Some(Instant::now()) };
                    if attached {
                        s.last_activity = Instant::now();
                    }
                }
            }
            PtyCommand::Announce => self.announce(),
            PtyCommand::Shutdown => {
                let ids: Vec<String> = self.sessions.keys().cloned().collect();
                for id in ids {
                    self.terminate(&id, "agent_shutdown");
                }
                return false;
            }
        }
        true
    }
}

fn manager_loop(
    config: PtyManagerConfig,
    cmd_rx: std_mpsc::Receiver<PtyCommand>,
    event_tx: mpsc::Sender<PtyEvent>,
) {
    let mut manager = Manager {
        config,
        sessions: HashMap::new(),
        event_tx,
        pending_state: VecDeque::new(),
    };
    loop {
        // 1 ms quand des sessions vivent (echo), 50 ms sinon.
        let wait = if manager.sessions.is_empty() {
            Duration::from_millis(50)
        } else {
            Duration::from_millis(1)
        };
        match cmd_rx.recv_timeout(wait) {
            Ok(cmd) => {
                if !manager.handle(cmd) {
                    return;
                }
                // Drainer les commandes en rafale (frappe/paste).
                while let Ok(cmd) = cmd_rx.try_recv() {
                    if !manager.handle(cmd) {
                        return;
                    }
                }
            }
            Err(std_mpsc::RecvTimeoutError::Timeout) => {}
            Err(std_mpsc::RecvTimeoutError::Disconnected) => {
                // Plus aucun handle : terminer proprement, zero orphelin.
                let ids: Vec<String> = manager.sessions.keys().cloned().collect();
                for id in ids {
                    manager.terminate(&id, "agent_shutdown");
                }
                return;
            }
        }
        manager.service();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn next_event(rx: &mut mpsc::Receiver<PtyEvent>, secs: u64) -> PtyEvent {
        tokio::time::timeout(Duration::from_secs(secs), rx.recv())
            .await
            .expect("evenement PTY sous delai")
            .expect("canal evenements ouvert")
    }
    async fn wait_output_contains(
        rx: &mut mpsc::Receiver<PtyEvent>,
        needle: &str,
        secs: u64,
    ) -> String {
        let deadline = Instant::now() + Duration::from_secs(secs);
        let mut acc = String::new();
        while Instant::now() < deadline {
            let (typ, payload, _) = next_event(rx, secs).await;
            if typ == "pty.output" {
                let bytes =
                    crate::chat::base64_decode(payload["data_b64"].as_str().unwrap()).unwrap();
                acc.push_str(&String::from_utf8_lossy(&bytes));
                if acc.contains(needle) {
                    return acc;
                }
            }
        }
        panic!("sortie sans {needle:?} : {acc:?}");
    }
    fn pid_alive(pid: i64) -> bool {
        // SAFETY: kill(pid, 0) sans pointeur : test d'existence seul, aucun signal envoyé.
        unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
    }

    #[tokio::test]
    async fn shell_echo_resize_close_zero_orphelin() {
        let (handle, mut rx) = spawn_manager(PtyManagerConfig::default());
        assert!(handle.open("session-agent-1", "dashboard-pc", 100, 30));
        let (typ, payload, prio) = next_event(&mut rx, 5).await;
        assert_eq!(typ, "pty.opened");
        assert!(prio);
        let pid = payload["pid"].as_i64().unwrap();
        assert!(pid_alive(pid));
        // Doublon open meme id : meme pid, aucun second shell.
        assert!(handle.open("session-agent-1", "dashboard-pc", 100, 30));
        let (typ, payload, _) = next_event(&mut rx, 5).await;
        assert_eq!(typ, "pty.opened");
        assert_eq!(payload["pid"].as_i64().unwrap(), pid);
        // Commande reelle + resize verifie par stty.
        assert!(handle.resize("session-agent-1", 132, 43));
        assert!(handle.input(
            "session-agent-1",
            b"echo marqueur-pty-42; stty size\n".to_vec()
        ));
        let out = wait_output_contains(&mut rx, "43 132", 10).await;
        assert!(out.contains("marqueur-pty-42"), "{out:?}");
        // Fermeture : exited + processus mort (zero orphelin).
        assert!(handle.close("session-agent-1", "dashboard_close"));
        loop {
            let (typ, payload, _) = next_event(&mut rx, 10).await;
            if typ == "pty.exited" {
                assert_eq!(payload["reason"], "dashboard_close");
                break;
            }
        }
        for _ in 0..50 {
            if !pid_alive(pid) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(!pid_alive(pid), "shell {pid} orphelin apres close");
        handle.shutdown();
    }

    #[tokio::test]
    async fn idle_detache_ferme_la_session() {
        let config = PtyManagerConfig {
            detached_idle: Duration::from_millis(300),
            attached_idle: Duration::from_secs(3600),
        };
        let (handle, mut rx) = spawn_manager(config);
        assert!(handle.open("session-agent-2", "dashboard-pc", 80, 24));
        let (_, payload, _) = next_event(&mut rx, 5).await;
        let pid = payload["pid"].as_i64().unwrap();
        assert!(handle.controller("session-agent-2", false));
        loop {
            let (typ, payload, _) = next_event(&mut rx, 10).await;
            if typ == "pty.exited" {
                assert_eq!(payload["reason"], "idle_detached");
                break;
            }
        }
        assert!(!pid_alive(pid));
        handle.shutdown();
    }

    #[tokio::test]
    async fn flood_ctrl_c_garde_la_main() {
        let (handle, mut rx) = spawn_manager(PtyManagerConfig::default());
        assert!(handle.open("session-agent-3", "dashboard-pc", 80, 24));
        let _ = next_event(&mut rx, 5).await;
        assert!(handle.input("session-agent-3", b"yes flood-pty\n".to_vec()));
        // Laisser flooder, puis Ctrl+C : le prompt doit revenir.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(handle.input("session-agent-3", vec![0x03]));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(handle.input("session-agent-3", b"echo apres-flood-ok\n".to_vec()));
        let out = wait_output_contains(&mut rx, "apres-flood-ok", 15).await;
        assert!(out.contains("flood-pty"));
        assert!(handle.close("session-agent-3", "dashboard_close"));
        loop {
            let (typ, _, _) = next_event(&mut rx, 10).await;
            if typ == "pty.exited" {
                break;
            }
        }
        handle.shutdown();
    }
}
