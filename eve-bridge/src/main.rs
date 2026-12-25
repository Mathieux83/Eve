//! eve-bridge — côté agent du chat Eve.
//!
//! Se connecte depuis cette machine Linux au serveur de chat
//! (`EVE_TARGET_HOST:EVE_TARGET_PORT`) via le proxy tunnel local :
//! TCP vers l'hôte de `HTTPS_PROXY` sur `EVE_PROXY_PORT`, HTTP CONNECT
//! vers la cible, puis handshake WebSocket sur ce flux.
//! Configuration par l'environnement : voir `config.rs` et le README.

mod command;
mod config;
mod info;
mod status_watch;
mod system;

use std::env;
use std::process::ExitCode;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{sleep, Instant};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::Request;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{client_async, WebSocketStream};

const WATCH_DEADLINE: Duration = Duration::from_secs(25 * 60);

type Ws = WebSocketStream<TcpStream>;

fn read_token() -> Result<String, ExitCode> {
    let path = config::Config::from_env().token_file;
    match std::fs::read_to_string(&path) {
        Ok(s) if !s.trim().is_empty() => Ok(s.trim().to_string()),
        _ => {
            eprintln!(
                "eve-bridge: token file missing or empty: {}",
                path.display()
            );
            Err(ExitCode::from(3))
        }
    }
}

/// Open TCP to the tunnel proxy and issue HTTP CONNECT to the target.
/// L'hôte du proxy vient de `HTTPS_PROXY`, son port de `EVE_PROXY_PORT`.
async fn connect_tunnel() -> Result<TcpStream, String> {
    let cfg = config::Config::from_env();
    let proxy_env = env::var("HTTPS_PROXY").map_err(|_| "HTTPS_PROXY not set".to_string())?;
    let parsed = url::Url::parse(&proxy_env).map_err(|e| format!("bad HTTPS_PROXY: {e}"))?;
    let proxy_host = parsed
        .host_str()
        .ok_or_else(|| "HTTPS_PROXY has no host".to_string())?
        .to_string();

    let mut stream = tokio::time::timeout(
        Duration::from_secs(30),
        TcpStream::connect((proxy_host.as_str(), cfg.proxy_port)),
    )
    .await
    .map_err(|_| "proxy connect timed out".to_string())?
    .map_err(|e| format!("proxy connect failed: {e}"))?;

    let mut auth = String::new();
    if !parsed.username().is_empty() {
        let creds = format!("{}:{}", parsed.username(), parsed.password().unwrap_or(""));
        auth = format!("Proxy-Authorization: Basic {}\r\n", STANDARD.encode(creds));
    }
    let req = format!(
        "CONNECT {}:{} HTTP/1.1\r\nHost: {}:{}\r\n{auth}\r\n",
        cfg.target_host, cfg.target_port, cfg.target_host, cfg.target_port
    );
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| format!("CONNECT write failed: {e}"))?;

    // Read the response headers one byte at a time so we never consume
    // bytes that belong to the WebSocket stream.
    let mut buf: Vec<u8> = Vec::with_capacity(512);
    let mut byte = [0u8; 1];
    loop {
        let n = tokio::time::timeout(Duration::from_secs(30), stream.read(&mut byte))
            .await
            .map_err(|_| "CONNECT response timed out".to_string())?
            .map_err(|e| format!("CONNECT read failed: {e}"))?;
        if n == 0 {
            return Err("proxy closed during CONNECT".to_string());
        }
        buf.push(byte[0]);
        if buf.ends_with(b"\r\n\r\n") {
            break;
        }
        if buf.len() > 8192 {
            return Err("CONNECT response headers too large".to_string());
        }
    }
    let status_line = String::from_utf8_lossy(&buf);
    let status_line = status_line.lines().next().unwrap_or("");
    if !status_line.contains(" 200 ") {
        return Err(format!("CONNECT refused: {status_line}"));
    }
    Ok(stream)
}

/// Requete de handshake : token en header Authorization Bearer,
/// jamais dans l'URL (le serveur refuse le token en query).
fn ws_request(host: &str, port: u16, token: &str) -> Result<Request<()>, String> {
    let url = format!("ws://{host}:{port}/?role=bridge");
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

async fn connect_ws(token: &str) -> Result<Ws, String> {
    let cfg = config::Config::from_env();
    let request = ws_request(&cfg.target_host, cfg.target_port, token)?;
    let stream = connect_tunnel().await?;
    let (ws, _resp) = tokio::time::timeout(Duration::from_secs(30), client_async(request, stream))
        .await
        .map_err(|_| "websocket handshake timed out".to_string())?
        .map_err(|e| format!("websocket handshake failed: {e}"))?;
    Ok(ws)
}

#[derive(serde::Deserialize)]
struct Frame {
    #[serde(rename = "type")]
    kind: Option<String>,
    from: Option<String>,
}

/// True si cette trame texte est un message de l'utilisateur
/// (`from` == `EVE_USER_NAME`).
fn is_user_msg(text: &str, user_name: &str) -> bool {
    match serde_json::from_str::<Frame>(text) {
        Ok(f) => f.kind.as_deref() == Some("msg") && f.from.as_deref() == Some(user_name),
        Err(_) => false,
    }
}

fn status_source_path() -> std::path::PathBuf {
    config::Config::from_env().status_source
}

/// Prépare le dossier d'état du daemon : créé (et resserré) en 700,
/// inbox créée (et resserrée) en 600 — l'inbox contient les messages
/// de l'utilisateur, le dossier le token par défaut. Idempotent, ne
/// touche jamais au contenu existant.
fn prepare_daemon_state(
    state_dir: &std::path::Path,
    inbox: &std::path::Path,
) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    std::fs::create_dir_all(state_dir)?;
    std::fs::set_permissions(state_dir, std::fs::Permissions::from_mode(0o700))?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(inbox)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

fn info_roots() -> info::Roots {
    let cfg = config::Config::from_env();
    info::Roots::new(cfg.home_dir, cfg.state_dir, cfg.skills_dir, cfg.agent_name)
}

/// Outils VM : cache partagé rafraîchi en tâche de fond (thread dédié,
/// sondes parallèles). Le tick sert le dernier snapshot immédiatement :
/// la boucle WS n'attend jamais une sonde, Pong et messages restent
/// réactifs même si un outil met 6 s à répondre.
fn current_tools(cache: &info::SharedToolCache) -> Vec<info::ToolInfo> {
    cache.snapshot_or_refresh(info::probe_tools_production)
}

/// Trame eve-info, ou `None` si le home est invalide (génération refusée).
fn info_frame(roots: &info::Roots, tools: &[info::ToolInfo]) -> Option<String> {
    if roots.validate().is_err() {
        return None;
    }
    let info = info::generate_eve_info(roots, tools, chrono::Local::now());
    Some(serde_json::json!({"type": "eve_info", "info": info}).to_string())
}

/// Type d'une trame texte entrante, si lisible (sans désérialiser le contenu).
fn frame_type(text: &str) -> Option<String> {
    info::frame_kind_and_id(text).0
}

/// Construit le snapshot de statut : source maintenue par l'agent
/// (agents + tasks) enveloppée des faits du bridge. Source absente ou
/// illisible → listes vides, le snapshot part quand même (présence).
fn build_snapshot(source: Option<&str>, inbox_last_ts: Option<&str>) -> serde_json::Value {
    let parsed: serde_json::Value = source
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    serde_json::json!({
        "generated_at": chrono::Local::now().to_rfc3339(),
        "agents": parsed.get("agents").cloned().unwrap_or_else(|| serde_json::json!([])),
        "tasks": parsed.get("tasks").cloned().unwrap_or_else(|| serde_json::json!([])),
        "inbox_last_ts": inbox_last_ts,
    })
}

/// Trame status complète, sérialisation unique partagée par le push
/// instantané (T17), le tick de repli et le push de (re)connexion :
/// aucun changement de protocole.
fn status_frame() -> String {
    let source = std::fs::read_to_string(status_source_path()).ok();
    let snapshot = build_snapshot(source.as_deref(), last_inbox_ts().as_deref());
    serde_json::json!({"type": "status", "snapshot": snapshot}).to_string()
}

fn last_inbox_ts() -> Option<String> {
    let content = std::fs::read_to_string(inbox_path()).ok()?;
    let line = content.lines().rev().find(|l| !l.trim().is_empty())?;
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    v.get("ts")?.as_str().map(|s| s.to_string())
}

fn inbox_path() -> std::path::PathBuf {
    config::Config::from_env().state_dir.join("inbox.jsonl")
}

fn watch_state_path() -> std::path::PathBuf {
    config::Config::from_env().state_dir.join("watch.state")
}

fn wake_path() -> std::path::PathBuf {
    info_roots().write_queue_dir.join("wake.jsonl")
}

/// Offsets persistants du watcher (inbox + wake).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct WatchOffsets {
    inbox_offset: u64,
    wake_offset: u64,
}

