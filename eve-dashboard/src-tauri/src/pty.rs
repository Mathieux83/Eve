//! Proxy PTY côté Rust (point 1.3) : le frontend xterm ne voit jamais le
//! token du relay. Rust lit `pty-token.txt`, se connecte en rôle `browser`
//! au relay local `ws://127.0.0.1:8767` (aucun header Origin : client
//! non-navigateur, accepté par le relay), et relaie les frames du protocole
//! eve-pty via commandes/événements Tauri. Aucun contenu de terminal ni
//! token n'est journalisé, retourné ou émis vers le frontend.
//!
//! Slot mono-browser du relay : si une session browser existe déjà (celle
//! de Mathieux), le relay ferme avec le motif `duplicate` ; on le signale
//! honnêtement sans jamais toucher la session en place.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::Serialize;
use std::io::ErrorKind;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};
use tungstenite::Message;

use crate::{eve_dir, read_token_file};

/// Adresse du relay browser : loopback uniquement, surcharge de test par
/// `EVE_PTY_RELAY_ADDR` (validée loopback, sinon refus explicite).
pub fn relay_addr(env: Option<&str>) -> Result<String, String> {
    let raw = env
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("127.0.0.1:8767");
    let addr: std::net::SocketAddr = raw
        .parse()
        .map_err(|_| format!("adresse relay PTY illisible : {raw} (IP:port attendu)"))?;
    if !addr.ip().is_loopback() {
        return Err(format!(
            "adresse relay PTY refusée : {raw} (loopback uniquement)"
        ));
    }
    Ok(addr.to_string())
}

/// Bornes du protocole eve-pty (cols 20-300, rows 5-100).
pub fn clamp_size(cols: u32, rows: u32) -> (u16, u16) {
    (cols.clamp(20, 300) as u16, rows.clamp(5, 100) as u16)
}

/// Découpe une saisie en frames `input` : 2048 octets bruts par frame,
/// comme le frontend du template (frame JSON largement sous 65 536).
pub fn input_frames(data: &[u8]) -> Vec<String> {
    data.chunks(2048)
        .map(|chunk| {
            serde_json::json!({ "type": "input", "data_b64": STANDARD.encode(chunk) }).to_string()
        })
        .collect()
}

/// Traduction honnête des erreurs/motifs du relay (jamais de token dedans).
pub fn relay_error_detail(raw: &str) -> String {
    match raw {
        "agent_offline" => "L'agent PTY est hors ligne : le relay local répond, mais aucun agent/shell ne répond côté VM. Vérifie que l'agent tourne, puis Reconnecter.".into(),
        "duplicate" => "Slot browser du relay déjà occupé par une autre session : elle n'a pas été touchée. Ferme-la ou attends sa fin, puis Reconnecter.".into(),
        "origin" => "Le relay a refusé l'origine de la connexion.".into(),
        "" => "Le relay a fermé la connexion sans motif (token refusé ou relay arrêté).".into(),
        other => format!("Le relay a renvoyé une erreur : {}", other.chars().take(200).collect::<String>()),
    }
}

#[derive(Clone, Serialize)]
pub(crate) struct PtyEvent {
    pub(crate) generation: u64,
    pub(crate) kind: &'static str, // "status" | "output"
    pub(crate) state: Option<&'static str>,
    pub(crate) detail: Option<String>,
    pub(crate) code: Option<i32>,
    pub(crate) data_b64: Option<String>,
}

/// Sink d'événements : Tauri en production, capture en batterie de tests.
pub(crate) type PtyEmit = Arc<dyn Fn(PtyEvent) + Send + Sync>;

impl PtyEvent {
    fn status(generation: u64, state: &'static str, detail: String) -> Self {
        Self {
            generation,
            kind: "status",
            state: Some(state),
            detail: Some(detail),
            code: None,
            data_b64: None,
        }
    }
    fn output(generation: u64, data_b64: String) -> Self {
        Self {
            generation,
            kind: "output",
            state: None,
            detail: None,
            code: None,
            data_b64: Some(data_b64),
        }
    }
}

pub(crate) enum PtyCmd {
    Input(String),
    Resize(u16, u16),
    Close,
}

