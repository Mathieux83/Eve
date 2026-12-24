//! Intégration relay : auth, agent_offline, doublon, forward validé.
//! Lance le binaire eve-pty-relay sur des ports éphémères, token temporaire.

use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::{client, Message, WebSocket};

type Ws = WebSocket<TcpStream>;
const TOKEN: &str = "jeton-integration";

struct Relay {
    child: Child,
    browser: String,
    agent: String,
    _token_file: std::path::PathBuf,
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn start_relay() -> Relay {
    let browser_port = free_port();
    let agent_port = free_port();
    let token_file =
        std::env::temp_dir().join(format!("eve-pty-test-token-{}.txt", std::process::id()));
    std::fs::File::create(&token_file)
        .unwrap()
        .write_all(TOKEN.as_bytes())
        .unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_eve-pty-relay"))
        .env("EVE_PTY_TOKEN_FILE", &token_file)
        .env("EVE_PTY_BROWSER_BIND", format!("127.0.0.1:{browser_port}"))
        .env("EVE_PTY_AGENT_BIND", format!("127.0.0.1:{agent_port}"))
        .env("EVE_PTY_IDLE_TIMEOUT_SECS", "30")
        .spawn()
        .expect("lancer le relay");
    let relay = Relay {
        child,
        browser: format!("127.0.0.1:{browser_port}"),
        agent: format!("127.0.0.1:{agent_port}"),
        _token_file: token_file,
    };
    // Attendre l'écoute.
    let deadline = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(&relay.browser).is_err() {
        assert!(Instant::now() < deadline, "relay non démarré");
        std::thread::sleep(Duration::from_millis(50));
    }
    relay
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self._token_file);
    }
}

fn connect(addr: &str) -> Ws {
    let stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let (ws, _) = client(format!("ws://{addr}/").as_str(), stream).unwrap();
    ws
}

fn send(ws: &mut Ws, text: &str) {
    ws.send(Message::text(text.to_string())).unwrap();
    ws.flush().unwrap();
}

fn auth(ws: &mut Ws, role: &str, token: &str) {
    send(
        ws,
        &format!(r#"{{"type":"auth","role":"{role}","token":"{token}"}}"#),
    );
}

/// Lit la prochaine frame texte (ou le code de fermeture) sous 5 s.
fn next(ws: &mut Ws) -> Result<String, CloseCode> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(Instant::now() < deadline, "frame attendue non reçue");
        match ws.read() {
            Ok(Message::Text(t)) => return Ok(t.to_string()),
            Ok(Message::Close(Some(f))) => return Err(f.code),
            Ok(Message::Close(None)) => return Err(CloseCode::Normal),
            Ok(_) => continue,
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue
            }
            Err(e) => panic!("lecture WS: {e}"),
        }
    }
}

#[test]
fn browser_sans_agent_recoit_agent_offline() {
    let relay = start_relay();
    let mut browser = connect(&relay.browser);
    auth(&mut browser, "browser", TOKEN);
    assert_eq!(next(&mut browser).unwrap(), r#"{"type":"auth_ok"}"#);
    assert_eq!(
        next(&mut browser).unwrap(),
        r#"{"type":"error","error":"agent_offline"}"#
    );
    assert_eq!(next(&mut browser), Err(CloseCode::Normal));
}

#[test]
fn mauvais_token_fermeture_1008() {
    let relay = start_relay();
    let mut browser = connect(&relay.browser);
    auth(&mut browser, "browser", "mauvais");
    assert_eq!(next(&mut browser), Err(CloseCode::Policy));
}

#[test]
fn forward_valide_et_doublon_refuse() {
    let relay = start_relay();
    let mut agent = connect(&relay.agent);
    auth(&mut agent, "agent", TOKEN);
    assert_eq!(next(&mut agent).unwrap(), r#"{"type":"auth_ok"}"#);

    // Doublon agent refusé.
    let mut agent2 = connect(&relay.agent);
    auth(&mut agent2, "agent", TOKEN);
    assert_eq!(next(&mut agent2), Err(CloseCode::Policy));

    let mut browser = connect(&relay.browser);
    auth(&mut browser, "browser", TOKEN);
    assert_eq!(next(&mut browser).unwrap(), r#"{"type":"auth_ok"}"#);

    send(&mut browser, r#"{"type":"open","cols":80,"rows":24}"#);
    assert_eq!(
        next(&mut agent).unwrap(),
        r#"{"type":"open","cols":80,"rows":24}"#
    );

    send(&mut agent, r#"{"type":"output","data_b64":"aGVsbG8="}"#);
    assert_eq!(
        next(&mut browser).unwrap(),
        r#"{"type":"output","data_b64":"aGVsbG8="}"#
    );

    // Frame invalide du browser : fermeture 1008, rien relayé.
    send(&mut browser, r#"{"type":"open","cols":9999,"rows":24}"#);
    assert_eq!(next(&mut browser), Err(CloseCode::Policy));
}
