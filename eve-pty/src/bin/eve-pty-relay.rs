//! eve-pty-relay (PC) : relais WebSocket browser <-> agent PTY.
//! Écoute browser en local et agent sur le tailnet, valide chaque frame,
//! forward sans jamais logger token ni contenu. Un agent, un browser max.

use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use eve_pty::config;
use eve_pty::protocol::{self, Role, MAX_FRAME};
use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::http::HeaderValue;
use tungstenite::protocol::{frame::coding::CloseCode, CloseFrame, WebSocketConfig};
use tungstenite::{accept_hdr_with_config, Message, WebSocket};

/// Connexions simultanées max (handshake + auth + établies, les deux
/// listeners confondus) : borne les threads et les tentatives d'auth
/// concurrentes. Légitime = 1 agent + 1 browser + reconnexions.
const MAX_CONNECTIONS: usize = 16;
/// Canal de relais borné par direction : consommateur lent = fermeture
/// (backpressure) plutôt que file mémoire sans limite.
const RELAY_CHANNEL_CAP: usize = 64;
/// Tentatives d'auth max par fenêtre glissante d'une minute (global).
const MAX_AUTH_ATTEMPTS_PER_MIN: u32 = 60;

fn ws_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME))
        .max_frame_size(Some(MAX_FRAME))
}

struct Conn {
    ws: Mutex<WebSocket<TcpStream>>,
    last_activity: Mutex<Instant>,
    closed: AtomicBool,
}

impl Conn {
    fn touch(&self) {
        *self.last_activity.lock().unwrap() = Instant::now();
    }
    fn idle_for(&self) -> Duration {
        self.last_activity.lock().unwrap().elapsed()
    }
    fn send_text(&self, text: &str) -> bool {
        let mut ws = self.ws.lock().unwrap();
        let ok = ws.send(Message::text(text.to_string())).is_ok() && ws.flush().is_ok();
        drop(ws);
        if ok {
            self.touch();
        }
        ok
    }
    fn close_with(&self, code: CloseCode, reason: &'static str) {
        self.closed.store(true, Ordering::SeqCst);
        if let Ok(mut ws) = self.ws.lock() {
            let _ = ws.close(Some(CloseFrame {
                code,
                reason: reason.into(),
            }));
            let _ = ws.flush();
            let _ = ws.get_ref().shutdown(std::net::Shutdown::Both);
        }
    }
}

/// Origin lu au handshake : absent, valeur UTF-8, ou présent mais non-UTF8
/// (refusé côté browser : un header illisible ne doit pas passer pour absent).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Origin {
    Absent,
    Value(String),
    Invalid,
}

fn parse_origin(value: Option<&HeaderValue>) -> Origin {
    match value {
        None => Origin::Absent,
        Some(v) => match v.to_str() {
            Ok(s) => Origin::Value(s.to_string()),
            Err(_) => Origin::Invalid,
        },
    }
}

fn origin_ok(origin: &Origin) -> bool {
    match origin {
        Origin::Absent => true,
        Origin::Value(s) => protocol::origin_allowed(Some(s)),
        Origin::Invalid => false,
    }
}

/// Fenêtre de tentatives d'auth : compteur remis à zéro chaque minute.
struct AuthWindow {
    start: Instant,
    count: u32,
}

impl AuthWindow {
    fn new(now: Instant) -> Self {
        Self {
            start: now,
            count: 0,
        }
    }
    fn allow(&mut self, now: Instant) -> bool {
        if now.duration_since(self.start) >= Duration::from_secs(60) {
            self.start = now;
            self.count = 0;
        }
        self.count += 1;
        self.count <= MAX_AUTH_ATTEMPTS_PER_MIN
    }
}

struct Slot<T> {
    id: u64,
    /// Génération de l'appariement courant (None = pas de pair). Deux slots
    /// ne sont pairs que si leurs générations sont égales et présentes.
    generation: Option<u64>,
    tx: mpsc::SyncSender<String>,
    conn: T,
}

struct Slots<T> {
    agent: Option<Slot<T>>,
    browser: Option<Slot<T>>,
}

impl<T> Default for Slots<T> {
    fn default() -> Self {
        Self {
            agent: None,
            browser: None,
        }
    }
}

