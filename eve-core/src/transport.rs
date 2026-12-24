//! Transport (§5.4, point 1.1) : un seul port, HTTP /api/v1 + WebSocket /ws.
//! TLS rustls réel si cert/key fournis ; sinon shadow explicite (D2 bloqué :
//! dashboard Tailscale HTTPS à activer par Mathieux) sur loopback+tailnet
//! chiffré WireGuard, health `tls=pending_tailscale_dashboard`. Jamais LAN/public.
use crate::auth::{AuthStore, Principal};
use crate::config::Config;
use crate::hub::Hub;
use crate::protocol::{
    reserved_stage, ApiError, Envelope, Kind, MAX_FRAME_BYTES, PROTOCOL_VERSION,
};
use crate::v5::{read_shadow, ShadowSnapshot, V5Paths};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Cursor;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;

pub struct AppState {
    pub cfg: Config,
    pub auth: AuthStore,
    pub hub: Arc<Hub>,
    pub v5_paths: V5Paths,
    pub started: Instant,
    pub shadow: RwLock<Option<ShadowSnapshot>>,
    pub shadow_error: RwLock<Option<String>>,
}

impl AppState {
    pub fn new(cfg: Config, auth: AuthStore, hub: Arc<Hub>) -> Arc<Self> {
        let v5_paths = V5Paths::resolve(
            cfg.v5_status.clone(),
            cfg.v5_chat.clone(),
            cfg.v5_commands.clone(),
        );
        Arc::new(Self {
            cfg,
            auth,
            hub,
            v5_paths,
            started: Instant::now(),
            shadow: RwLock::new(None),
            shadow_error: RwLock::new(None),
        })
    }
    /// Relit la v5 (lecture seule), met à jour le cache, publie un delta coalescé si les compteurs changent.
    pub fn refresh_shadow(&self, publish_delta: bool) -> Result<(), String> {
        match read_shadow(&self.v5_paths) {
            Ok(snap) => {
                let changed = {
                    let cache = self.shadow.read().unwrap();
                    cache
                        .as_ref()
                        .map(|old| old.counters != snap.counters)
                        .unwrap_or(true)
                };
                if changed && publish_delta {
                    let env = self.hub.event(
                        "sys.shadow_delta",
                        "sys",
                        json!({
                            "source": "v5-shadow",
                            "generated_at": snap.generated_at,
                            "counters": snap.counters,
                        }),
                    );
                    self.hub.publish_coalesced(env);
                    let _ = self.hub.store().save_projection("shadow-overview", &json!({
                        "source": "v5-shadow", "generated_at": snap.generated_at, "counters": snap.counters,
                    }));
                }
                *self.shadow.write().unwrap() = Some(snap);
                *self.shadow_error.write().unwrap() = None;
                Ok(())
            }
            Err(e) => {
                *self.shadow_error.write().unwrap() = Some(e.clone());
                Err(e)
            }
        }
    }
    fn snapshot_value(&self) -> Result<Value, ApiError> {
        let cache = self.shadow.read().unwrap();
        match cache.as_ref() {
            Some(snap) => Ok(serde_json::to_value(snap).unwrap_or(Value::Null)),
            None => Err(ApiError::new("internal", "Snapshot shadow indisponible")
                .with_details(json!({ "cause": self.shadow_error.read().unwrap().clone() }))),
        }
    }
    fn health_value(&self) -> Value {
        let shadow_ok = self.shadow.read().unwrap().is_some();
        json!({
            "status": if shadow_ok { "ok" } else { "degraded" },
            "version": env!("CARGO_PKG_VERSION"),
            "protocol": PROTOCOL_VERSION,
            "seq_head": self.hub.head_seq(),
            "uptime_s": self.started.elapsed().as_secs(),
            "shadow": true,
            "tls": self.cfg.tls_mode(),
            "tls_warning": if self.cfg.tls_cert.is_none() {
                Value::String("TLS en attente : activer HTTPS Certificates dans le dashboard Tailscale (D2), puis fournir EVE_CORE_TLS_CERT/KEY. Shadow loopback+tailnet WireGuard uniquement.".into())
            } else { Value::Null },
            "subscribers": self.hub.subscriber_count(),
            "clients_configured": !self.auth.is_empty(),
        })
    }
}

