//! eve-pty-agent (VM Linux) : connexion sortante vers le relay du PC via le
//! proxy Tailscale (même route que eve-bridge), PTY bash réel par session.
//! Une session par connexion WebSocket ; reconnect avec backoff.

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
    use eve_pty::pty::PtySession;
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

    /// Une connexion = au plus une session PTY. Retourne quand la connexion
    /// se termine (exit envoyé, close reçu, ou WS coupé).
    fn run_session(ws: &mut Ws) {
        let _ = ws
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(20)));
        let mut session: Option<PtySession> = None;
        let mut buf = [0u8; 8192];
        loop {
            // Sortie PTY -> browser.
            if let Some(pty) = session.as_mut() {
                if pty.readable(0) {
                    match pty.read_available(&mut buf) {
                        Ok(n) if n > 0 => {
                            if !send(ws, protocol::output_frame(&buf[..n])) {
                                break;
                            }
                            continue;
                        }
                        Ok(_) => {}
                        Err(_) => {}
                    }
                }
                if let Some(code) = pty.try_wait() {
                    // Drainer la sortie restante avant exit.
                    loop {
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
                                let _ = pty.write_input(&data);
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

    pub fn main() -> ExitCode {
        let token = match config::read_token() {
            Ok(t) => t,
            Err(e) => {
                eprintln!("eve-pty-agent: {e}");
                return ExitCode::from(2);
            }
        };
        let target = config::addr("EVE_PTY_RELAY_ADDR", "100.108.146.3:8768");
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
