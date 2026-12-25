//! Transport (§5.4, point 1.1) : un seul port, HTTP /api/v1 + WebSocket /ws.
//! TLS rustls réel si cert/key fournis ; sinon shadow explicite (D2 bloqué :
//! dashboard Tailscale HTTPS à activer par Mathieux) sur loopback+tailnet
//! chiffré WireGuard, health `tls=pending_tailscale_dashboard`. Jamais LAN/public.
use crate::auth::{AuthStore, Principal};
use crate::chat::Chat;
use crate::config::Config;
use crate::hub::Hub;
use crate::monitor_pc::Collector;
use crate::panel::PanelBroker;
use crate::plans::Plans;
use crate::protocol::{
    reserved_stage, ApiError, Envelope, Kind, MAX_FRAME_BYTES, PROTOCOL_VERSION,
};
use crate::pty::PtyBroker;
use crate::registry::Registry;
use crate::run_executor::RunExecutor;
use crate::v5::{read_shadow, ShadowSnapshot, V5Paths};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Cursor;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex, RwLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

mod chat;
mod conn;
mod http;
mod http_io;
mod panel;
mod plans;
mod pty;
mod registry;
mod run;
mod server;
mod shadow;
mod state;
#[cfg(test)]
mod tests;
mod ws;

use chat::*;
use conn::*;
use http::*;
use http_io::*;
use pty::*;
use server::log;
pub use server::start;
use ws::*;

pub struct AppState {
    pub cfg: Config,
    pub auth: AuthStore,
    pub hub: Arc<Hub>,
    pub v5_paths: V5Paths,
    pub started: Instant,
    pub shadow: RwLock<Option<ShadowSnapshot>>,
    pub shadow_error: RwLock<Option<String>>,
    /// Registre permanent étape 2 (runtime Core, D5), persisté en projection.
    pub registry: RwLock<Registry>,
    /// Monitoring PC point 3.1 : collecteur + dernier push (cadence 2 s max).
    pub monitor: Arc<Mutex<MonitorState>>,
    /// Dernier snapshot monitoring VM (point 3.2), stale/offline calculés.
    pub monitor_vm: crate::monitor_vm::VmMonitor,
    /// Plans live étape 4, persistés en projection `plans`.
    pub plans: RwLock<Plans>,
    /// Fichiers source declares des plans (point 4.2, allowlist config).
    pub plan_sources: crate::plans_source::PlanSourceFiles,
    /// Chat Core shadow étape 5, persisté en projection `chat`.
    pub chat: RwLock<Chat>,
    /// Présence chat éphémère : client_id -> {author, kind, since}.
    pub chat_presence: Mutex<HashMap<String, Value>>,
    /// Cache métadonnées du fichier v5 chat (réconciliation sans relecture).
    pub chat_v5_meta: Mutex<Option<(u64, std::time::SystemTime)>>,
    /// Panneau Eve étape 6 : broker unicast Core -> agent-vm exécutant.
    pub panel: Mutex<PanelBroker>,
    /// Eve Run executor unique shadow étape 7 : planificateur Core,
    /// pont session utilisateur séparé, file shadow dédiée, v5 prod intacte.
    pub run: Mutex<RunExecutor>,
    /// PTY unifie shadow etape 8 : broker sessions/controleurs,
    /// agent-vm executant, relay 8767/8768 fallback conserve.
    pub pty: Mutex<PtyBroker>,
}

/// État monitoring : deltas CPU du collecteur et cadence du push périodique.
pub struct MonitorState {
    pub(super) collector: Collector,
    pub(super) last_push: Option<Instant>,
}

/// iPhone lecture seule : toute commande monitor refusée, lecture autorisée.
fn iphone_monitor_error(principal: &Principal) -> ApiError {
    ApiError::forbidden_scope("monitor:read").with_details(json!({
        "reason": "iphone_read_only", "client_kind": principal.kind,
        "required_scope": "monitor:read"
    }))
}

/// Collecte un snapshot PC frais (FFI bloquant : spawn_blocking).
async fn monitor_snapshot(state: &Arc<AppState>) -> Result<Value, ApiError> {
    let monitor = state.monitor.clone();
    tokio::task::spawn_blocking(move || monitor.lock().unwrap().collector.snapshot())
        .await
        .map_err(|e| {
            ApiError::new("internal", "Collecte monitoring interrompue")
                .with_details(json!({ "cause": e.to_string() }))
        })?
        .map_err(|e| {
            ApiError::new("internal", "Collecte monitoring PC échouée")
                .with_details(json!({ "cause": e }))
        })
}