fn log(msg: &str) {
    eprintln!("[eve-core {}] {}", crate::protocol::now_iso(), msg);
}

/// Démarre les listeners (un par bind, même port). Retourne les adresses liées.
pub async fn start(state: Arc<AppState>) -> Result<Vec<SocketAddr>, String> {
    let tls_acceptor = build_tls(&state.cfg)?;
    if state.cfg.tls_cert.is_none() {
        log("ATTENTION shadow sans TLS applicatif (tls=pending_tailscale_dashboard) : loopback+tailnet WireGuard uniquement");
    }
    let mut addrs = Vec::new();
    for ip in &state.cfg.binds {
        let listener = TcpListener::bind((*ip, state.cfg.port))
            .await
            .map_err(|e| format!("bind {ip}:{} impossible: {e}", state.cfg.port))?;
        addrs.push(listener.local_addr().map_err(|e| e.to_string())?);
        let state = state.clone();
        let tls = tls_acceptor.clone();
        tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, peer)) => {
                        let state = state.clone();
                        let tls = tls.clone();
                        tokio::spawn(async move {
                            handle_conn(state, stream, peer, tls).await;
                        });
                    }
                    Err(e) => {
                        log(&format!("accept erreur: {e}"));
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
        });
    }
    // Poller v5 lecture seule -> delta coalescé 150 ms.
    {
        let state = state.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_millis(state.cfg.poll_ms.max(100)));
            loop {
                tick.tick().await;
                let _ = state.refresh_shadow(true);
            }
        });
    }
    crate::hub::spawn_coalescer(state.hub.clone());
    Ok(addrs)
}

#[allow(deprecated)] // provider ring explicite (pas d'aws-lc en shadow)
fn build_tls(cfg: &Config) -> Result<Option<tokio_rustls::TlsAcceptor>, String> {
    let (Some(cert_path), Some(key_path)) = (&cfg.tls_cert, &cfg.tls_key) else {
        return Ok(None);
    };
    let cert_file =
        std::fs::File::open(cert_path).map_err(|e| format!("cert TLS illisible: {e}"))?;
    let certs: Vec<_> = rustls_pemfile::certs(&mut std::io::BufReader::new(cert_file))
        .collect::<Result<_, _>>()
        .map_err(|e| format!("cert TLS invalide: {e}"))?;
    if certs.is_empty() {
        return Err("cert TLS vide".into());
    }
    let key_file = std::fs::File::open(key_path).map_err(|e| format!("clé TLS illisible: {e}"))?;
    let key = rustls_pemfile::private_key(&mut std::io::BufReader::new(key_file))
        .map_err(|e| format!("clé TLS invalide: {e}"))?
        .ok_or("clé TLS absente du fichier")?;
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| format!("TLS versions: {e}"))?
    .with_no_client_auth()
    .with_single_cert(certs, key)
    .map_err(|e| format!("config TLS invalide: {e}"))?;
    Ok(Some(tokio_rustls::TlsAcceptor::from(Arc::new(config))))
}

/// Flux préfixé par les octets déjà lus (en-tête HTTP) pour le handshake WS.
struct Prefixed<S> {
    prefix: Cursor<Vec<u8>>,
    inner: S,
}
impl<S: AsyncRead + Unpin> AsyncRead for Prefixed<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.prefix.position() < self.prefix.get_ref().len() as u64 {
            let pos = self.prefix.position() as usize;
            let data = &self.prefix.get_ref()[pos..];
            let n = data.len().min(buf.remaining());
            buf.put_slice(&data[..n]);
            self.prefix.set_position((pos + n) as u64);
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}
impl<S: AsyncWrite + Unpin> AsyncWrite for Prefixed<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