/// Slot de session unique : génération + canal de commandes du thread.
type PtySlot = Arc<Mutex<Option<(u64, Sender<PtyCmd>)>>>;

#[derive(Default)]
pub struct PtyState {
    inner: PtySlot,
    next_generation: AtomicU64,
}

fn emit(sink: &PtyEmit, event: PtyEvent) {
    sink(event);
}

/// Ouvre la session PTY via le proxy Rust. Retourne la génération : les
/// événements `pty-event` d'une génération périmée sont ignorés côté UI.
#[tauri::command]
pub fn pty_connect(
    app: AppHandle,
    state: State<'_, PtyState>,
    cols: u32,
    rows: u32,
) -> Result<u64, String> {
    let (cols, rows) = clamp_size(cols, rows);
    let generation = state.next_generation.fetch_add(1, Ordering::SeqCst) + 1;
    let (tx, rx) = std::sync::mpsc::channel::<PtyCmd>();
    {
        let mut slot = state
            .inner
            .lock()
            .map_err(|_| "état PTY verrouillé".to_string())?;
        if slot.is_some() {
            return Err(
                "Une session PTY est déjà ouverte dans l'app : ferme-la avant de reconnecter."
                    .into(),
            );
        }
        *slot = Some((generation, tx));
    }
    let inner = state.inner.clone();
    let sink: PtyEmit = Arc::new(move |event| {
        let _ = app.emit("pty-event", event);
    });
    std::thread::spawn(move || {
        run_pty(&sink, generation, cols, rows, rx);
        // Libère le slot seulement s'il est encore le nôtre.
        if let Ok(mut slot) = inner.lock() {
            if matches!(&*slot, Some((g, _)) if *g == generation) {
                *slot = None;
            }
        }
    });
    Ok(generation)
}

#[tauri::command]
pub fn pty_write(state: State<'_, PtyState>, data: String) -> Result<(), String> {
    send_cmd(&state, PtyCmd::Input(data))
}

#[tauri::command]
pub fn pty_resize(state: State<'_, PtyState>, cols: u32, rows: u32) -> Result<(), String> {
    let (cols, rows) = clamp_size(cols, rows);
    send_cmd(&state, PtyCmd::Resize(cols, rows))
}

#[tauri::command]
pub fn pty_disconnect(state: State<'_, PtyState>) -> Result<(), String> {
    // Fermeture volontaire : on retire le slot tout de suite (reconnexion
    // immédiate possible), le thread envoie `close` puis se termine.
    let taken = {
        let mut slot = state
            .inner
            .lock()
            .map_err(|_| "état PTY verrouillé".to_string())?;
        slot.take()
    };
    if let Some((_, tx)) = taken {
        let _ = tx.send(PtyCmd::Close);
    }
    Ok(())
}

fn send_cmd(state: &State<'_, PtyState>, cmd: PtyCmd) -> Result<(), String> {
    let slot = state
        .inner
        .lock()
        .map_err(|_| "état PTY verrouillé".to_string())?;
    match &*slot {
        Some((_, tx)) => tx.send(cmd).map_err(|_| "session PTY terminée".to_string()),
        None => Err("aucune session PTY ouverte".into()),
    }
}

fn token_path() -> std::path::PathBuf {
    if let Ok(p) = std::env::var("EVE_PTY_TOKEN_FILE") {
        if !p.trim().is_empty() {
            return std::path::PathBuf::from(p.trim());
        }
    }
    eve_dir().join("pty-token.txt")
}

