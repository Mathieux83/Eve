//! eve-pty-relay (PC) : relais WebSocket browser <-> agent PTY.
//! Écoute browser en local et agent sur le tailnet, valide chaque frame,
//! forward sans jamais logger token ni contenu. Un agent, un browser max.

use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use eve_pty::config;
use eve_pty::protocol::{self, Role, MAX_FRAME};
use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::protocol::{frame::coding::CloseCode, CloseFrame, WebSocketConfig};
use tungstenite::{accept_hdr_with_config, Message, WebSocket};

const AUTH_DEADLINE: Duration = Duration::from_secs(5);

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

struct Slot {
    id: u64,
    tx: mpsc::Sender<String>,
    conn: Arc<Conn>,
}

#[derive(Default)]
struct Slots {
    agent: Option<Slot>,
    browser: Option<Slot>,
}

impl Slots {
    fn get(&mut self, role: Role) -> &mut Option<Slot> {
        match role {
            Role::Agent => &mut self.agent,
            Role::Browser => &mut self.browser,
        }
    }
}

struct Shared {
    slots: Mutex<Slots>,
    token: String,
    idle: Duration,
    next_id: AtomicU64,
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

fn run_conn(conn: Arc<Conn>, role: Role, origin: Option<String>, shared: Arc<Shared>) {
    // Origin navigateur borné au dashboard local.
    if role == Role::Browser && !protocol::origin_allowed(origin.as_deref()) {
        eprintln!("eve-pty-relay: origin refusée (browser)");
        conn.close_with(CloseCode::Policy, "origin");
        return;
    }
    // Première frame sous 5 s : auth du bon rôle, token constant-time.
    let _ = conn
        .ws
        .lock()
        .unwrap()
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(20)));
    let first = read_text_deadline(&conn, Instant::now() + AUTH_DEADLINE);
    let authed = first
        .as_deref()
        .map(|t| protocol::validate_auth(t, role, &shared.token).is_ok())
        .unwrap_or(false);
    if !authed {
        eprintln!("eve-pty-relay: auth refusée ({})", role.as_str());
        conn.close_with(CloseCode::Policy, "auth");
        return;
    }

    // Un seul par rôle.
    let id = shared.next_id.fetch_add(1, Ordering::SeqCst);
    let (tx, rx) = mpsc::channel::<String>();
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
            tx,
            conn: conn.clone(),
        });
    }
    eprintln!("eve-pty-relay: {} connecté", role.as_str());
    conn.send_text(&protocol::auth_ok_frame());

    // Browser sans agent : erreur explicite puis fermeture propre.
    if role == Role::Browser {
        let agent_present = shared.slots.lock().unwrap().agent.is_some();
        if !agent_present {
            conn.send_text(&protocol::error_frame("agent_offline"));
            release(&shared, role, id);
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
                let peer_tx = {
                    let mut slots = shared.slots.lock().unwrap();
                    slots.get(role.peer()).as_ref().map(|s| s.tx.clone())
                };
                match peer_tx {
                    Some(tx) => {
                        if tx.send(text).is_err() && role == Role::Browser {
                            conn.send_text(&protocol::error_frame("agent_offline"));
                            conn.close_with(CloseCode::Normal, "agent_offline");
                            break;
                        }
                    }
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
    release(&shared, role, id);
    // Prévenir le pair : browser parti -> close à l'agent (kill PTY) ;
    // agent parti -> agent_offline + fermeture du browser.
    let peer = {
        let mut slots = shared.slots.lock().unwrap();
        slots
            .get(role.peer())
            .as_ref()
            .map(|s| (s.tx.clone(), s.conn.clone()))
    };
    if let Some((tx, peer_conn)) = peer {
        match role {
            Role::Browser => {
                let _ = tx.send(r#"{"type":"close"}"#.to_string());
            }
            Role::Agent => {
                let _ = tx.send(protocol::error_frame("agent_offline"));
                std::thread::sleep(Duration::from_millis(50));
                peer_conn.close_with(CloseCode::Normal, "agent_offline");
            }
        }
    }
    let _ = writer.join();
    eprintln!("eve-pty-relay: {} déconnecté", role.as_str());
}

fn release(shared: &Shared, role: Role, id: u64) {
    let mut slots = shared.slots.lock().unwrap();
    let slot = slots.get(role);
    if slot.as_ref().map(|s| s.id) == Some(id) {
        *slot = None;
    }
}

fn accept_loop(listener: TcpListener, role: Role, shared: Arc<Shared>) {
    for stream in listener.incoming() {
        let stream = match stream {
            Ok(s) => s,
            Err(_) => continue,
        };
        let _ = stream.set_read_timeout(Some(AUTH_DEADLINE));
        let _ = stream.set_write_timeout(Some(AUTH_DEADLINE));
        let _ = stream.set_nodelay(true);
        let origin_cell: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let origin_cb = origin_cell.clone();
        let callback = move |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
            if let Some(v) = req.headers().get("origin") {
                if let Ok(s) = v.to_str() {
                    *origin_cb.lock().unwrap() = Some(s.to_string());
                }
            }
            Ok(resp)
        };
        // Handshake borné par le read timeout du socket (5 s).
        match accept_hdr_with_config(stream, callback, Some(ws_config())) {
            Ok(ws) => {
                let origin = origin_cell.lock().unwrap().clone();
                let conn = Arc::new(Conn {
                    ws: Mutex::new(ws),
                    last_activity: Mutex::new(Instant::now()),
                    closed: AtomicBool::new(false),
                });
                let shared = shared.clone();
                std::thread::spawn(move || run_conn(conn, role, origin, shared));
            }
            Err(_) => eprintln!("eve-pty-relay: handshake refusé ({})", role.as_str()),
        }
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
    let browser_listener = match TcpListener::bind(&browser_bind) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("eve-pty-relay: bind browser {browser_bind} impossible: {e}");
            return ExitCode::from(2);
        }
    };
    let agent_listener = match TcpListener::bind(&agent_bind) {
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
        next_id: AtomicU64::new(1),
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