struct RequestHead {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    raw: Vec<u8>,
}

async fn read_head<S: AsyncRead + Unpin>(stream: &mut S) -> Option<RequestHead> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 1024];
    let deadline = tokio::time::sleep(Duration::from_secs(10));
    tokio::pin!(deadline);
    loop {
        if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 16 * 1024 {
            break;
        }
        tokio::select! {
            _ = &mut deadline => return None,
            n = stream.read(&mut chunk) => {
                match n {
                    Ok(0) => break,
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    Err(_) => return None,
                }
            }
        }
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    let mut lines = text.lines();
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_lowercase(), v.trim().to_string());
        }
    }
    Some(RequestHead {
        method,
        path,
        headers,
        raw: buf,
    })
}

async fn write_json<S: AsyncWrite + Unpin>(stream: &mut S, status: u16, body: &Value) {
    let text = body.to_string();
    let reason = match status {
        200 => "OK",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        413 => "Payload Too Large",
        426 => "Upgrade Required",
        429 => "Too Many Requests",
        501 => "Not Implemented",
        422 => "Unprocessable Entity",
        _ => "Internal Server Error",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
        text.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.flush().await;
}

async fn write_error<S: AsyncWrite + Unpin>(stream: &mut S, err: &ApiError) {
    write_json(
        stream,
        err.http_status(),
        &serde_json::to_value(err).unwrap_or(Value::Null),
    )
    .await;
}

fn bearer(head: &RequestHead) -> Option<String> {
    head.headers
        .get("authorization")
        .and_then(|v| v.strip_prefix("Bearer ").map(|s| s.trim().to_string()))
}

async fn handle_conn(
    state: Arc<AppState>,
    stream: TcpStream,
    peer: SocketAddr,
    tls: Option<tokio_rustls::TlsAcceptor>,
) {
    match tls {
        Some(acceptor) => match acceptor.accept(stream).await {
            Ok(tls_stream) => handle_stream(state, tls_stream, peer).await,
            Err(e) => log(&format!("TLS handshake refusé depuis {}: {e}", peer.ip())),
        },
        None => handle_stream(state, stream, peer).await,
    }
}

async fn handle_stream<S>(state: Arc<AppState>, mut stream: S, peer: SocketAddr)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    if !state.cfg.peer_allowed(peer.ip()) {
        log(&format!("refus hors allowlist: {}", peer.ip()));
        write_error(&mut stream, &ApiError::unauthorized()).await;
        return;
    }
    let Some(head) = read_head(&mut stream).await else {
        return;
    };
    if !state
        .cfg
        .origin_allowed(head.headers.get("origin").map(|s| s.as_str()))
    {
        log(&format!("refus origine non autorisée depuis {}", peer.ip()));
        write_error(
            &mut stream,
            &ApiError::new("forbidden_scope", "Origine non autorisée"),
        )
        .await;
        return;
    }
    let path_only = head.path.split('?').next().unwrap_or("").to_string();
    let is_ws = head
        .headers
        .get("upgrade")
        .map(|v| v.eq_ignore_ascii_case("websocket"))
        .unwrap_or(false);
    if is_ws {
        if path_only != "/ws" {
            write_error(
                &mut stream,
                &ApiError::new("not_found", "Route WebSocket inconnue"),
            )
            .await;
            return;
        }
        // Auth par en-tête si présent : invalide = refus avant upgrade.
        let header_principal = match bearer(&head) {
            Some(token) => match state.auth.authenticate(Some(&token), None) {
                Ok(p) => Some(p),
                Err(e) => {
                    log(&format!(
                        "refus WS auth en-tête depuis {}: {}",
                        peer.ip(),
                        e.code
                    ));
                    write_error(&mut stream, &e).await;
                    return;
                }
            },
            None => None,
        };
        let prefixed = Prefixed {
            prefix: Cursor::new(head.raw.clone()),
            inner: stream,
        };
        let mut config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default();
        config.max_message_size = Some(MAX_FRAME_BYTES);
        config.max_frame_size = Some(MAX_FRAME_BYTES);
        match tokio_tungstenite::accept_async_with_config(prefixed, Some(config)).await {
            Ok(ws) => ws_session(state, ws, peer, header_principal).await,
            Err(e) => log(&format!("WS handshake échoué depuis {}: {e}", peer.ip())),
        }
        return;
    }
    handle_http(&state, &mut stream, &head, &path_only, peer).await;
}

