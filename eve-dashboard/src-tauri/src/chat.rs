//! Client chat Eve Chat côté Rust (point 1.4), même protocole que la v5
//! (`chat_ws.rs`) : WebSocket rôle `client`, token lu dans le fichier
//! migrant `token.txt` (ProgramData/Public), présenté en header
//! Bearer et jamais exposé au frontend ni journalisé.
//! Enveloppes serveur : `history`, `msg`, `presence`, `typing`.
//! Reconnexion automatique avec backoff 1 s -> 10 s comme la v5 ; aucun
//! renvoi automatique d'un message échoué (signalé `send_failed`).

use serde::Serialize;
use std::io::ErrorKind;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};
use tungstenite::client::IntoClientRequest;
use tungstenite::Message;

use crate::{data_path, now_rfc3339_utc, read_token_file};

/// Nom d'expéditeur utilisateur : `EVE_USER_NAME` validé comme le commun
/// Eve Chat (1-32 car. alphanumériques `-_.`, sinon `user`, jamais `system`).
pub fn user_name(env: Option<&str>) -> String {
    match env.map(str::trim) {
        Some(name)
            if !name.is_empty()
                && name.chars().count() <= 32
                && name != "system"
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) =>
        {
            name.to_string()
        }
        _ => "user".into(),
    }
}

/// `from` désigne-t-il Eve ? Tout expéditeur connu autre que l'utilisateur
/// et `system` (même règle que `is_agent_sender` du commun Eve Chat).
pub fn from_eve(from: &str, user: &str) -> bool {
    !from.is_empty() && from != "system" && from != user && from != "user"
}

/// Cibles du serveur chat : surcharge runtime EVE_CONSOLE_WS_HOST /
/// EVE_CHAT_WS_HOST, sinon loopback d abord puis la cible tailnet injectee
/// au build (EVE_CHAT_WS_HOST, jamais en dur dans le depot) si presente :
/// le serveur de production ecoute sur le tailnet uniquement.
const BUILD_CHAT_WS_HOST: Option<&str> = option_env!("EVE_CHAT_WS_HOST");

pub fn chat_hosts(env: Option<&str>, build_host: Option<&str>) -> Vec<String> {
    let normalize = |raw: &str| -> Option<String> {
        let host = raw
            .trim()
            .strip_prefix("ws://")
            .or_else(|| raw.trim().strip_prefix("http://"))
            .unwrap_or(raw.trim())
            .trim_end_matches("/");
        let valid = !host.is_empty()
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == ':');
        if !valid {
            return None;
        }
        Some(if host.contains(":") {
            host.to_string()
        } else {
            format!("{host}:8765")
        })
    };
    if let Some(host) = env.and_then(normalize) {
        return vec![host];
    }
    let mut hosts = vec!["127.0.0.1:8765".to_string()];
    if let Some(host) = build_host.and_then(normalize) {
        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    hosts
}

#[derive(Clone, Serialize)]
pub struct ChatMessage {
    pub id: String,
    pub from_eve: bool,
    pub from: String,
    pub ts: Option<String>,
    pub text: String,
}

#[derive(Clone, Serialize)]
pub(crate) struct ChatEvent {
    pub(crate) generation: u64,
    pub(crate) kind: &'static str, // status | history | msg | presence | typing | send_ok | send_failed
    pub(crate) state: Option<&'static str>,
    pub(crate) detail: Option<String>,
    pub(crate) messages: Option<Vec<ChatMessage>>,
    pub(crate) message: Option<ChatMessage>,
    pub(crate) eve: Option<bool>,
    pub(crate) client: Option<bool>,
    pub(crate) id: Option<String>,
}

/// Sink d'événements : Tauri en production, capture en batterie de tests.
pub(crate) type ChatEmit = Arc<dyn Fn(ChatEvent) + Send + Sync>;

impl ChatEvent {
    fn new(generation: u64, kind: &'static str) -> Self {
        Self {
            generation,
            kind,
            state: None,
            detail: None,
            messages: None,
            message: None,
            eve: None,
            client: None,
            id: None,
        }
    }
}