impl<T: Clone> Slots<T> {
    fn get(&mut self, role: Role) -> &mut Option<Slot<T>> {
        match role {
            Role::Agent => &mut self.agent,
            Role::Browser => &mut self.browser,
        }
    }

    /// Apparie les deux slots présents sous une génération fraîche.
    /// À appeler après insertion d'un slot, sous le même verrou.
    fn pair(&mut self, generation: u64) {
        if let (Some(agent), Some(browser)) = (&mut self.agent, &mut self.browser) {
            agent.generation = Some(generation);
            browser.generation = Some(generation);
        }
    }

    /// Retire mon slot et retourne le pair à notifier, uniquement s'il
    /// appartient à la même génération d'appariement que moi. Un pair
    /// reconnecté depuis (nouvelle génération) n'est jamais notifié par le
    /// teardown d'une ancienne session. Atomique sous le verrou appelant.
    fn teardown(&mut self, role: Role, id: u64) -> Option<(mpsc::SyncSender<String>, T)> {
        let mine = self.get(role).as_ref()?;
        if mine.id != id {
            return None;
        }
        let my_generation = mine.generation;
        *self.get(role) = None;
        let peer = self.get(role.peer()).as_mut()?;
        if my_generation.is_some() && peer.generation == my_generation {
            peer.generation = None;
            Some((peer.tx.clone(), peer.conn.clone()))
        } else {
            None
        }
    }
}

struct Shared {
    slots: Mutex<Slots<Arc<Conn>>>,
    token: String,
    idle: Duration,
    handshake_timeout: Duration,
    next_id: AtomicU64,
    next_generation: AtomicU64,
    connections: AtomicUsize,
    auth_window: Mutex<AuthWindow>,
}

/// Garde de plafond de connexions : libérée à la fin de la connexion.
struct ConnPermit(Arc<Shared>);

impl Drop for ConnPermit {
    fn drop(&mut self) {
        self.0.connections.fetch_sub(1, Ordering::SeqCst);
    }
}

fn try_acquire(shared: &Arc<Shared>) -> Option<ConnPermit> {
    let mut current = shared.connections.load(Ordering::SeqCst);
    loop {
        if current >= MAX_CONNECTIONS {
            return None;
        }
        match shared.connections.compare_exchange_weak(
            current,
            current + 1,
            Ordering::SeqCst,
            Ordering::SeqCst,
        ) {
            Ok(_) => return Some(ConnPermit(shared.clone())),
            Err(actual) => current = actual,
        }
    }
}

fn is_would_block(e: &tungstenite::Error) -> bool {
    matches!(e, tungstenite::Error::Io(io)
        if matches!(io.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut))
}

