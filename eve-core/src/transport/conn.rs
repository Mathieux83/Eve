//! Connexion entrante : aiguillage HTTP / WebSocket.
use super::*;

pub(super) async fn handle_conn(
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

pub(super) async fn handle_stream<S>(state: Arc<AppState>, mut stream: S, peer: SocketAddr)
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
    if !state.cfg.origin_allowed_for_host(
        head.headers.get("origin").map(|s| s.as_str()),
        head.headers.get("host").map(|s| s.as_str()),
    ) {
        log(&format!("refus origine non autorisée depuis {}", peer.ip()));
        write_error(
            &mut stream,
            &ApiError::new("forbidden_scope", "Origine non autorisée"),
        )
        .await;
        return;
    }
    let path_only = head.path.split('?').next().unwrap_or("").to_string();
    if head.method == "OPTIONS" && is_cors_path(&path_only) {
        let cors = cors_headers(
            head.headers.get("origin").map(|s| s.as_str()),
            &state.cfg.origins,
        );
        write_cors_preflight(&mut stream, &cors).await;
        return;
    }
    // Dashboard mobile iPhone (point 5.3 corrige) : vrai Eve Dashboard
    // embarque, aucun secret dans les assets, servi avant auth mais apres
    // allowlist de pairs + origine. Token fragment QR ou colle, localStorage,
    // hello WSS meme origine lecture seule. Assets exact-match uniquement.
    if head.method == "GET"
        && (path_only == "/iphone"
            || path_only == "/iphone/"
            || path_only.starts_with("/assets/")
            || path_only == "/favicon.svg"
            || path_only.starts_with("/theme-init.js"))
    {
        // cache-control: no-store ajoute par write_text_h (Sara) : pas de doublon.
        let headers = format!(
            "referrer-policy: no-referrer\r\nx-content-type-options: nosniff\r\n{}",
            crate::dashboard_web::DASHBOARD_CSP
        );
        match crate::dashboard_web::dashboard_asset(&path_only) {
            Some(asset) => {
                let cache = if asset.immutable {
                    "public, max-age=31536000, immutable"
                } else {
                    "no-store"
                };
                let headers = format!(
                    "cache-control: {cache}\r\nreferrer-policy: no-referrer\r\nx-content-type-options: nosniff\r\n{}",
                    crate::dashboard_web::DASHBOARD_CSP
                );
                write_asset(&mut stream, asset.content_type, asset.bytes, &headers).await;
            }
            None if path_only == "/iphone" || path_only == "/iphone/" => {
                write_text_h(
                    &mut stream,
                    503,
                    "text/html; charset=utf-8",
                    crate::dashboard_web::DASHBOARD_MISSING_HTML,
                    &headers,
                )
                .await;
            }
            None => {
                write_error(
                    &mut stream,
                    &ApiError::new("not_found", "Asset dashboard introuvable"),
                )
                .await;
            }
        }
        return;
    }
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
            Some(token) => match state.auth.authenticate_reason(Some(&token), None) {
                Ok(p) => Some(p),
                Err((e, reason)) => {
                    log(&format!(
                        "refus WS auth en-tete depuis {}: {} ({})",
                        peer.ip(),
                        e.code,
                        reason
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
        // Panneau étape 6 : contenu 512 Kio échappé JSON jusqu'à ~3 Mio ;
        // borne transport 4 Mio, borne applicative 64 Kio hors panel.*
        // appliquée dans ws_session avant désérialisation métier.
        config.max_message_size = Some(crate::panel::MAX_PANEL_FRAME_BYTES);
        config.max_frame_size = Some(crate::panel::MAX_PANEL_FRAME_BYTES);
        match tokio_tungstenite::accept_async_with_config(prefixed, Some(config)).await {
            Ok(ws) => ws_session(state, ws, peer, header_principal).await,
            Err(e) => log(&format!("WS handshake échoué depuis {}: {e}", peer.ip())),
        }
        return;
    }
    handle_http(&state, &mut stream, &head, &path_only, peer).await;
}

pub(super) fn query_param(path: &str, key: &str) -> String {
    path.split('?')
        .nth(1)
        .unwrap_or("")
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.replace("%20", " ").replace('+', " "))
        .unwrap_or_default()
}
