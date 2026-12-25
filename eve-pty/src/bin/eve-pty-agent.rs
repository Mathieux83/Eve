//! eve-pty-agent (VM Linux) : connexion sortante vers le relay du PC via le
//! proxy Tailscale (même route que eve-bridge), PTY bash réel par session.
//! Une session par connexion WebSocket ; reconnect avec backoff.

#[cfg(any(unix, test))]
use std::time::Duration;

/// Timeout de lecture WS de l'agent selon l'état : session ouverte = 2 ms
/// (l'écho PTY n'est relu qu'après ce timeout ; 20 ms ajoutaient ~20 ms à
/// chaque caractère, mesuré), drain saturé (flood) = 1 ms pour garder le
/// débit, pas de session = 20 ms (rien à afficher, CPU épargné).
#[cfg(any(unix, test))]
fn ws_read_timeout(session_open: bool, drain_saturated: bool) -> Duration {
    if drain_saturated {
        Duration::from_millis(1)
    } else if session_open {
        Duration::from_millis(2)
    } else {
        Duration::from_millis(20)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_ws_session_ouverte_court() {
        assert_eq!(ws_read_timeout(true, false), Duration::from_millis(2));
        assert_eq!(ws_read_timeout(true, true), Duration::from_millis(1));
        assert_eq!(ws_read_timeout(false, false), Duration::from_millis(20));
    }
}

#[allow(clippy::items_after_test_module)] // main not-unix apres les tests, structure par OS
#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("eve-pty-agent: Unix uniquement (PTY libc) — rien à lancer sur cet OS");
    std::process::ExitCode::from(2)
}

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    unix::main()
}

#[cfg(unix)]
mod unix {
    use std::io::{ErrorKind, Read, Write};
    use std::net::TcpStream;
    use std::process::ExitCode;
    use std::time::{Duration, Instant};

    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use eve_pty::config;
    use eve_pty::protocol::{self, BrowserFrame, MAX_FRAME};
    use eve_pty::pty::{InputQueue, PtySession};
    use tungstenite::client::client_with_config;
    use tungstenite::protocol::WebSocketConfig;
    use tungstenite::{Message, WebSocket};

    type Ws = WebSocket<TcpStream>;

    fn ws_config() -> WebSocketConfig {
        WebSocketConfig::default()
            .max_message_size(Some(MAX_FRAME))
            .max_frame_size(Some(MAX_FRAME))
    }