async fn handle_http<S: AsyncWrite + Unpin>(
    state: &Arc<AppState>,
    stream: &mut S,
    head: &RequestHead,
    path: &str,
    peer: SocketAddr,
) {
    if head.method != "GET" {
        write_error(
            stream,
            &ApiError::new("not_implemented", "Lecture seule en étape 1")
                .with_details(json!({"stage": 1})),
        )
        .await;
        return;
    }
    let token = bearer(head);
    let principal = match state.auth.authenticate(token.as_deref(), None) {
        Ok(p) => p,
        Err(e) => {
            log(&format!(
                "refus HTTP {} depuis {}: {}",
                path,
                peer.ip(),
                e.code
            ));
            write_error(stream, &e).await;
            return;
        }
    };
    let result: Result<Value, ApiError> = match path {
        "/api/v1/health" => Ok(state.health_value()),
        "/api/v1/shadow/overview" => principal.require("agents:read").and_then(|_| {
            let snap = state.snapshot_value()?;
            Ok(json!({
                "source": "v5-shadow",
                "generated_at": snap["generated_at"],
                "counters": snap["counters"],
                "seq_head": state.hub.head_seq(),
                "tls": state.cfg.tls_mode(),
            }))
        }),
        "/api/v1/shadow/agents" => principal.require("agents:read").and_then(|_| {
            let snap = state.snapshot_value()?;
            Ok(json!({ "source": "v5-shadow", "generated_at": snap["generated_at"], "agents": snap["agents"] }))
        }),
        "/api/v1/shadow/snapshot" => principal.require("agents:read").and_then(|_| {
            let mut snap = state.snapshot_value()?;
            snap["seq_head"] = json!(state.hub.head_seq());
            Ok(snap)
        }),
        _ => Err(ApiError::new("not_found", "Endpoint inconnu")),
    };
    match result {
        Ok(body) => write_json(stream, 200, &body).await,
        Err(e) => {
            log(&format!(
                "refus HTTP {} client {}: {}",
                path, principal.client_id, e.code
            ));
            write_error(stream, &e).await;
        }
    }
}