/// Parse une enveloppe serveur vers un événement frontend. Les types
/// inconnus (status bridge, résultats panneau/commandes VM) sont ignorés :
/// le prototype ne branche que le chat.
pub(crate) fn parse_envelope(generation: u64, json: &str, user: &str) -> Option<ChatEvent> {
    let raw: serde_json::Value = serde_json::from_str(json).ok()?;
    let to_msg = |v: &serde_json::Value| -> Option<ChatMessage> {
        let id = v.get("id")?.as_str().filter(|s| !s.is_empty())?.to_string();
        let text = v.get("text")?.as_str()?.to_string();
        let from = v
            .get("from")?
            .as_str()
            .filter(|s| !s.is_empty() && *s != "system")?
            .to_string();
        Some(ChatMessage {
            id,
            from_eve: from_eve(&from, user),
            from,
            ts: v.get("ts").and_then(|t| t.as_str()).map(str::to_string),
            text,
        })
    };
    match raw.get("type")?.as_str()? {
        "history" => {
            let messages = raw
                .get("messages")?
                .as_array()?
                .iter()
                .filter_map(to_msg)
                .collect();
            let mut event = ChatEvent::new(generation, "history");
            event.messages = Some(messages);
            Some(event)
        }
        "msg" => {
            let mut event = ChatEvent::new(generation, "msg");
            event.message = Some(to_msg(&raw)?);
            Some(event)
        }
        "presence" => {
            let mut event = ChatEvent::new(generation, "presence");
            event.eve = Some(raw.get("eve")?.as_bool()?);
            event.client = Some(raw.get("client")?.as_bool()?);
            Some(event)
        }
        "typing" => {
            let from = raw.get("from").and_then(|v| v.as_str()).unwrap_or("");
            if from_eve(from, user) {
                Some(ChatEvent::new(generation, "typing"))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Enveloppe `msg` sortante (rôle client : le serveur attribue l'expéditeur).
pub fn build_msg_envelope(id: &str, ts: &str, user: &str, text: &str) -> String {
    serde_json::json!({ "type": "msg", "id": id, "ts": ts, "from": user, "text": text }).to_string()
}

/// Id de message au format UUID : le serveur réécrit tout id non-UUID,
/// l'écho local doit garder l'identité du message persisté.
pub(crate) fn new_message_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub(crate) enum ChatCmd {
    Send { id: String, text: String },
    Typing,
    Close,
}

/// Slot de session unique : génération + canal de commandes du thread.
type ChatSlot = Arc<Mutex<Option<(u64, Sender<ChatCmd>)>>>;

#[derive(Default)]
pub struct ChatState {
    inner: ChatSlot,
    next_generation: AtomicU64,
}

fn emit(sink: &ChatEmit, event: ChatEvent) {
    sink(event);
}

fn status_event(generation: u64, state: &'static str, detail: String) -> ChatEvent {
    let mut event = ChatEvent::new(generation, "status");
    event.state = Some(state);
    event.detail = Some(detail);
    event
}

/// Démarre le client chat (thread + reconnexion auto). Idempotent par
/// génération : un second appel sans déconnexion est refusé honnêtement.
#[tauri::command]
pub fn chat_connect(app: AppHandle, state: State<'_, ChatState>) -> Result<u64, String> {
    let generation = state.next_generation.fetch_add(1, Ordering::SeqCst) + 1;
    let (tx, rx) = std::sync::mpsc::channel::<ChatCmd>();
    {
        let mut slot = state
            .inner
            .lock()
            .map_err(|_| "état chat verrouillé".to_string())?;
        if slot.is_some() {
            return Err("Chat déjà connecté ou en reconnexion dans l'app.".into());
        }
        *slot = Some((generation, tx));
    }
    let inner = state.inner.clone();
    let sink: ChatEmit = Arc::new(move |event| {
        let _ = app.emit("chat-event", event);
    });
    std::thread::spawn(move || {
        run_chat(&sink, generation, rx);
        if let Ok(mut slot) = inner.lock() {
            if matches!(&*slot, Some((g, _)) if *g == generation) {
                *slot = None;
            }
        }
    });
    Ok(generation)
}

/// Envoie un message. Retourne son id (écho local côté UI, confirmé par le
/// serveur via l'enveloppe `msg` rediffusée ou signalé `send_failed`).
#[tauri::command]
pub fn chat_send(state: State<'_, ChatState>, text: String) -> Result<String, String> {
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err("message vide refusé".into());
    }
    if text.chars().count() > 4000 {
        return Err("message trop long (4000 caractères max)".into());
    }
    let id = new_message_id();
    send_cmd(
        &state,
        ChatCmd::Send {
            id: id.clone(),
            text,
        },
    )?;
    Ok(id)
}

#[tauri::command]
pub fn chat_typing(state: State<'_, ChatState>) -> Result<(), String> {
    send_cmd(&state, ChatCmd::Typing)
}

#[tauri::command]
pub fn chat_disconnect(state: State<'_, ChatState>) -> Result<(), String> {
    let taken = {
        let mut slot = state
            .inner
            .lock()
            .map_err(|_| "état chat verrouillé".to_string())?;
        slot.take()
    };
    if let Some((_, tx)) = taken {
        let _ = tx.send(ChatCmd::Close);
    }
    Ok(())
}

fn send_cmd(state: &State<'_, ChatState>, cmd: ChatCmd) -> Result<(), String> {
    let slot = state
        .inner
        .lock()
        .map_err(|_| "état chat verrouillé".to_string())?;
    match &*slot {
        Some((_, tx)) => tx.send(cmd).map_err(|_| "client chat terminé".to_string()),
        None => Err("chat non connecté".into()),
    }
}

/// Requete de handshake : token en header Authorization Bearer,
/// jamais dans l'URL (le serveur refuse le token en query).
fn ws_request(host: &str, token: &str) -> Result<tungstenite::http::Request<()>, String> {
    let url = format!("ws://{host}/?role=client");
    let mut req = url
        .as_str()
        .into_client_request()
        .map_err(|e| e.to_string())?;
    let value = format!("Bearer {token}")
        .parse()
        .map_err(|_| "token invalide pour le header".to_string())?;
    req.headers_mut().insert("authorization", value);
    Ok(req)
}

pub(crate) fn run_chat(app: &ChatEmit, generation: u64, rx: Receiver<ChatCmd>) {
    let user = user_name(std::env::var("EVE_USER_NAME").ok().as_deref());
    let mut backoff = Duration::from_secs(1);
    'reconnect: loop {
        // Commandes en attente pendant une coupure : échec signalé, jamais
        // de renvoi automatique (même contrat que la v5).
        loop {
            match rx.try_recv() {
                Ok(ChatCmd::Send { id, .. }) => {
                    let mut event = ChatEvent::new(generation, "send_failed");
                    event.id = Some(id);
                    emit(app, event);
                }
                Ok(ChatCmd::Typing) => {}
                Ok(ChatCmd::Close) => {
                    emit(
                        app,
                        status_event(
                            generation,
                            "disconnected",
                            "Chat déconnecté par toi.".into(),
                        ),
                    );
                    return;
                }
                Err(_) => break,
            }
        }
        let token = match read_token_file(&data_path("token.txt")) {
            Ok(t) => t,
            Err(e) => {
                emit(app, status_event(generation, "error", e));
                if wait_or_close(app, generation, &rx, Duration::from_secs(3)) {
                    emit(
                        app,
                        status_event(
                            generation,
                            "disconnected",
                            "Chat déconnecté par toi.".into(),
                        ),
                    );
                    return;
                }
                continue 'reconnect;
            }
        };
        let hosts = chat_hosts(
            std::env::var("EVE_CONSOLE_WS_HOST")
                .ok()
                .or_else(|| std::env::var("EVE_CHAT_WS_HOST").ok())
                .as_deref(),
            BUILD_CHAT_WS_HOST,
        );
        let mut connected = None;
        for host in &hosts {
            // Token en header Bearer, rôle client en query (non secret).
            let attempt = ws_request(host, &token)
                .and_then(|req| tungstenite::connect(req).map_err(|e| e.to_string()));
            if let Ok((socket, _)) = attempt {
                connected = Some((socket, host.clone()));
                break;
            }
        }
        drop(token);
        let (mut socket, _host) = match connected {
            Some(pair) => pair,
            None => {
                emit(
                    app,
                    status_event(
                        generation,
                        "disconnected",
                        "Serveur Eve Chat injoignable : reconnexion automatique en cours.".into(),
                    ),
                );
                if wait_or_close(app, generation, &rx, backoff) {
                    emit(
                        app,
                        status_event(
                            generation,
                            "disconnected",
                            "Chat déconnecté par toi.".into(),
                        ),
                    );
                    return;
                }
                backoff = (backoff * 2).min(Duration::from_secs(10));
                continue 'reconnect;
            }
        };
        backoff = Duration::from_secs(1);
        if let tungstenite::stream::MaybeTlsStream::Plain(stream) = socket.get_mut() {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            let _ = stream.set_nodelay(true);
        }
        emit(
            app,
            status_event(
                generation,
                "connected",
                "Chat connecté (token géré par l'app).".into(),
            ),
        );
        'connected: loop {
            loop {
                match rx.try_recv() {
                    Ok(ChatCmd::Send { id, text }) => {
                        let json = build_msg_envelope(&id, &now_rfc3339_utc(), &user, &text);
                        if socket.send(Message::Text(json.into())).is_err() {
                            let mut event = ChatEvent::new(generation, "send_failed");
                            event.id = Some(id);
                            emit(app, event);
                            break 'connected;
                        }
                        // Le serveur ne rediffuse jamais l'écho à l'émetteur :
                        // send_ok (écriture socket réussie) confirme l'envoi.
                        let mut event = ChatEvent::new(generation, "send_ok");
                        event.id = Some(id);
                        emit(app, event);
                    }
                    Ok(ChatCmd::Typing) => {
                        let json =
                            serde_json::json!({ "type": "typing", "from": user }).to_string();
                        if socket.send(Message::Text(json.into())).is_err() {
                            break 'connected;
                        }
                    }
                    Ok(ChatCmd::Close) => {
                        let _ = socket.close(None);
                        emit(
                            app,
                            status_event(
                                generation,
                                "disconnected",
                                "Chat déconnecté par toi.".into(),
                            ),
                        );
                        return;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        let _ = socket.close(None);
                        return;
                    }
                }
            }
            match socket.read() {
                Ok(Message::Text(text)) => {
                    if let Some(event) = parse_envelope(generation, &text, &user) {
                        emit(app, event);
                    }
                }
                Ok(Message::Ping(data)) => {
                    let _ = socket.send(Message::Pong(data));
                }
                Ok(Message::Close(_)) => break 'connected,
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => {}
                Err(_) => break 'connected,
            }
        }
        emit(
            app,
            status_event(
                generation,
                "disconnected",
                "Connexion chat coupée : reconnexion automatique en cours.".into(),
            ),
        );
        if wait_or_close(app, generation, &rx, backoff) {
            emit(
                app,
                status_event(
                    generation,
                    "disconnected",
                    "Chat déconnecté par toi.".into(),
                ),
            );
            return;
        }
        backoff = (backoff * 2).min(Duration::from_secs(10));
    }
}

/// Attend `delay` en écoutant un éventuel Close. Vrai = fermeture demandée.
/// Les envois pendant l'attente sont signalés en échec (pas de file cachée).
fn wait_or_close(app: &ChatEmit, generation: u64, rx: &Receiver<ChatCmd>, delay: Duration) -> bool {
    match rx.recv_timeout(delay) {
        Ok(ChatCmd::Close) => true,
        Ok(ChatCmd::Send { id, .. }) => {
            let mut event = ChatEvent::new(generation, "send_failed");
            event.id = Some(id);
            emit(app, event);
            false
        }
        Ok(ChatCmd::Typing) => false,
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ws_request_header_bearer_url_sans_token() {
        let req = ws_request("127.0.0.1:8765", "tok").unwrap();
        assert_eq!(req.headers().get("authorization").unwrap(), "Bearer tok");
        assert_eq!(req.uri().to_string(), "ws://127.0.0.1:8765/?role=client");
        assert!(!req.uri().to_string().contains("tok"));
    }

    #[test]
    fn nom_utilisateur_valide_comme_commun() {
        assert_eq!(user_name(None), "user");
        assert_eq!(user_name(Some(" Mathieux ")), "Mathieux");
        assert_eq!(user_name(Some("system")), "user");
        assert_eq!(user_name(Some("nom avec espaces")), "user");
    }

    #[test]
    fn expediteur_eve_ou_utilisateur() {
        assert!(from_eve("agent", "user"));
        assert!(from_eve("Eve", "Mathieux"));
        assert!(!from_eve("user", "user"));
        assert!(!from_eve("Mathieux", "Mathieux"));
        assert!(!from_eve("system", "user"));
        assert!(!from_eve("", "user"));
    }

    #[test]
    fn cibles_chat_loopback_puis_tailnet() {
        // Sans build ni env : loopback seul. Cible tailnet fictive injectee.
        assert_eq!(chat_hosts(None, None), vec!["127.0.0.1:8765"]);
        assert_eq!(
            chat_hosts(None, Some("192.0.2.10")),
            vec!["127.0.0.1:8765", "192.0.2.10:8765"]
        );
        assert_eq!(
            chat_hosts(Some("192.0.2.10"), None),
            vec!["192.0.2.10:8765"]
        );
        assert_eq!(
            chat_hosts(Some("ws://192.0.2.10:9000/"), None),
            vec!["192.0.2.10:9000"]
        );
        assert_eq!(
            chat_hosts(Some("hote/invalide"), Some("192.0.2.10")),
            vec!["127.0.0.1:8765", "192.0.2.10:8765"]
        );
    }

    #[test]
    fn enveloppes_history_msg_presence_typing() {
        let history = parse_envelope(7,
            r#"{"type":"history","messages":[{"type":"msg","id":"1","ts":"2026-12-24T16:00:00+01:00","from":"user","text":"yo"},{"type":"msg","id":"2","ts":"2026-12-24T16:01:00+01:00","from":"agent","text":"re"}]}"#,
            "user").expect("history");
        assert_eq!(history.kind, "history");
        let msgs = history.messages.unwrap();
        assert_eq!(msgs.len(), 2);
        assert!(!msgs[0].from_eve);
        assert!(msgs[1].from_eve);

        let msg = parse_envelope(7,
            r#"{"type":"msg","id":"3","ts":"2026-12-24T16:02:00+01:00","from":"agent","text":"ok"}"#,
            "user").expect("msg");
        assert_eq!(msg.message.unwrap().text, "ok");

        let presence = parse_envelope(
            7,
            r#"{"type":"presence","eve":true,"client":false}"#,
            "user",
        )
        .expect("presence");
        assert_eq!(presence.eve, Some(true));
        assert_eq!(presence.client, Some(false));

        assert!(parse_envelope(7, r#"{"type":"typing","from":"agent"}"#, "user").is_some());
        assert!(parse_envelope(7, r#"{"type":"typing","from":"user"}"#, "user").is_none());
        assert!(parse_envelope(7, r#"{"type":"status","agents":[]}"#, "user").is_none());
        assert!(parse_envelope(7, "pas du json", "user").is_none());
    }

    #[test]
    fn enveloppe_msg_sortante_sans_token() {
        let json = build_msg_envelope("id-1", "2026-12-24T15:00:00.000Z", "user", "salut café");
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["type"], "msg");
        assert_eq!(v["text"], "salut café");
        assert!(v.get("token").is_none());
    }
}
