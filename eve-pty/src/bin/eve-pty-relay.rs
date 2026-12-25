//! eve-pty-relay (PC) : relais WebSocket browser <-> agent PTY.
//! Écoute browser en local et agent sur le tailnet, valide chaque frame,
//! forward sans jamais logger token ni contenu. Un agent, un browser max.
//!
//! Architecture par connexion : un seul thread propriétaire du WebSocket,
//! socket non bloquant après l'auth, boucle de poll à writer prioritaire
//! (contrôle, puis data bornée, puis lecture bornée). Aucun mutex WS :
//! l'ancien schéma reader/writer sur un même `Mutex<WebSocket>` affamait
//! le writer (lock tenu pendant le read timeout de 20 ms, fenêtre libre
//! de 2 ms), le canal de relais se remplissait sous flood (`yes`) et la
//! session fermait malgré un browser qui lisait activement.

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

type Ws = WebSocket<TcpStream>;

/// Connexions simultanées max (handshake + auth + établies, les deux
/// listeners confondus) : borne les threads et les tentatives d'auth
/// concurrentes. Légitime = 1 agent + 1 browser + reconnexions.
const MAX_CONNECTIONS: usize = 16;
/// Canal data borné par direction. Dimensionné pour les chunks agent de
/// 8 Kio (~11 Kio de frame base64) : 256 frames ≈ 2,8 Mio d'absorption
/// de rafale pendant que le browser rend, 16 Mio au pire théorique
/// (frames de 64 Kio). Plein = backpressure, pas fermeture : la frame
/// en attente bloque la lecture de la source (pending-forward), le TCP
/// de l'émetteur se remplit et le producteur ralentit, pendant que le
/// writer du pair continue de drainer et que le contrôle passe.
const RELAY_CHANNEL_CAP: usize = 256;
/// Canal contrôle borné, drainé avant le canal data à chaque tour :
/// open/resize/close/Ctrl+C du browser et notifications internes du
/// relay (close agent, agent_offline) ne font jamais la queue derrière
/// un flood de sortie.
const CONTROL_CHANNEL_CAP: usize = 16;
/// Écriture bornée par tour de boucle : le writer est prioritaire mais
/// ne monopolise pas le thread, la lecture (Ctrl+C) reprend entre lots.
const WRITE_BATCH_FRAMES: usize = 16;
const WRITE_BATCH_BYTES: usize = 128 * 1024;
/// Lecture bornée par tour : symétrique, le writer reprend entre lots.
const READ_BATCH_FRAMES: usize = 16;
/// Poll quand un tour n'a rien fait avancer (socket bloqué, canal plein,
/// rien à lire) : borne le spin sans ajouter de latence sensible.
const POLL_SLEEP: Duration = Duration::from_millis(1);
/// Après une notification de teardown, fermeture forcée du socket du
/// pair s'il n'a pas terminé proprement sous ce délai (close jamais
/// perdu derrière un flood ou un consommateur figé).
const FORCE_CLOSE_AFTER: Duration = Duration::from_secs(2);
/// Variante agent -> browser : le browser draine d'abord la sortie en
/// file (dont la frame exit) avant l'erreur/fermeture, délai plus large.
const DRAIN_FORCE_CLOSE_AFTER: Duration = Duration::from_secs(10);
/// Tentatives d'auth max par fenêtre glissante d'une minute (global).
const MAX_AUTH_ATTEMPTS_PER_MIN: u32 = 60;

fn ws_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME))
        .max_frame_size(Some(MAX_FRAME))
        // Buffer d'écriture tungstenite borné : un lot d'écriture fait au
        // plus WRITE_BATCH_BYTES + une frame, le plafond ne doit jamais
        // être atteint en régime normal (WriteBufferFull est géré par
        // pending-write si un contrôle s'y ajoute socket bloqué).
        .write_buffer_size(64 * 1024)
        .max_write_buffer_size(256 * 1024)
}