    /// TCP via proxy Tailscale : CONNECT vers la cible, comme eve-bridge.
    /// EVE_PTY_DIRECT=1 court-circuite le proxy (tests locaux uniquement).
    fn connect_tcp(target: &str) -> Result<TcpStream, String> {
        if std::env::var("EVE_PTY_DIRECT").as_deref() == Ok("1") {
            let s = TcpStream::connect(target).map_err(|e| format!("connexion directe: {e}"))?;
            // Nagle off : petites frames interactives, le delayed-ACK du
            // tunnel ne doit pas les retenir (relay le fait déjà côté PC).
            let _ = s.set_nodelay(true);
            return Ok(s);
        }
        let proxy_env =
            std::env::var("HTTPS_PROXY").map_err(|_| "HTTPS_PROXY absent".to_string())?;
        // Parse minimal : scheme://[user:pass@]host[:port]/...
        let rest = proxy_env.split("://").nth(1).unwrap_or(&proxy_env);
        let (userinfo, hostport) = match rest.rsplit_once('@') {
            Some((u, h)) => (Some(u), h),
            None => (None, rest),
        };
        let proxy_host = hostport
            .split('/')
            .next()
            .unwrap_or("")
            .split(':')
            .next()
            .unwrap_or("")
            .to_string();
        if proxy_host.is_empty() {
            return Err("HTTPS_PROXY illisible".into());
        }
        let proxy_port: u16 = std::env::var("EVE_PTY_PROXY_PORT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(3130);
        let mut stream = TcpStream::connect((proxy_host.as_str(), proxy_port))
            .map_err(|e| format!("connexion proxy: {e}"))?;
        // Nagle off avant le CONNECT : même raison que le chemin direct.
        let _ = stream.set_nodelay(true);
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .map_err(|e| e.to_string())?;
        stream
            .set_write_timeout(Some(Duration::from_secs(30)))
            .map_err(|e| e.to_string())?;
        let mut auth = String::new();
        if let Some(u) = userinfo {
            if !u.is_empty() {
                auth = format!("Proxy-Authorization: Basic {}\r\n", STANDARD.encode(u));
            }
        }
        let req = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n{auth}\r\n");
        stream
            .write_all(req.as_bytes())
            .map_err(|e| format!("CONNECT écriture: {e}"))?;
        // Lire les en-têtes octet par octet pour ne pas manger le flux WS.
        let mut buf: Vec<u8> = Vec::with_capacity(512);
        let mut byte = [0u8; 1];
        loop {
            let n = stream
                .read(&mut byte)
                .map_err(|e| format!("CONNECT lecture: {e}"))?;
            if n == 0 {
                return Err("proxy fermé pendant CONNECT".into());
            }
            buf.push(byte[0]);
            if buf.ends_with(b"\r\n\r\n") {
                break;
            }
            if buf.len() > 8192 {
                return Err("en-têtes CONNECT trop grands".into());
            }
        }
        let status = String::from_utf8_lossy(&buf);
        let first = status.lines().next().unwrap_or("");
        if !first.contains(" 200 ") {
            return Err(format!("CONNECT refusé: {first}"));
        }
        Ok(stream)
    }

    fn connect_ws(target: &str, token: &str) -> Result<Ws, String> {
        let stream = connect_tcp(target)?;
        let url = format!("ws://{target}/");
        let (mut ws, _resp) = client_with_config(url.as_str(), stream, Some(ws_config()))
            .map_err(|e| format!("handshake websocket: {e}"))?;
        let auth = serde_json::json!({"type": "auth", "role": "agent", "token": token});
        ws.send(Message::text(auth.to_string()))
            .map_err(|e| format!("envoi auth: {e}"))?;
        ws.flush().map_err(|e| format!("envoi auth: {e}"))?;
        // Attendre auth_ok sous 5 s.
        ws.get_ref()
            .set_read_timeout(Some(Duration::from_millis(100)))
            .map_err(|e| e.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if Instant::now() >= deadline {
                return Err("auth_ok non reçu sous 5 s".into());
            }
            match ws.read() {
                Ok(Message::Text(t)) => {
                    if t.as_str() == protocol::auth_ok_frame() {
                        return Ok(ws);
                    }
                    return Err("réponse auth inattendue".into());
                }
                Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => {
                    let _ = ws.flush();
                }
                Ok(_) => return Err("connexion fermée pendant auth".into()),
                Err(e) if is_would_block(&e) => continue,
                Err(e) => return Err(format!("lecture auth: {e}")),
            }
        }
    }

    fn is_would_block(e: &tungstenite::Error) -> bool {
        matches!(e, tungstenite::Error::Io(io)
            if matches!(io.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut))
    }

    fn send(ws: &mut Ws, text: String) -> bool {
        ws.send(Message::text(text)).is_ok() && ws.flush().is_ok()
    }

    /// Chunks de sortie max par tour de boucle avant de relire le WS :
    /// borne la famine — une sortie PTY continue (yes, build verbeux) ne
    /// doit jamais empêcher de traiter Ctrl+C / resize / close.
    const DRAIN_CHUNKS_PER_TURN: usize = 16;
    /// Drain final après exit du shell, borné aussi (un petit-fils qui
    /// tient le slave et écrit sans fin ne bloque pas la fermeture).
    const FINAL_DRAIN_CHUNKS: usize = 64;

    /// Vide la file d'entrée vers le PTY sans bloquer ; false si PTY mort.
    fn flush_input(pty: &mut PtySession, queue: &mut InputQueue) -> bool {
        while !queue.is_empty() {
            match pty.try_write_input(queue.pending()) {
                Ok(0) => return true, // buffer plein : réessayer au tour suivant
                Ok(n) => queue.consume(n),
                Err(_) => {
                    queue.clear();
                    return false;
                }
            }
        }
        true
    }

    /// Une connexion = au plus une session PTY. Retourne quand la connexion
    /// se termine (exit envoyé, close reçu, ou WS coupé).
    fn run_session(ws: &mut Ws) {
        // Écriture bornée : un browser/relay qui ne lit plus ne bloque pas
        // l'agent indéfiniment sur send/flush.
        let _ = ws.get_ref().set_write_timeout(Some(Duration::from_secs(5)));
        let mut session: Option<PtySession> = None;
        let mut input_queue = InputQueue::new();
        let mut buf = [0u8; 8192];
        let mut ws_timeout = Duration::from_millis(20);
        let _ = ws.get_ref().set_read_timeout(Some(ws_timeout));
        'outer: loop {
            // Sortie PTY -> browser, drain borné par tour (équité WS).
            let mut drained = 0usize;
            if let Some(pty) = session.as_mut() {
                while drained < DRAIN_CHUNKS_PER_TURN && pty.readable(0) {
                    match pty.read_available(&mut buf) {
                        Ok(n) if n > 0 => {
                            drained += 1;
                            if !send(ws, protocol::output_frame(&buf[..n])) {
                                break 'outer;
                            }
                        }
                        _ => break,
                    }
                }
                if let Some(code) = pty.try_wait() {
                    // Drainer la sortie restante (borné) avant exit.
                    for _ in 0..FINAL_DRAIN_CHUNKS {
                        match pty.read_available(&mut buf) {
                            Ok(n) if n > 0 => {
                                if !send(ws, protocol::output_frame(&buf[..n])) {
                                    break;
                                }
                            }
                            _ => break,
                        }
                    }
                    send(ws, protocol::exit_frame(code));
                    eprintln!("eve-pty-agent: session terminée (exit {code})");
                    return;
                }
                // Entrée en attente vers le PTY, non bloquante.
                flush_input(pty, &mut input_queue);
            }
            // Timeout WS selon l'état (voir ws_read_timeout) : session
            // ouverte = 2 ms pour relire l'écho PTY sans attendre 20 ms,
            // drain saturé = 1 ms (débit flood), sans session = 20 ms.
            let want_timeout =
                super::ws_read_timeout(session.is_some(), drained >= DRAIN_CHUNKS_PER_TURN);
            if want_timeout != ws_timeout {
                ws_timeout = want_timeout;
                let _ = ws.get_ref().set_read_timeout(Some(ws_timeout));
            }
            // Browser -> PTY.
            match ws.read() {
                Ok(Message::Text(t)) => {
                    let _ = ws.flush();
                    match protocol::parse_browser_frame(t.as_str()) {
                        Ok(BrowserFrame::Open { cols, rows }) => {
                            if session.is_some() {
                                send(ws, protocol::error_frame("already_open"));
                            } else {
                                match PtySession::spawn(cols, rows) {
                                    Ok(pty) => {
                                        eprintln!("eve-pty-agent: session ouverte ({cols}x{rows})");
                                        session = Some(pty);
                                        input_queue.clear();
                                    }
                                    Err(e) => {
                                        eprintln!("eve-pty-agent: spawn PTY impossible: {e}");
                                        send(ws, protocol::error_frame("pty_failed"));
                                    }
                                }
                            }
                        }
                        Ok(BrowserFrame::Input(data)) => {
                            if let Some(pty) = session.as_mut() {
                                // File bornée, écriture non bloquante : un
                                // PTY qui ne lit plus ne bloque ni Ctrl+C
                                // (préservé en débordement) ni close.
                                let dropped = input_queue.enqueue(&data);
                                if dropped > 0 {
                                    eprintln!(
                                        "eve-pty-agent: entrée PTY saturée, {dropped} octets jetés (contrôle préservé)"
                                    );
                                }
                                flush_input(pty, &mut input_queue);
                            }
                        }
                        Ok(BrowserFrame::Resize { cols, rows }) => {
                            if let Some(pty) = session.as_mut() {
                                pty.resize(cols, rows);
                            }
                        }
                        Ok(BrowserFrame::Close) => {
                            if let Some(mut pty) = session.take() {
                                let code = pty.terminate(Duration::from_secs(2));
                                send(ws, protocol::exit_frame(code));
                                eprintln!("eve-pty-agent: session fermée (exit {code})");
                            }
                            return;
                        }
                        Err(_) => {
                            eprintln!("eve-pty-agent: frame browser invalide, connexion fermée");
                            break;
                        }
                    }
                }
                Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => {
                    let _ = ws.flush();
                }
                Ok(Message::Close(_)) => break,
                Ok(_) => break,
                Err(e) if is_would_block(&e) => continue,
                Err(_) => break,
            }
        }
        // WS coupé : ne jamais laisser un shell orphelin.
        if let Some(mut pty) = session.take() {
            let code = pty.terminate(Duration::from_secs(2));
            eprintln!("eve-pty-agent: connexion coupée, session tuée (exit {code})");
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::net::TcpListener;

        #[test]
        fn connect_tcp_direct_active_nodelay() {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap().to_string();
            std::env::set_var("EVE_PTY_DIRECT", "1");
            let stream = connect_tcp(&addr);
            std::env::remove_var("EVE_PTY_DIRECT");
            let stream = stream.expect("connexion directe locale");
            assert!(stream.nodelay().unwrap(), "TCP_NODELAY doit être actif");
        }
    }

    pub fn main() -> ExitCode {
        let token = match config::read_token() {
            Ok(t) => t,
            Err(e) => {
                eprintln!("eve-pty-agent: {e}");
                return ExitCode::from(2);
            }
        };
        let target = config::addr("EVE_PTY_RELAY_ADDR", "127.0.0.1:8768");
        let mut backoff = Duration::from_secs(1);
        loop {
            match connect_ws(&target, &token) {
                Ok(mut ws) => {
                    eprintln!("eve-pty-agent: connecté au relay, en attente de session");
                    backoff = Duration::from_secs(1);
                    run_session(&mut ws);
                    let _ = ws.close(None);
                }
                Err(e) => eprintln!("eve-pty-agent: {e}"),
            }
            eprintln!("eve-pty-agent: reconnexion dans {} s", backoff.as_secs());
            std::thread::sleep(backoff);
            backoff = (backoff * 2).min(Duration::from_secs(30));
        }
    }
}