/// Lit l'état du watcher, rétrocompatible : un entier nu (ancien
/// format) vaut offset inbox avec wake à 0 ; le nouveau format est
/// un objet JSON `{inbox_offset, wake_offset}` (champs absents = 0).
fn parse_watch_offsets(text: &str) -> WatchOffsets {
    let text = text.trim();
    if let Ok(inbox_offset) = text.parse::<u64>() {
        return WatchOffsets {
            inbox_offset,
            wake_offset: 0,
        };
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
        return WatchOffsets {
            inbox_offset: value
                .get("inbox_offset")
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
            wake_offset: value
                .get("wake_offset")
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
        };
    }
    WatchOffsets::default()
}

fn serialize_watch_offsets(offsets: WatchOffsets) -> String {
    serde_json::json!({
        "inbox_offset": offsets.inbox_offset,
        "wake_offset": offsets.wake_offset,
    })
    .to_string()
}

/// Plafond de lecture par chunk de poll (octets nouveaux seuls).
const MAX_POLL_CHUNK_BYTES: usize = 256 * 1024;

/// Plafond dur d'une ligne livrée par poll : au-delà sans `\n`,
/// le buffer accumulé est livré tel quel (pas de blocage éternel).
const MAX_POLL_LINE_BYTES: usize = 4 * 1024 * 1024;

/// Lit les lignes complètes (terminées par `\n`) nouvelles d'un
/// fichier JSONL depuis `offset` : ouverture
/// O_NOFOLLOW|O_NONBLOCK + fstat (symlink/FIFO refusés sans
/// blocage), seek, seuls les octets nouveaux sont lus par chunks
/// bornés. `None` si rien de complet (ou fichier absent/non
/// régulier) ; sémantique lignes partielles inchangée (offset
/// inchangé). Décodage UTF-8 lossy : un octet invalide ne bloque
/// plus l'offset ; au plafond de ligne, la livraison recule à la
/// frontière UTF-8 valide (le reste part au poll suivant).
/// Fichier réinitialisé (plus court) : reprise à 0.
fn poll_complete_lines(path: &std::path::Path, offset: &mut u64) -> Option<Vec<String>> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(path).ok()?;
    let len = file.metadata().ok().filter(|m| m.is_file())?.len();
    if len < *offset {
        *offset = 0; // fichier réinitialisé
    }
    if len <= *offset {
        return None;
    }
    file.seek(SeekFrom::Start(*offset)).ok()?;
    let mut buf: Vec<u8> = Vec::new();
    loop {
        if let Some(last_nl) = buf.iter().rposition(|b| *b == b'\n') {
            let complete = &buf[..=last_nl];
            let text = String::from_utf8_lossy(complete);
            let lines: Vec<String> = text
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(|l| l.to_string())
                .collect();
            *offset += (last_nl + 1) as u64;
            return Some(lines);
        }
        if buf.len() >= MAX_POLL_LINE_BYTES {
            // Reculer à la frontière UTF-8 valide : ne jamais
            // couper un caractère multi-octets en deux livraisons.
            let valid = match std::str::from_utf8(&buf) {
                Ok(_) => buf.len(),
                Err(e) => e.valid_up_to(),
            };
            let take = if valid == 0 { buf.len() } else { valid };
            let text = String::from_utf8_lossy(&buf[..take]).into_owned();
            *offset += take as u64;
            return Some(vec![text]);
        }
        let mut chunk = Vec::new();
        let read = file
            .by_ref()
            .take(MAX_POLL_CHUNK_BYTES as u64)
            .read_to_end(&mut chunk)
            .ok()?;
        if read == 0 {
            return None; // ligne partielle : offset inchangé
        }
        buf.extend_from_slice(&chunk);
    }
}

/// Verrouille le collecteur d'accusés en récupérant un mutex
/// empoisonné (une panique dans collect/cleanup ne doit pas
/// figer les ticks suivants).
fn lock_collector(
    collector: &std::sync::Mutex<info::AckCollector>,
) -> std::sync::MutexGuard<'_, info::AckCollector> {
    collector.lock().unwrap_or_else(|e| e.into_inner())
}

/// Plan de nettoyage d'un lot d'accusés : chemins à nettoyer et
/// eve_info requis, pour le préfixe effectivement envoyé
/// (`failed_at` = index du premier envoi échoué, `None` si tout
/// est parti). Un échec en milieu de lot nettoie le préfixe déjà
/// envoyé ; le reste attend la reconnexion.
fn plan_batch_cleanup(
    deliveries: &[info::AckDelivery],
    failed_at: Option<usize>,
) -> (Vec<std::path::PathBuf>, bool) {
    let prefix = failed_at.unwrap_or(deliveries.len()).min(deliveries.len());
    let mut cleanup_paths = Vec::new();
    let mut need_info = false;
    for delivery in &deliveries[..prefix] {
        cleanup_paths.extend(delivery.cleanup_paths.iter().cloned());
        need_info |= delivery.info_refresh;
    }
    (cleanup_paths, need_info)
}

/// Lance le nettoyage post-envoi en tâche bloquante (mémoire du
/// collecteur incluse) ; `ack_busy` retombe à la fin du nettoyage.
fn spawn_ack_cleanup(
    collector: std::sync::Arc<std::sync::Mutex<info::AckCollector>>,
    busy: std::sync::Arc<std::sync::atomic::AtomicBool>,
    cleanup_paths: Vec<std::path::PathBuf>,
) {
    if cleanup_paths.is_empty() {
        busy.store(false, std::sync::atomic::Ordering::SeqCst);
        return;
    }
    tokio::task::spawn_blocking(move || {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            lock_collector(&collector).cleanup(&cleanup_paths);
        }));
        busy.store(false, std::sync::atomic::Ordering::SeqCst);
    });
}