/// État partagé d'une connexion, hors WebSocket (propriété du thread de
/// la connexion). `request_close` permet aux autres threads de couper
/// le socket sans toucher au WS.
struct Conn {
    shutdown: Option<TcpStream>,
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
    fn request_close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        if let Some(stream) = &self.shutdown {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// Message du canal contrôle : frame texte prioritaire, fermeture
/// propre demandée par le relay, ou fermeture après drainage complet
/// du canal data (agent parti : la sortie en file, dont `exit`, doit
/// arriver au browser avant l'erreur agent_offline et le close, le
/// contrôle prioritaire ne doit pas la doubler).
enum Control {
    Text(String),
    DrainThenClose(String, CloseCode, &'static str),
}

/// Fermeture après drainage en cours dans la boucle de connexion.
struct DrainClose {
    error: Option<String>,
    code: CloseCode,
    reason: &'static str,
}

impl DrainClose {
    fn agent_offline() -> Self {
        Self {
            error: Some(protocol::error_frame("agent_offline")),
            code: CloseCode::Normal,
            reason: "agent_offline",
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

/// Canaux et connexion du pair, clonés hors du verrou des slots.
#[derive(Clone)]
struct Peer<T> {
    tx: mpsc::SyncSender<String>,
    control_tx: mpsc::SyncSender<Control>,
    conn: T,
}

struct Slot<T> {
    id: u64,
    /// Génération de l'appariement courant (None = pas de pair). Deux slots
    /// ne sont pairs que si leurs générations sont égales et présentes.
    generation: Option<u64>,
    tx: mpsc::SyncSender<String>,
    control_tx: mpsc::SyncSender<Control>,
    conn: T,
}

impl<T: Clone> Slot<T> {
    fn peer(&self) -> Peer<T> {
        Peer {
            tx: self.tx.clone(),
            control_tx: self.control_tx.clone(),
            conn: self.conn.clone(),
        }
    }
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

    fn peer_of(&self, role: Role) -> Option<Peer<T>> {
        let slot = match role {
            Role::Agent => &self.agent,
            Role::Browser => &self.browser,
        };
        slot.as_ref().map(|s| s.peer())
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
    fn teardown(&mut self, role: Role, id: u64) -> Option<Peer<T>> {
        let mine = self.get(role).as_ref()?;
        if mine.id != id {
            return None;
        }
        let my_generation = mine.generation;
        *self.get(role) = None;
        let peer = self.get(role.peer()).as_mut()?;
        if my_generation.is_some() && peer.generation == my_generation {
            peer.generation = None;
            Some(peer.peer())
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

/// Envoi bloquant, phase auth uniquement (socket encore bloquant).
fn send_text_ws(ws: &mut Ws, text: &str) -> bool {
    ws.send(Message::text(text.to_string())).is_ok() && ws.flush().is_ok()
}

/// Fermeture propre par le thread propriétaire : frame close puis flush
/// borné (le socket peut être non bloquant et le pair lent), puis
/// shutdown. Les textes déjà bufferisés partent avant la frame close.
fn close_ws(ws: &mut Ws, conn: &Conn, code: CloseCode, reason: &'static str) {
    conn.closed.store(true, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        match ws.close(Some(CloseFrame {
            code,
            reason: reason.into(),
        })) {
            Ok(()) => break,
            Err(e) if is_would_block(&e) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(_) => break,
        }
    }
    let _ = ws.get_ref().shutdown(std::net::Shutdown::Both);
}

/// Lit une frame texte en respectant une échéance (auth) ; None = échec/fermeture.
fn read_text_deadline(ws: &mut Ws, deadline: Instant) -> Option<String> {
    loop {
        if Instant::now() >= deadline {
            return None;
        }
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
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => return None,
        }
    }
}

/// Résultat d'une écriture non bloquante. `Blocked` : la frame est
/// bufferisée dans tungstenite, il ne faut surtout pas la réécrire,
/// seulement retenter `flush`. `Full` : buffer tungstenite plein, la
/// frame est rendue et doit être retentée après un flush réussi.
enum WriteStep {
    Done,
    Blocked,
    Full(Message),
    Dead,
}

fn write_message(ws: &mut Ws, message: Message) -> WriteStep {
    match ws.write(message) {
        Ok(()) => WriteStep::Done,
        Err(tungstenite::Error::WriteBufferFull(message)) => WriteStep::Full(message),
        Err(e) if is_would_block(&e) => WriteStep::Blocked,
        Err(_) => WriteStep::Dead,
    }
}

fn flush_step(ws: &mut Ws) -> WriteStep {
    match ws.flush() {
        Ok(()) => WriteStep::Done,
        Err(e) if is_would_block(&e) => WriteStep::Blocked,
        Err(_) => WriteStep::Dead,
    }
}

/// Destination d'un forward : canal data ou canal contrôle du pair.
enum ForwardTarget {
    Data(mpsc::SyncSender<String>),
    Control(mpsc::SyncSender<Control>),
}

impl ForwardTarget {
    fn try_send_text(&self, text: String) -> Result<(), mpsc::TrySendError<String>> {
        match self {
            ForwardTarget::Data(tx) => tx.try_send(text),
            ForwardTarget::Control(tx) => match tx.try_send(Control::Text(text)) {
                Ok(()) => Ok(()),
                Err(mpsc::TrySendError::Full(Control::Text(t))) => Err(mpsc::TrySendError::Full(t)),
                Err(mpsc::TrySendError::Disconnected(Control::Text(t))) => {
                    Err(mpsc::TrySendError::Disconnected(t))
                }
                Err(_) => unreachable!("seul Control::Text est envoyé ici"),
            },
        }
    }
}

/// Frame lue dont le canal du pair est plein : backpressure. On cesse
/// de lire la source (son TCP se remplit, le producteur ralentit) mais
/// la boucle continue : le writer de cette connexion et le contrôle du
/// pair avancent pendant l'attente, rien n'est fermé ni perdu.
struct PendingForward {
    target: ForwardTarget,
    peer_conn: Arc<Conn>,
    text: String,
}

/// Force la fermeture du socket du pair s'il n'a pas terminé proprement
/// sous FORCE_CLOSE_AFTER après une notification de teardown.
fn schedule_force_close(conn: Arc<Conn>, after: Duration) {
    std::thread::spawn(move || {
        std::thread::sleep(after);
        if !conn.closed.load(Ordering::SeqCst) {
            conn.request_close();
        }
    });
}

/// Retire mon slot et prévient le pair de la même génération uniquement :
/// browser parti -> close prioritaire à l'agent (kill PTY) ; agent parti
/// -> agent_offline + fermeture propre du browser. Canal contrôle plein
/// ou mort, ou pair figé : fermeture forcée du socket, le close n'est
/// jamais perdu derrière un flood.
fn teardown_and_notify(shared: &Arc<Shared>, role: Role, id: u64) {
    let peer = shared.slots.lock().unwrap().teardown(role, id);
    if let Some(peer) = peer {
        let (queued, force_after) = match role {
            Role::Browser => (
                peer.control_tx
                    .try_send(Control::Text(r#"{"type":"close"}"#.to_string()))
                    .is_ok(),
                FORCE_CLOSE_AFTER,
            ),
            Role::Agent => (
                peer.control_tx
                    .try_send(Control::DrainThenClose(
                        protocol::error_frame("agent_offline"),
                        CloseCode::Normal,
                        "agent_offline",
                    ))
                    .is_ok(),
                DRAIN_FORCE_CLOSE_AFTER,
            ),
        };
        if queued {
            schedule_force_close(peer.conn, force_after);
        } else {
            peer.conn.request_close();
        }
    }
}

fn run_conn(
    mut ws: Ws,
    conn: Arc<Conn>,
    role: Role,
    origin: Origin,
    shared: Arc<Shared>,
    _permit: ConnPermit,
) {
    // Origin navigateur borné au dashboard local (non-UTF8 = refus).
    if role == Role::Browser && !origin_ok(&origin) {
        eprintln!("eve-pty-relay: origin refusée (browser)");
        close_ws(&mut ws, &conn, CloseCode::Policy, "origin");
        return;
    }
    // Plafond de tentatives d'auth par minute.
    if !shared.auth_window.lock().unwrap().allow(Instant::now()) {
        eprintln!(
            "eve-pty-relay: trop de tentatives d'auth ({})",
            role.as_str()
        );
        close_ws(&mut ws, &conn, CloseCode::Policy, "auth_rate");
        return;
    }
    // Première frame sous la deadline : auth du bon rôle, token constant-time.
    let _ = ws
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(20)));
    let first = read_text_deadline(&mut ws, Instant::now() + shared.handshake_timeout);
    let authed = first
        .as_deref()
        .map(|t| protocol::validate_auth(t, role, &shared.token).is_ok())
        .unwrap_or(false);
    if !authed {
        eprintln!("eve-pty-relay: auth refusée ({})", role.as_str());
        close_ws(&mut ws, &conn, CloseCode::Policy, "auth");
        return;
    }

    // Un seul par rôle ; appariement sous génération fraîche si pair présent.
    let id = shared.next_id.fetch_add(1, Ordering::SeqCst);
    let (tx, rx) = mpsc::sync_channel::<String>(RELAY_CHANNEL_CAP);
    let (control_tx, control_rx) = mpsc::sync_channel::<Control>(CONTROL_CHANNEL_CAP);
    {
        let mut slots = shared.slots.lock().unwrap();
        if slots.get(role).is_some() {
            drop(slots);
            eprintln!("eve-pty-relay: doublon refusé ({})", role.as_str());
            close_ws(&mut ws, &conn, CloseCode::Policy, "duplicate");
            return;
        }
        *slots.get(role) = Some(Slot {
            id,
            generation: None,
            tx,
            control_tx,
            conn: conn.clone(),
        });
        let generation = shared.next_generation.fetch_add(1, Ordering::SeqCst);
        slots.pair(generation);
    }
    eprintln!("eve-pty-relay: {} connecté", role.as_str());
    if !send_text_ws(&mut ws, &protocol::auth_ok_frame()) {
        teardown_and_notify(&shared, role, id);
        conn.request_close();
        return;
    }
    conn.touch();

    // Browser sans agent : erreur explicite puis fermeture propre.
    if role == Role::Browser && shared.slots.lock().unwrap().agent.is_none() {
        send_text_ws(&mut ws, &protocol::error_frame("agent_offline"));
        shared.slots.lock().unwrap().teardown(role, id);
        close_ws(&mut ws, &conn, CloseCode::Normal, "agent_offline");
        eprintln!("eve-pty-relay: browser fermé (agent_offline)");
        return;
    }

    // À partir d'ici : socket non bloquant, ce thread est seul
    // propriétaire du WS, aucun lock n'est tenu pendant une attente.
    if ws.get_ref().set_nonblocking(true).is_err() {
        teardown_and_notify(&shared, role, id);
        close_ws(&mut ws, &conn, CloseCode::Away, "nonblocking");
        return;
    }

    let mut pending_write: Option<Message> = None;
    let mut pending_flush = false;
    let mut pending_forward: Option<PendingForward> = None;
    let mut closing: Option<Instant> = None;
    let mut drain_close: Option<DrainClose> = None;
    // Prochaine frame data déjà retirée du canal (peek d'exactitude
    // pour savoir si la file est vraiment vide avant de fermer).
    let mut next_data: Option<String> = None;
    let mut exit_close: Option<(CloseCode, &'static str)> = None;

    'conn: loop {
        if conn.closed.load(Ordering::SeqCst) {
            break;
        }
        if conn.idle_for() > shared.idle {
            eprintln!("eve-pty-relay: idle timeout ({})", role.as_str());
            exit_close = Some((CloseCode::Away, "idle"));
            break;
        }
        let mut progress = false;

        // 1. Writer prioritaire : d'abord vider ce qui est bufferisé.
        if pending_flush {
            match flush_step(&mut ws) {
                WriteStep::Done => {
                    pending_flush = false;
                    progress = true;
                    conn.touch();
                }
                WriteStep::Blocked => {}
                _ => break 'conn,
            }
        }
        // Fermeture propre en cours : attendre le flush ou la deadline.
        if let Some(deadline) = closing {
            if !pending_flush || Instant::now() >= deadline {
                break 'conn;
            }
            std::thread::sleep(POLL_SLEEP);
            continue;
        }
        // Frame rendue par un buffer plein : la réécrire avant toute
        // autre (une seule frame en vol, le contrôle attend derrière
        // elle, jamais derrière la file data).
        if let Some(message) = pending_write.take() {
            if pending_flush {
                pending_write = Some(message);
            } else {
                match write_message(&mut ws, message) {
                    WriteStep::Done | WriteStep::Blocked => {
                        pending_flush = true;
                        progress = true;
                    }
                    WriteStep::Full(message) => {
                        pending_write = Some(message);
                        pending_flush = true;
                    }
                    WriteStep::Dead => break 'conn,
                }
            }
        }
        if pending_write.is_none() {
            // Canal contrôle avant canal data, même socket bloqué :
            // le contrôle se bufferise devant toute nouvelle data.
            for _ in 0..CONTROL_CHANNEL_CAP {
                match control_rx.try_recv() {
                    Ok(Control::Text(text)) => {
                        progress = true;
                        match write_message(&mut ws, Message::text(text)) {
                            WriteStep::Done | WriteStep::Blocked => pending_flush = true,
                            WriteStep::Full(message) => {
                                pending_write = Some(message);
                                pending_flush = true;
                                break;
                            }
                            WriteStep::Dead => break 'conn,
                        }
                    }
                    Ok(Control::DrainThenClose(error, code, reason)) => {
                        progress = true;
                        drain_close = Some(DrainClose {
                            error: Some(error),
                            code,
                            reason,
                        });
                        break;
                    }
                    Err(_) => break,
                }
            }
            // Canal data, lot borné, seulement si le socket a drainé :
            // sinon les frames restent dans le canal borné (backpressure
            // vers l'émetteur) au lieu d'empiler dans tungstenite.
            if closing.is_none() && !pending_flush && pending_write.is_none() {
                let mut frames = 0usize;
                let mut bytes = 0usize;
                while frames < WRITE_BATCH_FRAMES && bytes < WRITE_BATCH_BYTES {
                    let next = match next_data.take() {
                        Some(text) => Ok(text),
                        None => rx.try_recv(),
                    };
                    match next {
                        Ok(text) => {
                            frames += 1;
                            bytes += text.len();
                            progress = true;
                            match write_message(&mut ws, Message::text(text)) {
                                WriteStep::Done | WriteStep::Blocked => {
                                    pending_flush = true;
                                }
                                WriteStep::Full(message) => {
                                    pending_write = Some(message);
                                    pending_flush = true;
                                    break;
                                }
                                WriteStep::Dead => break 'conn,
                            }
                        }
                        Err(_) => break,
                    }
                }
            }
            // Flush du lot (contrôle et/ou data) dans le même tour.
            if pending_flush && closing.is_none() {
                match flush_step(&mut ws) {
                    WriteStep::Done => {
                        pending_flush = false;
                        progress = true;
                        conn.touch();
                    }
                    WriteStep::Blocked => {}
                    _ => break 'conn,
                }
            }
        }

        // Fermeture après drainage : file data exactement vide, rien
        // en vol, alors seulement erreur puis frame close (la sortie
        // en file, dont exit, est déjà partie devant).
        if drain_close.is_some()
            && closing.is_none()
            && pending_write.is_none()
            && !pending_flush
            && next_data.is_none()
        {
            match rx.try_recv() {
                Ok(text) => next_data = Some(text),
                Err(_) => {
                    let drain = drain_close.as_mut().unwrap();
                    if let Some(error) = drain.error.take() {
                        progress = true;
                        match write_message(&mut ws, Message::text(error)) {
                            WriteStep::Done | WriteStep::Blocked => {
                                pending_flush = true;
                            }
                            WriteStep::Full(message) => {
                                pending_write = Some(message);
                                pending_flush = true;
                            }
                            WriteStep::Dead => break 'conn,
                        }
                    } else {
                        let drain = drain_close.take().unwrap();
                        progress = true;
                        match ws.close(Some(CloseFrame {
                            code: drain.code,
                            reason: drain.reason.into(),
                        })) {
                            Ok(()) => pending_flush = false,
                            Err(e) if is_would_block(&e) => pending_flush = true,
                            Err(_) => break 'conn,
                        }
                        closing = Some(Instant::now() + FORCE_CLOSE_AFTER);
                    }
                }
            }
        }

        // 2. Forward en attente (canal du pair plein au tour précédent) :
        // retenter sans bloquer le writer ci-dessus.
        if let Some(pending) = pending_forward.take() {
            if pending.peer_conn.closed.load(Ordering::SeqCst) {
                if role == Role::Browser {
                    // Agent parti pendant la backpressure : drainer la
                    // sortie en file avant erreur/fermeture.
                    drain_close = Some(DrainClose::agent_offline());
                }
                // Browser parti : sortie abandonnée, l'agent reste
                // disponible pour un prochain browser.
                progress = true;
            } else {
                match pending.target.try_send_text(pending.text) {
                    Ok(()) => progress = true,
                    Err(mpsc::TrySendError::Full(text)) => {
                        pending_forward = Some(PendingForward { text, ..pending });
                    }
                    Err(mpsc::TrySendError::Disconnected(_)) => {
                        if role == Role::Browser {
                            drain_close = Some(DrainClose::agent_offline());
                        }
                        progress = true;
                    }
                }
            }
        }

        // 3. Lecture bornée, seulement sans forward en attente : c'est
        // la backpressure (la source ralentit via son TCP), jamais une
        // fermeture. Le writer repasse avant le prochain lot de lecture.
        if pending_forward.is_none() && closing.is_none() && drain_close.is_none() {
            for _ in 0..READ_BATCH_FRAMES {
                match ws.read() {
                    Ok(Message::Text(t)) => {
                        progress = true;
                        conn.touch();
                        let text = t.to_string();
                        if protocol::validate_forward(&text, role).is_err() {
                            eprintln!("eve-pty-relay: frame invalide ({})", role.as_str());
                            exit_close = Some((CloseCode::Policy, "invalid_frame"));
                            break 'conn;
                        }
                        let peer = shared.slots.lock().unwrap().peer_of(role.peer());
                        match peer {
                            Some(peer) => {
                                let target = if protocol::is_priority_frame(&text, role) {
                                    ForwardTarget::Control(peer.control_tx)
                                } else {
                                    ForwardTarget::Data(peer.tx)
                                };
                                match target.try_send_text(text) {
                                    Ok(()) => {}
                                    Err(mpsc::TrySendError::Full(text)) => {
                                        pending_forward = Some(PendingForward {
                                            target,
                                            peer_conn: peer.conn,
                                            text,
                                        });
                                        break;
                                    }
                                    Err(mpsc::TrySendError::Disconnected(_)) => {
                                        if role == Role::Browser {
                                            drain_close = Some(DrainClose::agent_offline());
                                            break;
                                        }
                                        // Agent sans browser : frame abandonnée.
                                    }
                                }
                            }
                            None => {
                                if role == Role::Browser {
                                    drain_close = Some(DrainClose::agent_offline());
                                    break;
                                }
                                // Agent sans browser (exit tardif) : frame abandonnée.
                            }
                        }
                    }
                    Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => {
                        progress = true;
                        conn.touch();
                        // Pong automatique bufferisé par tungstenite.
                        pending_flush = true;
                    }
                    Ok(Message::Close(_)) => {
                        let _ = flush_step(&mut ws);
                        break 'conn;
                    }
                    Ok(_) => {
                        exit_close = Some((CloseCode::Policy, "binary"));
                        break 'conn;
                    }
                    Err(e) if is_would_block(&e) => break,
                    Err(_) => break 'conn,
                }
            }
        }

        if !progress {
            std::thread::sleep(POLL_SLEEP);
        }
    }

    conn.closed.store(true, Ordering::SeqCst);
    if let Some((code, reason)) = exit_close {
        close_ws(&mut ws, &conn, code, reason);
    } else {
        let _ = ws.get_ref().shutdown(std::net::Shutdown::Both);
    }
    teardown_and_notify(&shared, role, id);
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
                shutdown: ws.get_ref().try_clone().ok(),
                last_activity: Mutex::new(Instant::now()),
                closed: AtomicBool::new(false),
            });
            run_conn(ws, conn, role, origin, shared, permit);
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

/// Résolution timer Windows à 1 ms pour ce processus : les boucles de
/// poll dorment POLL_SLEEP (1 ms) quand un tour n'avance pas, et chaque
/// aller-retour traverse deux de ces attentes (un thread par connexion).
/// Mesuré sur le PC (24/12/2026) : sleep(1 ms) réel médian 1,5 ms quand
/// la résolution système est à 0,5 ms, mais le défaut Windows est
/// 15,625 ms — sans cet appel, la latence du relay dépend des autres
/// applications qui relèvent la résolution. timeBeginPeriod est
/// par-processus depuis Windows 10 2004 ; pas de timeEndPeriod, l'OS
/// restaure à la sortie du processus.
#[cfg(windows)]
fn raise_timer_resolution() {
    #[link(name = "winmm")]
    extern "system" {
        fn timeBeginPeriod(u_period: u32) -> u32;
    }
    // SAFETY: aucun pointeur, periode constante 1 ms.
    let rc = unsafe { timeBeginPeriod(1) };
    if rc != 0 {
        eprintln!(
            "eve-pty-relay: timeBeginPeriod(1) refusé (rc={rc}), poll à la résolution système"
        );
    }
}

#[cfg(not(windows))]
fn raise_timer_resolution() {}

fn main() -> ExitCode {
    raise_timer_resolution();
    let token = match config::read_token() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("eve-pty-relay: {e}");
            return ExitCode::from(2);
        }
    };
    let browser_bind = config::addr("EVE_PTY_BROWSER_BIND", "127.0.0.1:8767");
    let agent_bind = config::addr("EVE_PTY_AGENT_BIND", "127.0.0.1:8768");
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
    // Adresses reelles apres bind (port 0 ephemere inclus) : lues par
    // les tests pour connaitre les ports attribues.
    let browser_local = browser_listener.local_addr().unwrap_or(browser_addr);
    let agent_local = agent_listener.local_addr().unwrap_or(agent_addr);
    eprintln!(
        "eve-pty-relay: browser {browser_local}, agent {agent_local}, idle {}s",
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
        let (control_tx, _control_rx) = mpsc::sync_channel(1);
        Slot {
            id,
            generation: None,
            tx,
            control_tx,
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
    fn raise_timer_resolution_idempotent() {
        // Ne doit ni paniquer ni échouer le démarrage, appels répétés compris.
        raise_timer_resolution();
        raise_timer_resolution();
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