async fn ws_session<S>(
    state: Arc<AppState>,
    ws: tokio_tungstenite::WebSocketStream<Prefixed<S>>,
    peer: SocketAddr,
    header_principal: Option<Principal>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut sink, mut source) = ws.split();
    // Hello obligatoire sous 5 s (§5.2).
    let hello = tokio::time::timeout(Duration::from_secs(5), source.next()).await;
    let hello_env: Envelope = match hello {
        Ok(Some(Ok(Message::Text(text)))) => match serde_json::from_str::<Envelope>(&text) {
            Ok(env) => env,
            Err(_) => {
                send_error(
                    &mut sink,
                    &ApiError::new("validation_failed", "Hello illisible"),
                    None,
                )
                .await;
                return;
            }
        },
        _ => return,
    };
    if hello_env.typ != "sys.hello" || hello_env.kind != Kind::Control {
        send_error(
            &mut sink,
            &ApiError::new("validation_failed", "Premier message: sys.hello attendu"),
            Some(&hello_env),
        )
        .await;
        return;
    }
    let versions: Vec<u64> = hello_env
        .payload
        .get("protocol_versions")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_u64()).collect())
        .unwrap_or_default();
    if !versions.contains(&(PROTOCOL_VERSION as u64)) {
        send_error(
            &mut sink,
            &ApiError::new("protocol_unsupported", "Protocole v1 requis"),
            Some(&hello_env),
        )
        .await;
        return;
    }
    let client_id = hello_env
        .payload
        .get("client_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let principal = match header_principal {
        Some(p) if p.client_id == client_id => p,
        Some(_) => {
            send_error(&mut sink, &ApiError::unauthorized(), Some(&hello_env)).await;
            return;
        }
        None => {
            let token = hello_env.payload.get("token").and_then(|v| v.as_str());
            match state.auth.authenticate(token, Some(&client_id)) {
                Ok(p) => p,
                Err(e) => {
                    log(&format!(
                        "refus WS hello depuis {} client {}: {}",
                        peer.ip(),
                        client_id,
                        e.code
                    ));
                    send_error(&mut sink, &e, Some(&hello_env)).await;
                    return;
                }
            }
        }
    };
    let requested: Vec<String> = hello_env
        .payload
        .get("channels")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_else(|| vec!["sys".into()]);
    // Un client ne reçoit que les canaux de ses scopes (§5.3).
    let channels: Vec<String> = requested
        .into_iter()
        .filter(|c| c == "sys" || (c == "agents" && principal.require("agents:read").is_ok()))
        .collect();
    let channels = if channels.is_empty() {
        vec!["sys".to_string()]
    } else {
        channels
    };

    let mut sub = state.hub.subscribe(channels.clone());
    let welcome = Envelope {
        correlation_id: Some(hello_env.id.clone()),
        ..Envelope::new(
            Kind::Control,
            "sys.welcome",
            "sys",
            "eve-core",
            json!({
                "protocol": PROTOCOL_VERSION,
                "server_version": env!("CARGO_PKG_VERSION"),
                "seq_head": state.hub.head_seq(),
                "channels": channels,
                "client_id": principal.client_id,
                "tls": state.cfg.tls_mode(),
                "shadow": true,
            }),
        )
    };
    if !send_env(&mut sink, &welcome).await {
        state.hub.unsubscribe(sub.id);
        return;
    }
    // Resync : replay si couvert, sinon resync_required + snapshot (§5.3).
    let last_seq = hello_env
        .payload
        .get("last_seq")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    match state.hub.replay(last_seq) {
        Some(events) if last_seq > 0 && !events.is_empty() => {
            for env in events {
                if !send_env(&mut sink, &env).await {
                    break;
                }
            }
        }
        Some(_) if last_seq > 0 => {} // déjà à jour
        _ => {
            if last_seq > 0 {
                let resync = Envelope::new(
                    Kind::Control,
                    "sys.resync_required",
                    "sys",
                    "eve-core",
                    json!({ "channel": "sys", "reason": "hors fenêtre de replay", "seq_head": state.hub.head_seq() }),
                );
                let _ = send_env(&mut sink, &resync).await;
            }
            if principal.require("agents:read").is_ok() {
                if let Ok(snap) = state.snapshot_value() {
                    let mut env =
                        Envelope::new(Kind::Event, "sys.snapshot", "sys", "eve-core", snap);
                    env.seq = Some(state.hub.head_seq());
                    let _ = send_env(&mut sink, &env).await;
                }
            }
        }
    }
    let _ = state.hub.publish(state.hub.event(
        "sys.presence_changed",
        "sys",
        json!({
            "client_id": principal.client_id, "client_kind": principal.kind, "online": true,
            "since": crate::protocol::now_iso(),
        }),
    ));

    let heartbeat = Duration::from_millis(state.cfg.heartbeat_ms.max(100));
    let mut tick = tokio::time::interval(heartbeat);
    let mut last_seen = Instant::now();
    let mut msg_window_start = Instant::now();
    let mut msg_count: u32 = 0;
    loop {
        tokio::select! {
            _ = tick.tick() => {
                if last_seen.elapsed() > heartbeat * 2 + Duration::from_secs(1) {
                    log(&format!("WS heartbeat manqué, fermeture client {}", principal.client_id));
                    break;
                }
                let env = Envelope::new(Kind::Control, "sys.heartbeat", "sys", "eve-core",
                    json!({ "ts": crate::protocol::now_iso() }));
                if !send_env(&mut sink, &env).await { break; }
            }
            pushed = sub.rx.recv() => {
                match pushed {
                    Some(env) => {
                        if !send_env(&mut sink, &env).await { break; }
                    }
                    None => {
                        // File débordée ou désinscrit : slow_consumer puis fermeture (§5.3).
                        let env = Envelope::new(Kind::Control, "sys.slow_consumer", "sys", "eve-core",
                            json!({ "channel": "sys", "dropped": 1 }));
                        let _ = send_env(&mut sink, &env).await;
                        break;
                    }
                }
            }
            incoming = source.next() => {
                let msg = match incoming {
                    Some(Ok(m)) => m,
                    _ => break,
                };
                last_seen = Instant::now();
                if msg_window_start.elapsed() > Duration::from_secs(10) {
                    msg_window_start = Instant::now();
                    msg_count = 0;
                }
                msg_count += 1;
                if msg_count > 120 {
                    send_error(&mut sink, &ApiError::new("rate_limited", "Trop de messages")
                        .with_details(json!({ "retry_after_ms": 1000 })), None).await;
                    break;
                }
                match msg {
                    Message::Text(text) => {
                        if text.len() > MAX_FRAME_BYTES {
                            send_error(&mut sink, &ApiError::new("frame_too_large", "Frame trop grande"), None).await;
                            break;
                        }
                        let env: Envelope = match serde_json::from_str(&text) {
                            Ok(e) => e,
                            Err(_) => {
                                send_error(&mut sink, &ApiError::new("validation_failed", "Enveloppe illisible"), None).await;
                                continue;
                            }
                        };
                        if env.typ == "sys.heartbeat" {
                            continue;
                        }
                        // Étape 1 lecture seule : toute commande métier est refusée typée.
                        let err = match reserved_stage(&env.typ) {
                            Some(stage) => ApiError::not_implemented(stage),
                            None => ApiError::new("validation_failed", "Type inconnu en étape 1"),
                        };
                        log(&format!("refus WS {} client {}: {}", env.typ, principal.client_id, err.code));
                        send_error(&mut sink, &err, Some(&env)).await;
                    }
                    Message::Ping(data) => {
                        let _ = sink.send(Message::Pong(data)).await;
                    }
                    Message::Close(_) => break,
                    _ => {
                        send_error(&mut sink, &ApiError::new("validation_failed", "Binaire réservé étape 8"), None).await;
                    }
                }
            }
        }
    }
    state.hub.unsubscribe(sub.id);
    let _ = state.hub.publish(state.hub.event(
        "sys.presence_changed",
        "sys",
        json!({
            "client_id": principal.client_id, "client_kind": principal.kind, "online": false,
            "since": crate::protocol::now_iso(),
        }),
    ));
}

async fn send_env<S>(
    sink: &mut futures_util::stream::SplitSink<
        tokio_tungstenite::WebSocketStream<Prefixed<S>>,
        Message,
    >,
    env: &Envelope,
) -> bool
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let text = serde_json::to_string(env).unwrap_or_default();
    sink.send(Message::Text(text.into())).await.is_ok()
}

async fn send_error<S>(
    sink: &mut futures_util::stream::SplitSink<
        tokio_tungstenite::WebSocketStream<Prefixed<S>>,
        Message,
    >,
    err: &ApiError,
    cause: Option<&Envelope>,
) where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut env = Envelope::new(
        Kind::Error,
        "sys.error",
        "sys",
        "eve-core",
        serde_json::to_value(err).unwrap_or(Value::Null),
    );
    if let Some(c) = cause {
        env.correlation_id = Some(c.id.clone());
    }
    let _ = send_env(sink, &env).await;
}
