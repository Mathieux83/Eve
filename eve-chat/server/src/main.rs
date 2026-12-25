//! eve-chat-server — serveur WebSocket Eve Chat v2.
//!
//! Écoute sur EVE_CHAT_BIND (défaut local 127.0.0.1:8765 ; poser
//! l'IP Tailscale du PC pour l'accès distant), authentifie par
//! token, persiste chaque message
//! dans chat.jsonl et rediffuse aux autres pairs connectés.

use eve_chat_common::{
    agent_name, bearer_token_ok, bind_error_retryable, chat_log_path, env_token, eve_commands_path,
    eve_info_path, eve_system_path, log_file_configured, resolve_bind, server_log_path,
    status_path, token_candidate_paths, token_path, user_name, BindRetry, Envelope, Msg,
    STATUS_PENDING,
};
use futures_util::{SinkExt, StreamExt};
use rand::RngCore;
use std::collections::HashMap;
use std::io::Write;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::Message;

mod command;
mod conn;
mod file_write;
mod persist;
mod roles;
mod session;
#[cfg(test)]
mod tests;
mod token;

pub(crate) use command::*;
pub(crate) use conn::*;
pub(crate) use file_write::*;
pub(crate) use persist::*;
pub(crate) use roles::*;
pub(crate) use session::*;
pub(crate) use token::*;

struct Shared {
    history: Mutex<Vec<Msg>>,
    presence: Mutex<(usize, usize)>, // (clients, bridges)
    tx: broadcast::Sender<Fanout>,
    token: String,
    user_name: String,
    agent_name: String,
    /// Demandes eve_file_write en attente : id -> connexion emettrice,
    /// pour relayer le resultat a l'app emettrice seule (F3a).
    pending_writes: Mutex<HashMap<String, u64>>,
    /// Commandes eve_command en attente : id -> emettrice + cmd,
    /// pour relayer le resultat a l'app emettrice seule et
    /// historiser la cmd d'origine (F3b).
    pending_commands: Mutex<HashMap<String, PendingCommand>>,
    /// Serialise les reecritures de l'historique eve-commands.jsonl
    /// (lecture-modification-ecriture atomique).
    commands_history: Mutex<()>,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[tokio::main]
async fn main() -> std::io::Result<()> {
    // Defaut local : l'exposition Tailscale est un choix explicite
    // de l'operateur (EVE_CHAT_BIND=<ip-tailnet>:8765, service).
    let addr = resolve_bind(std::env::var("EVE_CHAT_BIND").ok().as_deref(), 8765);

    let token = load_or_create_token()?;
    let history = load_history();
    println!(
        "[eve-chat-server] {} message(s) d'historique chargé(s) depuis {}",
        history.len(),
        chat_log_path().display()
    );

    let (tx, _rx) = broadcast::channel::<Fanout>(256);
    let shared = Arc::new(Shared {
        history: Mutex::new(history),
        presence: Mutex::new((0, 0)),
        tx,
        token,
        user_name: user_name(),
        agent_name: agent_name(),
        pending_writes: Mutex::new(HashMap::new()),
        pending_commands: Mutex::new(HashMap::new()),
        commands_history: Mutex::new(()),
    });

    // T16 §4.6 : bind retry seulement si l'IP Tailscale est absente
    // au démarrage (service avant Tailscale), backoff 1 s -> 30 s,
    // chaque tentative journalisée. AddrInUse et le reste sortent :
    // NSSM AppExit Restart tranche, boucler masquerait le problème.
    let mut retry = BindRetry::new();
    let listener = loop {
        match TcpListener::bind(addr).await {
            Ok(listener) => break listener,
            Err(e) if bind_error_retryable(&e) => {
                let attempt = retry.attempt();
                let delay = retry.record_failure();
                let line = format!(
                    "[eve-chat-server] bind {addr} impossible (tentative {attempt}) : {e} ; nouvel essai dans {} s",
                    delay.as_secs()
                );
                eprintln!("{line}");
                append_server_log(&line);
                tokio::time::sleep(delay).await;
            }
            Err(e) => {
                let line = format!("[eve-chat-server] bind {addr} impossible, sortie : {e}");
                eprintln!("{line}");
                append_server_log(&line);
                return Err(e);
            }
        }
    };
    let listening = format!("[eve-chat-server] écoute sur ws://{addr} (token requis)");
    println!("{listening}");
    append_server_log(&listening);

    loop {
        let (stream, peer) = listener.accept().await?;
        let shared = shared.clone();
        tokio::spawn(handle_conn(stream, peer, shared));
    }
}