/// Lit une frame texte en respectant une échéance (auth) ; None = échec/fermeture.
fn read_text_deadline(conn: &Conn, deadline: Instant) -> Option<String> {
    loop {
        if Instant::now() >= deadline {
            return None;
        }
        let mut ws = conn.ws.lock().unwrap();
        match ws.read() {
            Ok(Message::Text(t)) => {
                let _ = ws.flush();
                return Some(t.to_string());
            }
            Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => {
                let _ = ws.flush();
            }
            Ok(_) => return None,
            Err(e) if is_would_block(&e) => {
                drop(ws);
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => return None,
        }
    }
}

fn run_conn(conn: Arc<Conn>, role: Role, origin: Origin, shared: Arc<Shared>, _permit: ConnPermit) {
    // Origin navigateur borné au dashboard local (non-UTF8 = refus).
    if role == Role::Browser && !origin_ok(&origin) {
        eprintln!("eve-pty-relay: origin refusée (browser)");
        conn.close_with(CloseCode::Policy, "origin");
        return;
    }
    // Plafond de tentatives d'auth par minute.
    if !shared.auth_window.lock().unwrap().allow(Instant::now()) {
        eprintln!(
            "eve-pty-relay: trop de tentatives d'auth ({})",
            role.as_str()
        );
        conn.close_with(CloseCode::Policy, "auth_rate");
        return;
    }
    // Première frame sous la deadline : auth du bon rôle, token constant-time.
    let _ = conn
        .ws
        .lock()
        .unwrap()
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(20)));
    let first = read_text_deadline(&conn, Instant::now() + shared.handshake_timeout);
    let authed = first
        .as_deref()
        .map(|t| protocol::validate_auth(t, role, &shared.token).is_ok())
        .unwrap_or(false);
    if !authed {
        eprintln!("eve-pty-relay: auth refusée ({})", role.as_str());
        conn.close_with(CloseCode::Policy, "auth");
        return;
    }

    // Un seul par rôle ; appariement sous génération fraîche si pair présent.
    let id = shared.next_id.fetch_add(1, Ordering::SeqCst);
    let (tx, rx) = mpsc::sync_channel::<String>(RELAY_CHANNEL_CAP);
    {
        let mut slots = shared.slots.lock().unwrap();
        if slots.get(role).is_some() {
            drop(slots);
            eprintln!("eve-pty-relay: doublon refusé ({})", role.as_str());
            conn.close_with(CloseCode::Policy, "duplicate");
            return;
        }
        *slots.get(role) = Some(Slot {
            id,
            generation: None,
            tx,
            conn: conn.clone(),
        });
        let generation = shared.next_generation.fetch_add(1, Ordering::SeqCst);
        slots.pair(generation);
    }
    eprintln!("eve-pty-relay: {} connecté", role.as_str());
    conn.send_text(&protocol::auth_ok_frame());

    // Browser sans agent : erreur explicite puis fermeture propre.
    if role == Role::Browser {
        let agent_present = shared.slots.lock().unwrap().agent.is_some();
        if !agent_present {
            conn.send_text(&protocol::error_frame("agent_offline"));
            shared.slots.lock().unwrap().teardown(role, id);
            conn.close_with(CloseCode::Normal, "agent_offline");
            eprintln!("eve-pty-relay: browser fermé (agent_offline)");
            return;
        }
    }

    // Writer : frames relayées vers ce client.
    let writer_conn = conn.clone();
    let writer = std::thread::spawn(move || loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(text) => {
                if !writer_conn.send_text(&text) {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if writer_conn.closed.load(Ordering::SeqCst) {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    });

    // Reader : validation directionnelle puis forward, sans log de contenu.
    loop {
        if conn.idle_for() > shared.idle {
            eprintln!("eve-pty-relay: idle timeout ({})", role.as_str());
            conn.close_with(CloseCode::Away, "idle");
            break;
        }
        let msg = {
            let mut ws = conn.ws.lock().unwrap();
            let r = ws.read();
            if r.is_ok() {
                let _ = ws.flush(); // pong automatique
            }
            r
        };
        match msg {
            Ok(Message::Text(t)) => {
                conn.touch();
                let text = t.to_string();
                if protocol::validate_forward(&text, role).is_err() {
                    eprintln!("eve-pty-relay: frame invalide ({})", role.as_str());
                    conn.close_with(CloseCode::Policy, "invalid_frame");
                    break;
                }
                let peer = {
                    let mut slots = shared.slots.lock().unwrap();
                    slots
                        .get(role.peer())
                        .as_ref()
                        .map(|s| (s.tx.clone(), s.conn.clone()))
                };
                match peer {
                    Some((tx, peer_conn)) => match tx.try_send(text) {
                        Ok(()) => {}
                        Err(mpsc::TrySendError::Full(_)) => {
                            // Backpressure : consommateur trop lent, on
                            // ferme les deux côtés plutôt qu'empiler.
                            eprintln!(
                                "eve-pty-relay: canal relay plein ({}), fermeture",
                                role.as_str()
                            );
                            peer_conn.close_with(CloseCode::Away, "backpressure");
                            conn.close_with(CloseCode::Away, "backpressure");
                            break;
                        }
                        Err(mpsc::TrySendError::Disconnected(_)) => {
                            if role == Role::Browser {
                                conn.send_text(&protocol::error_frame("agent_offline"));
                                conn.close_with(CloseCode::Normal, "agent_offline");
                                break;
                            }
                        }
                    },
                    None => {
                        if role == Role::Browser {
                            conn.send_text(&protocol::error_frame("agent_offline"));
                            conn.close_with(CloseCode::Normal, "agent_offline");
                            break;
                        }
                        // Agent sans browser (exit tardif) : frame abandonnée.
                    }
                }
            }
            Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => conn.touch(),
            Ok(Message::Close(_)) => break,
            Ok(_) => {
                conn.close_with(CloseCode::Policy, "binary");
                break;
            }
            Err(e) if is_would_block(&e) => {
                // Laisser le writer prendre le mutex (sinon famine).
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            Err(_) => break,
        }
    }

    conn.closed.store(true, Ordering::SeqCst);
    // Prévenir le pair de la même génération uniquement : browser parti ->
    // close à l'agent (kill PTY) ; agent parti -> agent_offline + fermeture
    // du browser. Un pair reconnecté depuis n'est pas touché.
    let peer = shared.slots.lock().unwrap().teardown(role, id);
    if let Some((tx, peer_conn)) = peer {
        match role {
            Role::Browser => {
                if tx.try_send(r#"{"type":"close"}"#.to_string()).is_err() {
                    // Canal plein/mort : fermer l'agent tue quand même le PTY.
                    peer_conn.close_with(CloseCode::Away, "close");
                }
            }
            Role::Agent => {
                let _ = tx.try_send(protocol::error_frame("agent_offline"));
                std::thread::sleep(Duration::from_millis(50));
                peer_conn.close_with(CloseCode::Normal, "agent_offline");
            }
        }
    }
    let _ = writer.join();
    eprintln!("eve-pty-relay: {} déconnecté", role.as_str());
}

fn handle_stream(stream: TcpStream, role: Role, shared: Arc<Shared>, permit: ConnPermit) {
    let timeout = shared.handshake_timeout;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let _ = stream.set_nodelay(true);
    // Deadline totale du handshake : le read timeout socket est par lecture,
    // un client qui goutte un octet avant chaque échéance tiendrait le
    // thread indéfiniment (slowloris). Un watchdog ferme le socket à
    // l'échéance totale si le handshake n'est pas terminé.
    let done = Arc::new(AtomicBool::new(false));
    if let Ok(watchdog_stream) = stream.try_clone() {
        let done = done.clone();
        std::thread::spawn(move || {
            std::thread::sleep(timeout);
            if !done.load(Ordering::SeqCst) {
                let _ = watchdog_stream.shutdown(std::net::Shutdown::Both);
            }
        });
    }
    let origin_cell: Arc<Mutex<Origin>> = Arc::new(Mutex::new(Origin::Absent));
    let origin_cb = origin_cell.clone();
    let callback = move |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
        *origin_cb.lock().unwrap() = parse_origin(req.headers().get("origin"));
        Ok(resp)
    };
    match accept_hdr_with_config(stream, callback, Some(ws_config())) {
        Ok(ws) => {
            done.store(true, Ordering::SeqCst);
            let origin = origin_cell.lock().unwrap().clone();
            let conn = Arc::new(Conn {
                ws: Mutex::new(ws),
                last_activity: Mutex::new(Instant::now()),
                closed: AtomicBool::new(false),
            });
            run_conn(conn, role, origin, shared, permit);
        }
        Err(_) => {
            done.store(true, Ordering::SeqCst);
            eprintln!("eve-pty-relay: handshake refusé ({})", role.as_str());
        }
    }
}

fn accept_loop(listener: TcpListener, role: Role, shared: Arc<Shared>) {
    for stream in listener.incoming() {
        let stream = match stream {
            Ok(s) => s,
            Err(_) => continue,
        };
        // Plafond global avant tout thread/handshake.
        let permit = match try_acquire(&shared) {
            Some(p) => p,
            None => {
                eprintln!(
                    "eve-pty-relay: plafond de connexions atteint ({}), refus",
                    role.as_str()
                );
                let _ = stream.shutdown(std::net::Shutdown::Both);
                continue;
            }
        };
        // Thread par connexion dès l'accept : un handshake lent ne bloque
        // jamais l'acceptation des suivants.
        let shared = shared.clone();
        std::thread::spawn(move || handle_stream(stream, role, shared, permit));
    }
}

fn main() -> ExitCode {
    let token = match config::read_token() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("eve-pty-relay: {e}");
            return ExitCode::from(2);
        }
    };
    let browser_bind = config::addr("EVE_PTY_BROWSER_BIND", "127.0.0.1:8767");
    let agent_bind = config::addr("EVE_PTY_AGENT_BIND", "100.108.146.3:8768");
    // Binds restreints loopback/tailnet, override compris.
    let browser_addr = match config::validate_bind("browser", &browser_bind) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("eve-pty-relay: {e}");
            return ExitCode::from(2);
        }
    };
    let agent_addr = match config::validate_bind("agent", &agent_bind) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("eve-pty-relay: {e}");
            return ExitCode::from(2);
        }
    };
    let browser_listener = match TcpListener::bind(browser_addr) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("eve-pty-relay: bind browser {browser_bind} impossible: {e}");
            return ExitCode::from(2);
        }
    };
    let agent_listener = match TcpListener::bind(agent_addr) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("eve-pty-relay: bind agent {agent_bind} impossible: {e}");
            return ExitCode::from(2);
        }
    };
    let shared = Arc::new(Shared {
        slots: Mutex::new(Slots::default()),
        token,
        idle: config::idle_timeout(),
        handshake_timeout: config::handshake_timeout(),
        next_id: AtomicU64::new(1),
        next_generation: AtomicU64::new(1),
        connections: AtomicUsize::new(0),
        auth_window: Mutex::new(AuthWindow::new(Instant::now())),
    });
    eprintln!(
        "eve-pty-relay: browser {browser_bind}, agent {agent_bind}, idle {}s",
        shared.idle.as_secs()
    );
    let s2 = shared.clone();
    let agent_thread = std::thread::spawn(move || accept_loop(agent_listener, Role::Agent, s2));
    accept_loop(browser_listener, Role::Browser, shared);
    let _ = agent_thread.join();
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(id: u64) -> Slot<()> {
        let (tx, _rx) = mpsc::sync_channel(1);
        Slot {
            id,
            generation: None,
            tx,
            conn: (),
        }
    }

    #[test]
    fn teardown_notifie_meme_generation_seulement() {
        let mut slots: Slots<()> = Slots {
            agent: Some(slot(1)),
            browser: Some(slot(2)),
        };
        slots.pair(10);
        // Browser de la génération 10 part : l'agent pair est notifié.
        assert!(slots.teardown(Role::Browser, 2).is_some());
        // Nouveau browser apparié à l'agent sous génération 11.
        slots.browser = Some(slot(3));
        slots.pair(11);
        // Teardown tardif de l'ancien browser (id 2, déjà retiré) : rien.
        assert!(slots.teardown(Role::Browser, 2).is_none());
        // L'agent part : c'est le browser de sa génération qui est notifié.
        assert!(slots.teardown(Role::Agent, 1).is_some());
        // Génération dissoute : le browser restant ne notifie plus personne.
        assert!(slots.teardown(Role::Browser, 3).is_none());
    }

    #[test]
    fn teardown_sans_pair_ne_notifie_pas() {
        let mut slots: Slots<()> = Slots {
            agent: Some(slot(1)),
            browser: None,
        };
        // Agent seul, jamais apparié : pas de notification.
        assert!(slots.teardown(Role::Agent, 1).is_none());
        // Pair présent mais générations différentes (reconnecté entre-temps).
        slots.agent = Some(slot(2));
        slots.browser = Some(slot(3));
        slots.pair(20);
        slots.agent.as_mut().unwrap().generation = Some(21);
        assert!(slots.teardown(Role::Browser, 3).is_none());
    }

    #[test]
    fn origin_non_utf8_refusee() {
        assert_eq!(parse_origin(None), Origin::Absent);
        assert!(origin_ok(&Origin::Absent));
        let good = HeaderValue::from_static("http://127.0.0.1:5173");
        assert!(origin_ok(&parse_origin(Some(&good))));
        let bad = HeaderValue::from_bytes(&[0xff, 0xfe]).unwrap();
        assert_eq!(parse_origin(Some(&bad)), Origin::Invalid);
        assert!(!origin_ok(&parse_origin(Some(&bad))));
    }

    #[test]
    fn auth_window_plafond_et_reset() {
        let t0 = Instant::now();
        let mut w = AuthWindow::new(t0);
        for _ in 0..MAX_AUTH_ATTEMPTS_PER_MIN {
            assert!(w.allow(t0));
        }
        assert!(!w.allow(t0));
        assert!(w.allow(t0 + Duration::from_secs(61)));
    }
}
