//! Client WebSocket du chat intégré (v3) : thread synchrone connecté au
//! serveur Eve Chat v2 avec le rôle client de l'utilisateur (ADR 0002).
//! Le token est lu depuis token.txt et n'est jamais journalisé.
//! Aucune file de renvoi automatique : un envoi qui échoue est signalé
//! (SendFailed) et l'utilisateur décide de renvoyer.

use crate::data::{
    build_eve_command_cancel_envelope, build_eve_command_envelope, build_eve_file_write_envelope,
    build_msg_envelope, build_typing_envelope, parse_ws_envelope, resolve_host, WsEvent,
};
use std::io::ErrorKind;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;
use tungstenite::client::IntoClientRequest;
use tungstenite::Message;

pub enum ChatEvent {
    Connected,
    Disconnected,
    Ws(WsEvent),
    SendFailed { id: String },
}

pub enum ChatCmd {
    Send {
        id: String,
        ts: String,
        text: String,
    },
    Typing,
    EveFileWrite {
        id: String,
        path_key: String,
        content: String,
        base_sha256: String,
    },
    EveCommand {
        id: String,
        cmd: String,
    },
    /// Arret de la commande VM `id` en cours (bouton Arrêter).
    /// Meme id que la commande : un SendFailed pendant l'arret
    /// signale l'annulation non partie, pas la commande.
    EveCommandCancel {
        id: String,
    },
}

/// Hôte du serveur Eve Chat : `EVE_CONSOLE_WS_HOST` lu aussi en
/// release (configuration d'installation, ex. IP Tailscale du PC
/// en production), défaut local 127.0.0.1:8765.
fn ws_host_from(raw: Option<&str>) -> String {
    resolve_host(raw, 8765)
}

fn ws_host() -> String {
    // Processus, sinon HKCU\Environment (Explorer anterieur aux variables User).
    ws_host_from(crate::user_env::user_env_var("EVE_CONSOLE_WS_HOST").as_deref())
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

fn read_token() -> Option<String> {
    // T16 : token migrant, résolu à chaque reconnexion
    // (EVE_DATA_DIR / ProgramData / historique).
    std::fs::read_to_string(crate::data_path("token.txt"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Lance le thread chat. Retourne (événements, commandes sortantes).
pub fn spawn_chat(ctx: eframe::egui::Context) -> (Receiver<ChatEvent>, Sender<ChatCmd>) {
    let (event_tx, event_rx) = std::sync::mpsc::channel::<ChatEvent>();
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<ChatCmd>();
    std::thread::spawn(move || {
        chat_loop(event_tx, cmd_rx, ctx);
    });
    (event_rx, cmd_tx)
}

fn fail_pending(cmd_rx: &Receiver<ChatCmd>, event_tx: &Sender<ChatEvent>) {
    while let Ok(cmd) = cmd_rx.try_recv() {
        match cmd {
            ChatCmd::Send { id, .. }
            | ChatCmd::EveFileWrite { id, .. }
            | ChatCmd::EveCommand { id, .. }
            | ChatCmd::EveCommandCancel { id } => {
                let _ = event_tx.send(ChatEvent::SendFailed { id });
            }
            ChatCmd::Typing => {}
        }
    }
}

fn chat_loop(event_tx: Sender<ChatEvent>, cmd_rx: Receiver<ChatCmd>, ctx: eframe::egui::Context) {
    let mut backoff = Duration::from_secs(1);
    loop {
        fail_pending(&cmd_rx, &event_tx);
        let token = match read_token() {
            Some(t) => t,
            None => {
                let _ = event_tx.send(ChatEvent::Disconnected);
                ctx.request_repaint();
                std::thread::sleep(Duration::from_secs(3));
                continue;
            }
        };
        let connected = ws_request(&ws_host(), &token)
            .and_then(|req| tungstenite::connect(req).map_err(|e| e.to_string()));
        match connected {
            Ok((mut socket, _)) => {
                backoff = Duration::from_secs(1);
                if let tungstenite::stream::MaybeTlsStream::Plain(stream) = socket.get_mut() {
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                }
                let _ = event_tx.send(ChatEvent::Connected);
                ctx.request_repaint();
                'connected: loop {
                    while let Ok(cmd) = cmd_rx.try_recv() {
                        let (json, send_id) = match &cmd {
                            ChatCmd::Send { id, ts, text } => {
                                (build_msg_envelope(id, ts, text), Some(id.clone()))
                            }
                            ChatCmd::Typing => (build_typing_envelope(), None),
                            ChatCmd::EveFileWrite {
                                id,
                                path_key,
                                content,
                                base_sha256,
                            } => (
                                build_eve_file_write_envelope(id, path_key, content, base_sha256),
                                Some(id.clone()),
                            ),
                            ChatCmd::EveCommand { id, cmd } => {
                                (build_eve_command_envelope(id, cmd), Some(id.clone()))
                            }
                            ChatCmd::EveCommandCancel { id } => {
                                (build_eve_command_cancel_envelope(id), Some(id.clone()))
                            }
                        };
                        if socket.send(Message::Text(json.into())).is_err() {
                            if let Some(id) = send_id {
                                let _ = event_tx.send(ChatEvent::SendFailed { id });
                            }
                            break 'connected;
                        }
                    }
                    match socket.read() {
                        Ok(Message::Text(text)) => {
                            if let Ok(ev) = parse_ws_envelope(&text) {
                                let _ = event_tx.send(ChatEvent::Ws(ev));
                            }
                            ctx.request_repaint();
                        }
                        Ok(Message::Ping(data)) => {
                            let _ = socket.send(Message::Pong(data));
                        }
                        Ok(Message::Close(_)) => break 'connected,
                        Ok(_) => {}
                        Err(tungstenite::Error::Io(e))
                            if e.kind() == ErrorKind::WouldBlock
                                || e.kind() == ErrorKind::TimedOut =>
                        {
                            continue 'connected;
                        }
                        Err(_) => break 'connected,
                    }
                }
                let _ = event_tx.send(ChatEvent::Disconnected);
                ctx.request_repaint();
            }
            Err(_) => {
                let _ = event_tx.send(ChatEvent::Disconnected);
                ctx.request_repaint();
            }
        }
        std::thread::sleep(backoff);
        backoff = (backoff * 2).min(Duration::from_secs(10));
    }
}

#[cfg(test)]
mod tests {
    use super::{ws_host_from, ws_request};

    #[test]
    fn ws_request_header_bearer_url_sans_token() {
        let req = ws_request("127.0.0.1:8765", "tok").unwrap();
        assert_eq!(req.headers().get("authorization").unwrap(), "Bearer tok");
        assert_eq!(req.uri().to_string(), "ws://127.0.0.1:8765/?role=client");
        assert!(!req.uri().to_string().contains("tok"));
    }

    #[test]
    fn ws_host_defaut_local_et_env_release() {
        assert_eq!(ws_host_from(None), "127.0.0.1:8765");
        assert_eq!(ws_host_from(Some("192.0.2.10")), "192.0.2.10:8765");
        assert_eq!(ws_host_from(Some("192.0.2.10:9000")), "192.0.2.10:9000");
        assert_eq!(ws_host_from(Some("invalide:0")), "127.0.0.1:8765");
    }
}