pub(crate) fn run_pty(app: &PtyEmit, generation: u64, cols: u16, rows: u16, rx: Receiver<PtyCmd>) {
    emit(
        app,
        PtyEvent::status(
            generation,
            "connecting",
            "Connexion au relay local via l'app (token géré par l'app).".into(),
        ),
    );
    let token = match read_token_file(&token_path()) {
        Ok(t) => t,
        Err(e) => {
            emit(app, PtyEvent::status(generation, "error", e));
            return;
        }
    };
    let addr = match relay_addr(std::env::var("EVE_PTY_RELAY_ADDR").ok().as_deref()) {
        Ok(a) => a,
        Err(e) => {
            emit(app, PtyEvent::status(generation, "error", e));
            return;
        }
    };
    let url = format!("ws://{addr}");
    let (mut socket, _) = match tungstenite::connect(url.as_str()) {
        Ok(pair) => pair,
        Err(_) => {
            emit(app, PtyEvent::status(generation, "error",
                format!("Connexion impossible au relay local (ws://{addr}) : relay arrêté ou port injoignable.")));
            return;
        }
    };
    if let tungstenite::stream::MaybeTlsStream::Plain(stream) = socket.get_mut() {
        let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
        let _ = stream.set_nodelay(true);
    }
    // Première frame obligatoire : auth rôle browser. Le token ne quitte
    // jamais ce thread (ni log, ni événement, ni retour de commande).
    let auth = serde_json::json!({ "type": "auth", "role": "browser", "token": token }).to_string();
    drop(token);
    if socket.send(Message::Text(auth.into())).is_err() {
        emit(
            app,
            PtyEvent::status(
                generation,
                "error",
                "Envoi de l'authentification au relay impossible.".into(),
            ),
        );
        return;
    }

    // Attente auth_ok sous deadline ; une frame error/close avant = échec net.
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut authed = false;
    while Instant::now() < deadline {
        match socket.read() {
            Ok(Message::Text(text)) => {
                let frame: serde_json::Value = match serde_json::from_str(&text) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                match frame.get("type").and_then(|t| t.as_str()) {
                    Some("auth_ok") => {
                        authed = true;
                        break;
                    }
                    Some("error") => {
                        let raw = frame
                            .get("error")
                            .or_else(|| frame.get("message"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        emit(
                            app,
                            PtyEvent::status(generation, "error", relay_error_detail(raw)),
                        );
                        let _ = socket.close(None);
                        return;
                    }
                    _ => {}
                }
            }
            Ok(Message::Ping(data)) => {
                let _ = socket.send(Message::Pong(data));
            }
            Ok(Message::Close(frame)) => {
                let reason = frame.map(|f| f.reason.to_string()).unwrap_or_default();
                emit(
                    app,
                    PtyEvent::status(generation, "error", relay_error_detail(&reason)),
                );
                return;
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => {}
            Err(_) => break,
        }
    }
    if !authed {
        emit(app, PtyEvent::status(generation, "error",
            "Délai dépassé : le relay n'a pas confirmé l'authentification. Vérifie le token côté app et que le relay tourne.".into()));
        let _ = socket.close(None);
        return;
    }

    let open = serde_json::json!({ "type": "open", "cols": cols, "rows": rows }).to_string();
    if socket.send(Message::Text(open.into())).is_err() {
        emit(app, PtyEvent::status(generation, "error", "Connexion établie mais ouverture de session impossible. Reconnecter pour réessayer.".into()));
        return;
    }
    emit(
        app,
        PtyEvent::status(
            generation,
            "waiting",
            format!("Connexion établie au relay, en attente du shell ({cols}x{rows})."),
        ),
    );

    let mut ready = false;
    'session: loop {
        // Commandes frontend d'abord (Ctrl+C ne fait jamais la queue).
        loop {
            match rx.try_recv() {
                Ok(PtyCmd::Input(data)) => {
                    for frame in input_frames(data.as_bytes()) {
                        if socket.send(Message::Text(frame.into())).is_err() {
                            break 'session;
                        }
                    }
                }
                Ok(PtyCmd::Resize(c, r)) => {
                    let frame =
                        serde_json::json!({ "type": "resize", "cols": c, "rows": r }).to_string();
                    if socket.send(Message::Text(frame.into())).is_err() {
                        break 'session;
                    }
                }
                Ok(PtyCmd::Close) => {
                    let _ = socket.send(Message::Text(
                        serde_json::json!({ "type": "close" }).to_string().into(),
                    ));
                    let _ = socket.close(None);
                    emit(
                        app,
                        PtyEvent::status(generation, "closed", "Session fermée par toi.".into()),
                    );
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    let _ = socket.send(Message::Text(
                        serde_json::json!({ "type": "close" }).to_string().into(),
                    ));
                    let _ = socket.close(None);
                    return;
                }
            }
        }
        match socket.read() {
            Ok(Message::Text(text)) => {
                let frame: serde_json::Value = match serde_json::from_str(&text) {
                    Ok(v) => v,
                    Err(_) => continue 'session,
                };
                match frame.get("type").and_then(|t| t.as_str()) {
                    Some("output") => {
                        if let Some(data) = frame.get("data_b64").and_then(|v| v.as_str()) {
                            if !data.is_empty() {
                                if !ready {
                                    ready = true;
                                    emit(app, PtyEvent::status(generation, "connected",
                                        format!("Session shell réelle ouverte ({cols}x{rows}). Clique dans le terminal et tape directement.")));
                                }
                                emit(app, PtyEvent::output(generation, data.to_string()));
                            }
                        }
                    }
                    Some("exit") => {
                        let code = frame.get("code").and_then(|v| v.as_i64()).map(|c| c as i32);
                        let mut event = PtyEvent::status(generation, "closed", match code {
                            Some(c) => format!("Le shell s'est terminé (code {c}). Reconnecter rouvre une session."),
                            None => "Le shell s'est terminé. Reconnecter rouvre une session.".into(),
                        });
                        event.code = code;
                        emit(app, event);
                        let _ = socket.close(None);
                        return;
                    }
                    Some("error") => {
                        let raw = frame
                            .get("error")
                            .or_else(|| frame.get("message"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        emit(
                            app,
                            PtyEvent::status(generation, "error", relay_error_detail(raw)),
                        );
                        let _ = socket.close(None);
                        return;
                    }
                    _ => {}
                }
            }
            Ok(Message::Ping(data)) => {
                let _ = socket.send(Message::Pong(data));
            }
            Ok(Message::Close(frame)) => {
                let reason = frame.map(|f| f.reason.to_string()).unwrap_or_default();
                if ready {
                    emit(app, PtyEvent::status(generation, "error",
                        "Connexion fermée par le relay de façon inattendue. Reconnecter pour rouvrir une session.".into()));
                } else {
                    emit(
                        app,
                        PtyEvent::status(generation, "error", relay_error_detail(&reason)),
                    );
                }
                return;
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => {}
            Err(_) => break 'session,
        }
    }
    emit(
        app,
        PtyEvent::status(
            generation,
            "error",
            "Connexion au relay interrompue. Reconnecter pour rouvrir une session.".into(),
        ),
    );
    let _ = socket.close(None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adresse_relay_loopback_uniquement() {
        assert_eq!(relay_addr(None).unwrap(), "127.0.0.1:8767");
        assert_eq!(
            relay_addr(Some("127.0.0.1:9999")).unwrap(),
            "127.0.0.1:9999"
        );
        assert!(relay_addr(Some("192.168.1.10:8767")).is_err());
        assert!(relay_addr(Some("pas-une-adresse")).is_err());
    }

    #[test]
    fn dimensions_clampees_protocole() {
        assert_eq!(clamp_size(80, 24), (80, 24));
        assert_eq!(clamp_size(1, 1), (20, 5));
        assert_eq!(clamp_size(9999, 9999), (300, 100));
    }

    #[test]
    fn saisie_decoupage_frames_input() {
        assert!(input_frames(b"").is_empty());
        let frames = input_frames("echo café\n".as_bytes());
        assert_eq!(frames.len(), 1);
        let v: serde_json::Value = serde_json::from_str(&frames[0]).unwrap();
        assert_eq!(v["type"], "input");
        let decoded = STANDARD.decode(v["data_b64"].as_str().unwrap()).unwrap();
        assert_eq!(decoded, "echo café\n".as_bytes());
        // Collage long : frames ordonnées, chacune sous la borne du relay.
        let big = vec![b'a'; 5000];
        let frames = input_frames(&big);
        assert_eq!(frames.len(), 3);
        assert!(frames.iter().all(|f| f.len() < 65_536));
    }

    #[test]
    fn erreurs_relay_traduites_sans_secret() {
        assert!(relay_error_detail("agent_offline").contains("hors ligne"));
        assert!(relay_error_detail("duplicate").contains("déjà occupé"));
        assert!(relay_error_detail("duplicate").contains("pas été touchée"));
        assert!(!relay_error_detail("").is_empty());
    }
}