/// Borne de la file de renvoi des résultats, alignée sur le
/// pending serveur : au-delà, le résultat entrant est abandonné
/// (journal : id seulement, jamais le contenu).
const MAX_PENDING_RESULT_FRAMES: usize = 128;

/// Trames `eve_command_result` non encore envoyées (échec WS ou
/// terminées pendant une coupure). Vit hors de la boucle de
/// reconnexion : un résultat consommé du canal puis perdu sur un
/// `ws.send` en échec n'est plus jeté, il repart à la reconnexion.
#[derive(Default)]
struct PendingResultFrames {
    frames: std::collections::VecDeque<String>,
}

impl PendingResultFrames {
    /// `Err(id)` si la file est pleine : la trame est abandonnée,
    /// seul son id remonte pour le journal.
    fn push(&mut self, frame: String) -> Result<(), String> {
        if self.frames.len() >= MAX_PENDING_RESULT_FRAMES {
            return Err(info::frame_kind_and_id(&frame).1.unwrap_or_default());
        }
        self.frames.push_back(frame);
        Ok(())
    }

    fn front(&self) -> Option<&String> {
        self.frames.front()
    }

    fn pop_front(&mut self) {
        self.frames.pop_front();
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.frames.len()
    }
}

/// Met une trame résultat en file de renvoi ; pleine, elle est
/// abandonnée avec un journal id seulement.
fn queue_result_frame(pending: &mut PendingResultFrames, frame: String) {
    if let Err(id) = pending.push(frame) {
        eprintln!(
            "daemon: file de renvoi pleine ({MAX_PENDING_RESULT_FRAMES}), résultat abandonné id={id}"
        );
    }
}

/// Renvoie les résultats en attente dans l'ordre : d'abord ceux
/// déjà en file (échec d'envoi précédent), puis ceux arrivés par
/// le canal pendant la coupure. Appelé avant chaque tour du
/// `select!`, donc dès la (re)connexion établie et avant de
/// traiter toute nouvelle commande. `false` si un envoi échoue :
/// la trame reste en tête de file pour la reconnexion suivante.
async fn flush_pending_results(
    ws: &mut Ws,
    pending: &mut PendingResultFrames,
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<String>,
) -> bool {
    loop {
        while let Ok(frame) = rx.try_recv() {
            queue_result_frame(pending, frame);
        }
        let Some(frame) = pending.front().cloned() else {
            return true;
        };
        if ws.send(Message::Text(frame.into())).await.is_err() {
            eprintln!("daemon: eve_command_result send failed, reconnecting");
            return false;
        }
        pending.pop_front();
    }
}

/// Exécute en convertissant un panic en refus explicite : sans
/// cela, un panic dans `spawn_blocking` ne produirait aucune
/// trame et la commande resterait Running pour toujours.
fn run_catching_panic<F: FnOnce() -> command::CommandResult>(exec: F) -> command::CommandResult {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(exec)).unwrap_or_else(|_| {
        command::CommandResult::refused("exécution interrompue : panic interne du bridge")
    })
}

/// Pré-enregistre puis lance une commande hors boucle WS ; le
/// résultat revient par `tx`. Id déjà connu : silence (journal
/// id seulement, aucune trame) — une trame refusée deviendrait
/// le résultat historisé si le serveur redémarre puis retente le
/// même id, et le vrai résultat deviendrait inarrêtable. Le
/// refus interne de `register`/`run` sans écrasement est inchangé.
fn dispatch_eve_command(
    runner: &std::sync::Arc<command::CommandRunner>,
    tx: &tokio::sync::mpsc::UnboundedSender<String>,
    req: command::EveCommandReq,
) -> bool {
    if !runner.register(&req.id) {
        eprintln!("daemon: eve_command doublon ignoré id={}", req.id);
        return false;
    }
    let runner = runner.clone();
    let tx = tx.clone();
    tokio::task::spawn_blocking(move || {
        let result = run_catching_panic(|| runner.run(&req.id, &req.cmd));
        let exit = result
            .exit
            .map(|c| c.to_string())
            .unwrap_or_else(|| "null".to_string());
        eprintln!(
            "daemon: eve_command id={} exit={} duration_ms={}",
            req.id, exit, result.duration_ms
        );
        let _ = tx.send(command::result_frame(&req.id, &result));
    });
    true
}

/// Persistent connection: keeps the agent's presence stable on the
/// server and appends every user message to inbox.jsonl for the watcher.
/// Never exits on its own; reconnects with backoff on any drop.
async fn daemon(token: &str) -> ExitCode {
    let cfg = config::Config::from_env();
    let user_name = cfg.user_name.clone();
    let inbox = inbox_path();
    if let Err(e) = prepare_daemon_state(&cfg.state_dir, &inbox) {
        eprintln!("daemon: état illisible ({}): {e}", cfg.state_dir.display());
    }
    let roots = info_roots();
    let tool_cache = info::SharedToolCache::new();
    let mut backoff = Duration::from_secs(5);
    // F1 T10 : collecte système dans une tâche bloquante dédiée — un
    // collect() lent (ex. futur nvidia-smi) ne bloque jamais select!
    // ni les Pong. Le collecteur (état CPU précédent) vit dans la
    // tâche, survit aux reconnexions ; cadence 3 s (spec §F1) ;
    // le canal watch ne garde que le dernier snapshot.
    let (system_tx, mut system_rx) = tokio::sync::watch::channel::<Option<String>>(None);
    tokio::task::spawn_blocking(move || {
        let mut collector = system::SystemCollector::new();
        let mut next = std::time::Instant::now();
        loop {
            let snapshot = collector.collect();
            let frame = serde_json::json!({"type": "eve_system", "system": snapshot}).to_string();
            if system_tx.send(Some(frame)).is_err() {
                break;
            }
            next += Duration::from_secs(3);
            let now = std::time::Instant::now();
            if next > now {
                std::thread::sleep(next - now);
            } else {
                next = now;
            }
        }
    });
    // T17 : surveillance de status-source.json dans une tâche dédiée
    // (survit aux reconnexions, comme le collecteur système). Un
    // changement coalescé notifie status_rx → push immédiat ; le tick
    // 5 s ne pousse plus qu'en repli (surveillance en échec,
    // status_healthy = false). Le cron resync 5 min reste le filet
    // de sécurité côté registre.
    let (status_tx, mut status_rx) = tokio::sync::watch::channel::<u64>(0);
    let status_healthy = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    tokio::spawn(status_watch::run_status_watcher(
        status_source_path(),
        status_tx,
        status_healthy.clone(),
        status_watch::POLL_INTERVAL,
        status_watch::DEBOUNCE_WINDOW,
        status_watch::MAX_PENDING,
        status_watch::STATUS_HEARTBEAT,
    ));
    // Porte de repli T17 : si la tâche de surveillance meurt, son
    // canal se ferme ; la porte désactive la branche status et rend
    // la main au tick 5 s sans casser la connexion. Vit hors de la
    // boucle de reconnexion : une tâche morte le reste (repli tick
    // définitif, critère 3 du ticket).
    let mut status_gate = status_watch::StatusGate::new();
    // T13 : exécution eve_command hors boucle WS. Chaque commande
    // part en spawn_blocking (sérialisée par le runner, sans
    // timeout total ; annulation eve_command_cancel = kill de
    // groupe côté command.rs) ; le résultat
    // revient par ce canal et le select! l'envoie. Les ticks
    // statut/système/info et les Pong ne sont jamais bloqués par
    // une commande, même très longue. Vit hors de la boucle de
    // reconnexion : un résultat prêt pendant une coupure part à
    // la reconnexion suivante.
    let command_runner = std::sync::Arc::new(command::CommandRunner::new());
    let (command_result_tx, mut command_result_rx) =
        tokio::sync::mpsc::unbounded_channel::<String>();
    // Résultats non envoyés (échec WS) conservés hors reconnexion
    // et renvoyés dès la WS rétablie, avant toute nouvelle commande.
    let mut pending_results = PendingResultFrames::default();
    // Finition 0.5.0 : collecte des accusés d'application hors
    // boucle WS (spawn_blocking, idiome T13) — scan, hashes,
    // quarantaine et réparations ne bloquent ni Pong ni statut.
    // `ack_busy` sérialise collecte et nettoyage : une seule passe
    // à la fois, les livraisons reviennent par canal et le
    // nettoyage n'a lieu qu'après envoi WS réussi.
    let ack_collector = std::sync::Arc::new(std::sync::Mutex::new(info::AckCollector::new()));
    let ack_busy = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (ack_delivery_tx, mut ack_delivery_rx) =
        tokio::sync::mpsc::unbounded_channel::<Vec<info::AckDelivery>>();
    loop {
        match connect_ws(token).await {
            Ok(mut ws) => {
                eprintln!("daemon: ws connected (presence stable)");
                backoff = Duration::from_secs(5);
                let mut status_tick = tokio::time::interval(Duration::from_secs(5));
                status_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                let mut info_tick = tokio::time::interval(Duration::from_secs(30));
                info_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                // Finition 0.5.0 (option A) : collecte des accusés
                // d'application de l'agent toutes les secondes. Le premier
                // tick est immédiat : après une reconnexion, les
                // accusés en attente repartent tout de suite.
                let mut ack_tick = tokio::time::interval(Duration::from_secs(1));
                ack_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                // Renvoyer le dernier snapshot système connu dès la (re)connexion.
                system_rx.mark_changed();
                // Push status immédiat dès la (re)connexion (T17 :
                // comportement historique du tick préservé).
                status_rx.mark_changed();
                // Renvoi des résultats en attente avant chaque tour
                // du select! : dès la (re)connexion, avant toute
                // nouvelle commande ; échec = reconnexion, la file
                // conserve les trames non parties.
                while flush_pending_results(&mut ws, &mut pending_results, &mut command_result_rx)
                    .await
                {
                    tokio::select! {
                        changed = system_rx.changed() => {
                            if changed.is_err() {
                                eprintln!("daemon: system collector stopped, reconnecting");
                                break;
                            }
                            let frame = system_rx.borrow_and_update().clone();
                            if let Some(frame) = frame {
                                if ws.send(Message::Text(frame.into())).await.is_err() {
                                    eprintln!("daemon: eve_system send failed, reconnecting");
                                    break;
                                }
                            }
                        }
                        changed = status_rx.changed(), if status_gate.branch_enabled() => {
                            // T17 : changement coalescé de
                            // status-source.json (ou (re)connexion via
                            // mark_changed) → push immédiat.
                            if changed.is_err() {
                                // Tâche de surveillance morte : repli
                                // tick immédiat, SANS casser la
                                // connexion (pas de reconnexion en
                                // boucle, pas de présence qui flap).
                                status_gate.on_watcher_channel_closed(&status_healthy);
                                eprintln!("daemon: status watcher task died, fallback to 5 s tick (connection kept)");
                            } else {
                                let _ = status_rx.borrow_and_update();
                                if ws.send(Message::Text(status_frame().into())).await.is_err() {
                                    eprintln!("daemon: status send failed, reconnecting");
                                    break;
                                }
                            }
                        }
                        _ = status_tick.tick() => {
                            // Repli T17 : le tick 5 s ne pousse que si
                            // la surveillance est en échec ou sa tâche
                            // morte. Surveillance saine → tick muet
                            // (push instantané + heartbeat 10 s).
                            if status_gate.tick_should_push(&status_healthy)
                                && ws.send(Message::Text(status_frame().into())).await.is_err()
                            {
                                eprintln!("daemon: status send failed, reconnecting");
                                break;
                            }
                        }
                        _ = info_tick.tick() => {
                            // Snapshot immédiat (sondes en fond) : jamais
                            // d'attente de sonde dans le select!.
                            let tools = current_tools(&tool_cache);
                            if let Some(frame) = info_frame(&roots, &tools) {
                                if ws.send(Message::Text(frame.into())).await.is_err() {
                                    eprintln!("daemon: eve_info send failed, reconnecting");
                                    break;
                                }
                            }
                        }
                        _ = ack_tick.tick() => {
                            // Déclenche une collecte en tâche
                            // bloquante si aucune passe (collecte
                            // ou nettoyage) n'est en cours.
                            if !ack_busy.swap(true, std::sync::atomic::Ordering::SeqCst) {
                                let collector = ack_collector.clone();
                                let busy = ack_busy.clone();
                                let tx = ack_delivery_tx.clone();
                                let roots_collect = roots.clone();
                                tokio::task::spawn_blocking(move || {
                                    let deliveries = std::panic::catch_unwind(
                                        std::panic::AssertUnwindSafe(|| {
                                            lock_collector(&collector)
                                                .collect(&roots_collect, chrono::Local::now())
                                        }),
                                    );
                                    match deliveries {
                                        Ok(deliveries) if !deliveries.is_empty() => {
                                            let _ = tx.send(deliveries);
                                        }
                                        Ok(_) => {
                                            busy.store(false, std::sync::atomic::Ordering::SeqCst);
                                        }
                                        Err(_) => {
                                            eprintln!("daemon: ack collect panicked, will retry next tick");
                                            busy.store(false, std::sync::atomic::Ordering::SeqCst);
                                        }
                                    }
                                });
                            }
                        }
                        Some(deliveries) = ack_delivery_rx.recv() => {
                            // Trames finales des accusés collectés :
                            // envoi dans l'ordre ; sur échec en
                            // milieu de lot, le préfixe déjà envoyé
                            // est nettoyé (bloquant) et un eve_info
                            // frais part si un ok est dans le
                            // préfixe, puis reconnexion — le reste
                            // du lot attend la prochaine collecte.
                            let mut failed_at: Option<usize> = None;
                            for (idx, delivery) in deliveries.iter().enumerate() {
                                if ws.send(Message::Text(delivery.frame.to_string().into())).await.is_err() {
                                    eprintln!("daemon: eve_file_write_result (accusé) send failed, reconnecting");
                                    failed_at = Some(idx);
                                    break;
                                }
                            }
                            let (cleanup_paths, need_info) =
                                plan_batch_cleanup(&deliveries, failed_at);
                            spawn_ack_cleanup(
                                ack_collector.clone(),
                                ack_busy.clone(),
                                cleanup_paths,
                            );
                            if need_info {
                                let tools = current_tools(&tool_cache);
                                if let Some(frame) = info_frame(&roots, &tools) {
                                    if ws.send(Message::Text(frame.into())).await.is_err() {
                                        eprintln!("daemon: eve_info send failed, reconnecting");
                                        break;
                                    }
                                }
                            }
                            if failed_at.is_some() {
                                break;
                            }
                        }
                        Some(frame) = command_result_rx.recv() => {
                            // T13 : résultat d'une commande terminée
                            // (exécution en spawn_blocking, jamais
                            // dans le select!). Échec d'envoi : la
                            // trame part en file de renvoi, pas à la
                            // poubelle.
                            if ws.send(Message::Text(frame.clone().into())).await.is_err() {
                                queue_result_frame(&mut pending_results, frame);
                                eprintln!("daemon: eve_command_result send failed, reconnecting");
                                break;
                            }
                        }
                        frame = ws.next() => match frame {
                        Some(Ok(Message::Text(text))) => {
                            // Borne de trame avant désérialisation complète.
                            if let Some(refusal) = info::oversized_eve_file_write_error(&text) {
                                if ws.send(Message::Text(refusal.to_string().into())).await.is_err() {
                                    eprintln!("daemon: eve_file_write_result send failed, reconnecting");
                                    break;
                                }
                            } else if let Some(refusal) = command::oversized_eve_command_error(&text) {
                                // T13 : défense en profondeur, le
                                // serveur refuse déjà ces trames.
                                if ws.send(Message::Text(refusal.clone().into())).await.is_err() {
                                    queue_result_frame(&mut pending_results, refusal);
                                    eprintln!("daemon: eve_command_result send failed, reconnecting");
                                    break;
                                }
                            } else if frame_type(&text).as_deref() == Some("eve_command") {
                                // T13 : exécution hors boucle
                                // (spawn_blocking sérialisé) ; le
                                // résultat revient par
                                // command_result_rx. Journal : id,
                                // exit et durée seulement, jamais
                                // la commande ni ses sorties.
                                let (_kind, id) = info::frame_kind_and_id(&text);
                                let id = id.unwrap_or_default();
                                match serde_json::from_str::<command::EveCommandReq>(&text) {
                                    // Pré-enregistrement avant spawn :
                                    // un cancel immédiat est accepté.
                                    // Id déjà connu : silence, aucune
                                    // trame (voir dispatch_eve_command).
                                    Ok(req) => {
                                        dispatch_eve_command(
                                            &command_runner,
                                            &command_result_tx,
                                            req,
                                        );
                                    }
                                    Err(_) => {
                                        let frame = command::result_frame(
                                            &id,
                                            &command::CommandResult::refused(
                                                "requête eve_command illisible",
                                            ),
                                        );
                                        if ws.send(Message::Text(frame.clone().into())).await.is_err() {
                                            queue_result_frame(&mut pending_results, frame);
                                            eprintln!("daemon: eve_command_result send failed, reconnecting");
                                            break;
                                        }
                                    }
                                }
                            } else if frame_type(&text).as_deref() == Some("eve_command_cancel") {
                                // Bouton Arrêter : annulation non
                                // bloquante, le résultat « arrêtée »
                                // revient par command_result_rx.
                                // Id inconnu/terminé : no-op, aucune
                                // trame. Journal : id seulement.
                                if let Ok(req) =
                                    serde_json::from_str::<command::EveCommandCancelReq>(&text)
                                {
                                    let accepted = command_runner.cancel(&req.id);
                                    eprintln!(
                                        "daemon: eve_command_cancel id={} accepted={}",
                                        req.id, accepted
                                    );
                                }
                            } else if frame_type(&text).as_deref() == Some("eve_file_write") {
                                let (_kind, id) = info::frame_kind_and_id(&text);
                                let id = id.unwrap_or_default();
                                let (result, info_refresh) = match serde_json::from_str::<info::EveFileWriteReq>(&text) {
                                    Ok(req) => info::handle_eve_file_write(&roots, &req, chrono::Local::now()),
                                    Err(_) => (serde_json::json!({
                                        "type": "eve_file_write_result",
                                        "id": id,
                                        "status": "error",
                                        "error": "requête eve_file_write illisible",
                                    }), false),
                                };
                                if ws.send(Message::Text(result.to_string().into())).await.is_err() {
                                    eprintln!("daemon: eve_file_write_result send failed, reconnecting");
                                    break;
                                }
                                if info_refresh {
                                    let tools = current_tools(&tool_cache);
                                    if let Some(frame) = info_frame(&roots, &tools) {
                                        if ws.send(Message::Text(frame.into())).await.is_err() {
                                            eprintln!("daemon: eve_info send failed, reconnecting");
                                            break;
                                        }
                                    }
                                }
                            } else if is_user_msg(&text, &user_name) {
                                use std::io::Write as _;
                                let line = format!("{text}\n");
                                let mut inbox_options = std::fs::OpenOptions::new();
                                inbox_options.create(true).append(true);
                                {
                                    use std::os::unix::fs::OpenOptionsExt as _;
                                    inbox_options.mode(0o600);
                                }
                                match inbox_options.open(&inbox)
                                {
                                    Ok(mut f) => {
                                        let _ = f.write_all(line.as_bytes());
                                        let _ = f.sync_data();
                                    }
                                    Err(e) => eprintln!("daemon: inbox write failed: {e}"),
                                }
                            }
                        }
                        Some(Ok(Message::Ping(p))) => {
                            let _ = ws.send(Message::Pong(p)).await;
                        }
                        Some(Ok(Message::Close(_))) | None => {
                            eprintln!("daemon: connection closed, reconnecting");
                            break;
                        }
                        Some(Ok(_)) => {}
                        Some(Err(e)) => {
                            eprintln!("daemon: ws error: {e}, reconnecting");
                            break;
                        }
                        }
                    }
                }
            }
            Err(e) => eprintln!("daemon: connect failed: {e}"),
        }
        sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

/// File-based watcher: exits 0 printing new inbox lines and
/// write-queue wake lines as soon as complete lines appear in
/// either file. Does not touch the WebSocket connection, so
/// La présence de l'agent ne clignote pas. Offsets persistants rétrocompatibles
/// (ancien format entier nu lu, nouveau format JSON écrit).
async fn watch() -> ExitCode {
    let inbox = inbox_path();
    let wake = wake_path();
    let state_path = watch_state_path();
    let mut offsets =
        parse_watch_offsets(&std::fs::read_to_string(&state_path).unwrap_or_default());
    let deadline = Instant::now() + WATCH_DEADLINE;
    eprintln!("watching (inbox + write-queue wake files, daemon keeps presence)");
    loop {
        let inbox_lines = poll_complete_lines(&inbox, &mut offsets.inbox_offset);
        let wake_lines = poll_complete_lines(&wake, &mut offsets.wake_offset);
        if inbox_lines.is_some() || wake_lines.is_some() {
            for line in inbox_lines.iter().flatten() {
                println!("{line}");
            }
            for line in wake_lines.iter().flatten() {
                println!("{line}");
            }
            let _ = std::fs::write(&state_path, serialize_watch_offsets(offsets));
            return ExitCode::SUCCESS;
        }
        if Instant::now() >= deadline {
            eprintln!("watch: 25 min deadline reached, no message");
            return ExitCode::from(2);
        }
        sleep(Duration::from_millis(200)).await;
    }
}

async fn send_frame(token: &str, frame: String, settle: bool) -> ExitCode {
    let mut last_err = String::new();
    for attempt in 1..=3 {
        match connect_ws(token).await {
            Ok(mut ws) => {
                if let Err(e) = ws.send(Message::Text(frame.clone().into())).await {
                    last_err = format!("send failed: {e}");
                    eprintln!("send: attempt {attempt}: {last_err}");
                    continue;
                }
                if settle {
                    sleep(Duration::from_millis(300)).await;
                }
                let _ = ws.close(None).await;
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                last_err = e;
                eprintln!("send: attempt {attempt}: connect failed: {last_err}");
            }
        }
        if attempt < 3 {
            sleep(Duration::from_secs(2)).await;
        }
    }
    eprintln!("send: giving up: {last_err}");
    ExitCode::FAILURE
}

/// Diagnostic local (sans WS ni token) : collecte réelle.
/// Deux échantillons espacés de 3 s pour un CPU % réel (pas null),
/// écrit eve-system.example.json (ou le chemin passé en arg 2).
async fn cmd_system_sample(args: &[String]) -> ExitCode {
    let out_path = args
        .get(2)
        .cloned()
        .unwrap_or_else(|| "eve-system.example.json".to_string());
    let mut collector = system::SystemCollector::new();
    let _ = collector.collect();
    sleep(Duration::from_secs(3)).await;
    let snapshot = collector.collect();
    let text = serde_json::to_string_pretty(&snapshot).unwrap_or_default();
    match std::fs::write(&out_path, format!("{text}\n")) {
        Ok(()) => {
            println!("{text}");
            eprintln!("system-sample: written to {out_path}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("system-sample: write failed: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Diagnostic local (sans connexion) : imprime eve-info.
fn cmd_info() -> ExitCode {
    let roots = info_roots();
    if let Err(message) = roots.validate() {
        eprintln!("info: {message}");
        return ExitCode::FAILURE;
    }
    let mut cache = info::ToolCache::new();
    let tools = cache.get_or_probe(&info::probe_tool_production);
    let info = info::generate_eve_info(&roots, &tools, chrono::Local::now());
    match serde_json::to_string_pretty(&info) {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("info: serialization failed: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Succès CLI info-write : `pending` (dépôt en file) et `conflict`
/// sortent en 0 comme `ok` ; seul `error` échoue.
fn info_write_is_success(result: &serde_json::Value) -> bool {
    result["status"] != "error"
}

/// Diagnostic local : écriture protégée hors WS. Contenu lu sur stdin ;
/// racines dérivées de la configuration (copie temporaire possible via
/// EVE_HOME_DIR/EVE_STATE_DIR). Imprime le résultat JSON (`pending` :
/// le dépôt en file est le succès).
fn cmd_info_write(args: &[String]) -> ExitCode {
    use std::io::Read as _;
    let (Some(path_key), Some(base_sha256)) = (args.get(2), args.get(3)) else {
        eprintln!("usage: eve-bridge info-write <path_key> <base_sha256> < content");
        return ExitCode::from(64);
    };
    let mut content = String::new();
    if std::io::stdin().read_to_string(&mut content).is_err() {
        eprintln!("info-write: stdin read failed");
        return ExitCode::FAILURE;
    }
    let req = info::EveFileWriteReq {
        id: uuid::Uuid::new_v4().to_string(),
        path_key: path_key.clone(),
        content,
        base_sha256: base_sha256.clone(),
    };
    let (result, _info_refresh) =
        info::handle_eve_file_write(&info_roots(), &req, chrono::Local::now());
    println!("{result}");
    if info_write_is_success(&result) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Diagnostic local (sans WS ni token) : exécute une
/// commande via le module command et imprime la trame résultat.
fn cmd_command(args: &[String]) -> ExitCode {
    if args.len() < 3 {
        eprintln!("usage: eve-bridge command \"<commande>\"");
        return ExitCode::from(64);
    }
    let cmd = args[2..].join(" ");
    let runner = command::CommandRunner::new();
    let id = uuid::Uuid::new_v4().to_string();
    let result = runner.run(&id, &cmd);
    let frame = command::result_frame(&id, &result);
    match serde_json::from_str::<serde_json::Value>(&frame)
        .ok()
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
    {
        Some(text) => println!("{text}"),
        None => println!("{frame}"),
    }
    if result.exit == Some(0) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("");
    // Sous-commandes locales dispatchées avant read_token (preuves sans WS).
    match cmd {
        "system-sample" => return cmd_system_sample(&args).await,
        "info" => return cmd_info(),
        "info-write" => return cmd_info_write(&args),
        "command" => return cmd_command(&args),
        _ => {}
    }
    let token = match read_token() {
        Ok(t) => t,
        Err(code) => return code,
    };
    match cmd {
        "daemon" => daemon(&token).await,
        "watch" => watch().await,
        "send" => {
            let text = match args.get(2) {
                Some(t) => t.clone(),
                None => {
                    eprintln!("usage: eve-bridge send \"text\"");
                    return ExitCode::from(64);
                }
            };
            let frame = serde_json::json!({
                "type": "msg",
                "id": uuid::Uuid::new_v4().to_string(),
                "ts": chrono::Utc::now().to_rfc3339(),
                "from": config::Config::from_env().agent_name,
                "text": text,
            })
            .to_string();
            let code = send_frame(&token, frame, true).await;
            if code == ExitCode::SUCCESS {
                println!("sent");
            }
            code
        }
        "typing" => {
            let frame = serde_json::json!({"type": "typing", "from": config::Config::from_env().agent_name}).to_string();
            send_frame(&token, frame, false).await
        }
        _ => {
            eprintln!("usage: eve-bridge <daemon|watch|send \"text\"|typing|system-sample [path]|info|info-write <path_key> <base_sha256>|command \"<commande>\">");
            ExitCode::from(64)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ws_request_header_bearer_url_sans_token() {
        let req = ws_request("192.0.2.10", 8765, "tok").unwrap();
        assert_eq!(req.headers().get("authorization").unwrap(), "Bearer tok");
        assert_eq!(req.uri().to_string(), "ws://192.0.2.10:8765/?role=bridge");
        assert!(!req.uri().to_string().contains("tok"));
    }

    #[test]
    fn prepare_daemon_state_cree_etat_700_et_inbox_600() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("etat");
        let inbox = state.join("inbox.jsonl");
        prepare_daemon_state(&state, &inbox).unwrap();
        let mode =
            |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&state), 0o700);
        assert_eq!(mode(&inbox), 0o600);
        // Idempotent, et resserre un inbox préexistant trop ouvert
        // sans toucher son contenu.
        std::fs::write(&inbox, "{\"from\":\"user\"}\n").unwrap();
        std::fs::set_permissions(&inbox, std::fs::Permissions::from_mode(0o644)).unwrap();
        prepare_daemon_state(&state, &inbox).unwrap();
        assert_eq!(mode(&inbox), 0o600);
        assert_eq!(
            std::fs::read_to_string(&inbox).unwrap(),
            "{\"from\":\"user\"}\n"
        );
    }

    #[test]
    fn snapshot_wraps_source_and_survives_missing_source() {
        let s = build_snapshot(
            Some(
                r#"{"agents":[{"task":"Console","status":"running"}],"tasks":[{"label":"x","done":false}]}"#,
            ),
            Some("2026-01-14T22:00:00+01:00"),
        );
        assert_eq!(s["agents"][0]["task"], "Console");
        assert_eq!(s["tasks"][0]["done"], false);
        assert_eq!(s["inbox_last_ts"], "2026-01-14T22:00:00+01:00");
        assert!(s["generated_at"].as_str().is_some());
        let empty = build_snapshot(None, None);
        assert_eq!(empty["agents"].as_array().unwrap().len(), 0);
        let broken = build_snapshot(Some("pas du json"), None);
        assert_eq!(broken["tasks"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn watch_state_ancien_format_entier_nu() {
        let offsets = parse_watch_offsets("123\n");
        assert_eq!(offsets.inbox_offset, 123);
        assert_eq!(offsets.wake_offset, 0);
    }

    #[test]
    fn watch_state_nouveau_format_json_aller_retour() {
        let offsets = WatchOffsets {
            inbox_offset: 42,
            wake_offset: 7,
        };
        let text = serialize_watch_offsets(offsets);
        let parsed = parse_watch_offsets(&text);
        assert_eq!(parsed, offsets);
        let from_json = parse_watch_offsets(r#"{"inbox_offset":9,"wake_offset":3}"#);
        assert_eq!(from_json.inbox_offset, 9);
        assert_eq!(from_json.wake_offset, 3);
    }

    #[test]
    fn watch_state_illisible_zero() {
        assert_eq!(parse_watch_offsets("pas un état"), WatchOffsets::default());
        assert_eq!(parse_watch_offsets(""), WatchOffsets::default());
        let partial = parse_watch_offsets(r#"{"inbox_offset":5}"#);
        assert_eq!(partial.inbox_offset, 5);
        assert_eq!(partial.wake_offset, 0);
    }

    #[test]
    fn watch_detecte_lignes_completes_inbox_et_wake() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = dir.path().join("inbox.jsonl");
        let wake = dir.path().join("wake.jsonl");
        // Ligne partielle (sans \n) : rien à livrer, offset inchangé.
        std::fs::write(&wake, r#"{"type":"eve_write_request""#).unwrap();
        let mut wake_offset = 0u64;
        assert!(poll_complete_lines(&wake, &mut wake_offset).is_none());
        assert_eq!(wake_offset, 0);
        // Ligne complétée + seconde ligne : livrées telles quelles.
        std::fs::write(
            &wake,
            "{\"type\":\"eve_write_request\",\"id\":\"a\"}\n{\"type\":\"eve_write_request\",\"id\":\"b\"}\n",
        )
        .unwrap();
        let lines = poll_complete_lines(&wake, &mut wake_offset).expect("wake détecté");
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("\"id\":\"a\""));
        assert!(lines[1].contains("\"id\":\"b\""));
        // Rien de nouveau : pas de redélivrance.
        assert!(poll_complete_lines(&wake, &mut wake_offset).is_none());
        // Inbox : même mécanique, offset indépendant.
        std::fs::write(&inbox, "{\"from\":\"user\"}\n").unwrap();
        let mut inbox_offset = 0u64;
        let lines = poll_complete_lines(&inbox, &mut inbox_offset).expect("inbox détecté");
        assert_eq!(lines, vec!["{\"from\":\"user\"}".to_string()]);
        // Fichier réinitialisé (plus court que l'offset) : reprise à 0.
        std::fs::write(&inbox, "x\n").unwrap();
        let lines = poll_complete_lines(&inbox, &mut inbox_offset).expect("reset détecté");
        assert_eq!(lines, vec!["x".to_string()]);
        // Fichier absent : rien.
        assert!(poll_complete_lines(&dir.path().join("absent.jsonl"), &mut inbox_offset).is_none());
    }

    #[test]
    fn poll_octet_utf8_invalide_ne_bloque_pas() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inbox.jsonl");
        std::fs::write(&path, b"a\xffb\n").unwrap();
        let mut offset = 0u64;
        let lines =
            poll_complete_lines(&path, &mut offset).expect("ligne livrée malgré l'octet invalide");
        assert_eq!(lines.len(), 1);
        assert!(lines[0].starts_with('a') && lines[0].ends_with('b'));
        assert_eq!(offset, 4, "offset avancé en octets bruts");
        assert!(poll_complete_lines(&path, &mut offset).is_none());
    }

    #[test]
    fn poll_lit_seulement_les_octets_nouveaux_et_grosse_ligne() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wake.jsonl");
        // Préfixe déjà consommé de 300 Kio, puis une ligne de 300 Kio
        // (> plafond de chunk 256 Kio) et une petite ligne.
        let prefix = format!("{}\n", "p".repeat(300 * 1024));
        let big_line = "x".repeat(300 * 1024);
        std::fs::write(&path, format!("{prefix}{big_line}\nfin\n")).unwrap();
        let mut offset = prefix.len() as u64;
        let lines = poll_complete_lines(&path, &mut offset).expect("nouvelles lignes");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].len(), 300 * 1024);
        assert_eq!(lines[1], "fin");
        assert_eq!(
            offset,
            (prefix.len() + big_line.len() + 1 + 4) as u64,
            "offset en fin de fichier"
        );
        // Ligne partielle longue sans newline : rien, offset inchangé.
        let partial = dir.path().join("partial.jsonl");
        std::fs::write(&partial, "y".repeat(300 * 1024)).unwrap();
        let mut poffset = 0u64;
        assert!(poll_complete_lines(&partial, &mut poffset).is_none());
        assert_eq!(poffset, 0);
    }

    #[test]
    fn reprise_apres_panic_mutex_collecteur() {
        let dir = tempfile::tempdir().unwrap();
        let roots = info::Roots::from_home(dir.path().to_path_buf());
        std::fs::create_dir_all(roots.journal_path.parent().unwrap()).unwrap();
        std::fs::write(roots.config_path(info::ConfigKey::Tools), "initial\n").unwrap();
        let base = info::sha256_hex(b"initial\n");
        let req = info::EveFileWriteReq {
            id: uuid::Uuid::new_v4().to_string(),
            path_key: "tools".to_string(),
            content: "nouveau\n".to_string(),
            base_sha256: base,
        };
        let id = req.id.clone();
        let (resp, _) = info::handle_eve_file_write(&roots, &req, chrono::Local::now());
        assert_eq!(resp["status"], "pending");
        let results = roots.write_queue_dir.join("results");
        std::fs::create_dir_all(&results).unwrap();
        std::fs::write(
            results.join(format!("{id}.json")),
            serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "error", "error": "échec simulé",
            })
            .to_string(),
        )
        .unwrap();
        // Empoisonne le mutex : un thread panique en tenant le verrou.
        let collector = std::sync::Arc::new(std::sync::Mutex::new(info::AckCollector::new()));
        let poisoner = collector.clone();
        let _ = std::thread::spawn(move || {
            let _guard = poisoner.lock().unwrap();
            panic!("panic simulée pendant collect");
        })
        .join();
        assert!(collector.is_poisoned());
        // Le tick suivant fonctionne malgré le poison.
        let deliveries = lock_collector(&collector).collect(&roots, chrono::Local::now());
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].frame["status"], "error");
        lock_collector(&collector).cleanup(&deliveries[0].cleanup_paths);
        assert!(lock_collector(&collector)
            .collect(&roots, chrono::Local::now())
            .is_empty());
    }

    #[test]
    fn cleanup_prefixe_echec_au_second_envoi() {
        let dir = tempfile::tempdir().unwrap();
        let roots = info::Roots::from_home(dir.path().to_path_buf());
        std::fs::create_dir_all(roots.journal_path.parent().unwrap()).unwrap();
        std::fs::write(roots.config_path(info::ConfigKey::Tools), "initial\n").unwrap();
        let base = info::sha256_hex(b"initial\n");
        let mut ids = Vec::new();
        for _ in 0..2 {
            let req = info::EveFileWriteReq {
                id: uuid::Uuid::new_v4().to_string(),
                path_key: "tools".to_string(),
                content: "nouveau\n".to_string(),
                base_sha256: base.clone(),
            };
            ids.push(req.id.clone());
            let (resp, _) = info::handle_eve_file_write(&roots, &req, chrono::Local::now());
            assert_eq!(resp["status"], "pending");
            let results = roots.write_queue_dir.join("results");
            std::fs::create_dir_all(&results).unwrap();
            std::fs::write(
                results.join(format!("{}.json", req.id)),
                serde_json::json!({
                    "schema": 1, "type": "eve_file_write_result", "id": req.id,
                    "status": "error", "error": "échec simulé",
                })
                .to_string(),
            )
            .unwrap();
        }
        let deliveries = info::collect_write_acks(&roots);
        assert_eq!(deliveries.len(), 2);
        // Échec simulé au 2e envoi (index 1) : préfixe = 1re livraison.
        let (cleanup_paths, need_info) = plan_batch_cleanup(&deliveries, Some(1));
        assert_eq!(cleanup_paths.len(), 3);
        assert!(!need_info);
        let mut collector = info::AckCollector::new();
        collector.cleanup(&cleanup_paths);
        // 1re livraison nettoyée, 2e conservée pour la reconnexion.
        let first_id = &deliveries[0].frame["id"].as_str().unwrap().to_string();
        let second_id = &deliveries[1].frame["id"].as_str().unwrap().to_string();
        assert!(!roots
            .write_queue_dir
            .join(format!("{first_id}.json"))
            .exists());
        assert!(roots
            .write_queue_dir
            .join(format!("{second_id}.json"))
            .exists());
        let redelivered = collector.collect(&roots, chrono::Local::now());
        assert_eq!(redelivered.len(), 1);
        assert_eq!(redelivered[0].frame["id"], *second_id);
        // Sans échec : tout le lot est nettoyé.
        let (all_paths, _) = plan_batch_cleanup(&deliveries, None);
        assert_eq!(all_paths.len(), 6);
        // Échec au 1er envoi : rien n'est nettoyé.
        let (none_paths, none_info) = plan_batch_cleanup(&deliveries, Some(0));
        assert!(none_paths.is_empty());
        assert!(!none_info);
    }

    #[test]
    fn poll_ligne_4mio_frontiere_utf8() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inbox.jsonl");
        // 4 Mio - 1 octets 'a', puis 'é' (C3 A9) à cheval sur le
        // plafond, puis "b\n" : la première livraison recule à la
        // frontière UTF-8 (4 Mio - 1), la seconde livre "éb".
        let mut content = vec![b'a'; MAX_POLL_LINE_BYTES - 1];
        content.extend_from_slice("é".as_bytes());
        content.extend_from_slice(b"b\n");
        std::fs::write(&path, &content).unwrap();
        let mut offset = 0u64;
        let first = poll_complete_lines(&path, &mut offset).expect("première livraison");
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].len(), MAX_POLL_LINE_BYTES - 1);
        assert!(first[0].bytes().all(|b| b == b'a'));
        assert_eq!(offset, (MAX_POLL_LINE_BYTES - 1) as u64);
        let second = poll_complete_lines(&path, &mut offset).expect("seconde livraison");
        assert_eq!(second, vec!["éb".to_string()]);
        assert_eq!(offset, content.len() as u64);
    }

    #[test]
    fn poll_fifo_sans_blocage() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("inbox.jsonl");
        let c_path = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: c_path NUL-terminé, vivant pendant l'appel ; retour vérifié.
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        let mut offset = 0u64;
        assert!(poll_complete_lines(&fifo, &mut offset).is_none());
        assert_eq!(offset, 0);
    }

    #[test]
    fn info_write_pending_et_conflict_succes_error_echec() {
        assert!(info_write_is_success(
            &serde_json::json!({"status": "pending"})
        ));
        assert!(info_write_is_success(
            &serde_json::json!({"status": "conflict"})
        ));
        assert!(info_write_is_success(&serde_json::json!({"status": "ok"})));
        assert!(!info_write_is_success(
            &serde_json::json!({"status": "error"})
        ));
    }

    #[test]
    fn file_renvoi_conserve_dans_l_ordre_et_borne_128() {
        let frame = |id: &str| command::result_frame(id, &command::CommandResult::refused("x"));
        let mut pending = PendingResultFrames::default();
        pending.push(frame("a")).unwrap();
        pending.push(frame("b")).unwrap();
        // Envoi échoué : la tête reste en file, rien n'est consommé.
        assert_eq!(pending.front(), Some(&frame("a")));
        assert_eq!(pending.len(), 2);
        // Envoi réussi : seule la tête part, l'ordre est conservé.
        pending.pop_front();
        assert_eq!(pending.front(), Some(&frame("b")));
        pending.pop_front();
        assert!(pending.front().is_none());
        // Borne alignée sur le pending serveur : 128 acceptées,
        // la 129e est refusée avec son seul id (jamais le contenu).
        for i in 0..MAX_PENDING_RESULT_FRAMES {
            pending.push(frame(&format!("id-{i}"))).unwrap();
        }
        assert_eq!(pending.len(), MAX_PENDING_RESULT_FRAMES);
        assert_eq!(pending.push(frame("id-trop")), Err("id-trop".to_string()));
        assert_eq!(pending.len(), MAX_PENDING_RESULT_FRAMES);
        assert_eq!(pending.front(), Some(&frame("id-0")));
    }

    #[test]
    fn panic_execution_produit_trame_refusee_explicite() {
        let result = run_catching_panic(|| panic!("boom injecté"));
        assert_eq!(result.exit, None);
        let error = result.error.clone().expect("erreur explicite attendue");
        assert!(error.contains("panic"), "error={error}");
        let frame: serde_json::Value =
            serde_json::from_str(&command::result_frame("id-panic", &result)).unwrap();
        assert_eq!(frame["type"], "eve_command_result");
        assert_eq!(frame["id"], "id-panic");
        assert!(frame["exit"].is_null());
        assert_eq!(frame["error"], error);
        // Sans panic, le résultat passe tel quel.
        let ok = run_catching_panic(|| command::CommandResult::refused("normal"));
        assert_eq!(ok.error.as_deref(), Some("normal"));
    }

    #[tokio::test]
    async fn doublon_silencieux_aucune_trame_sans_ecraser() {
        let runner = std::sync::Arc::new(command::CommandRunner::new());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        assert!(runner.register("doublon"));
        // Doublon : refus interne (register/run, test command.rs)
        // mais aucune trame envoyée — le silence évite qu'un refus
        // devienne le résultat historisé après un retry même id.
        let dispatched = dispatch_eve_command(
            &runner,
            &tx,
            command::EveCommandReq {
                id: "doublon".to_string(),
                cmd: "echo ne-doit-pas-tourner".to_string(),
            },
        );
        assert!(!dispatched);
        assert!(rx.try_recv().is_err(), "aucune trame pour un doublon");
        // L'entrée d'origine est intacte : toujours annulable.
        assert!(runner.cancel("doublon"));
        // Une commande fraîche part et son résultat revient par le canal.
        assert!(dispatch_eve_command(
            &runner,
            &tx,
            command::EveCommandReq {
                id: "fraiche".to_string(),
                cmd: "echo ok".to_string(),
            },
        ));
        let frame = rx.recv().await.expect("résultat attendu");
        let v: serde_json::Value = serde_json::from_str(&frame).unwrap();
        assert_eq!(v["id"], "fraiche");
        assert_eq!(v["exit"], 0);
    }
}
