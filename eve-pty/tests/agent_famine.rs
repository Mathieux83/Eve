//! Régression famine agent (Unix) : sortie PTY continue (`yes`) ne doit pas
//! empêcher l'agent de traiter Ctrl+C puis une commande. Faux relay WS local,
//! agent réel lancé en mode direct.
#![cfg(unix)]

use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use tungstenite::{accept, Message, WebSocket};

const TOKEN: &str = "jeton-agent-test";

struct Agent {
    child: Child,
    _token_file: std::path::PathBuf,
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self._token_file);
    }
}

fn input_frame(data: &[u8]) -> String {
    format!(
        r#"{{"type":"input","data_b64":"{}"}}"#,
        STANDARD.encode(data)
    )
}

#[test]
fn ctrl_c_traite_malgre_sortie_pty_continue() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let token_file =
        std::env::temp_dir().join(format!("eve-pty-agent-token-{}.txt", std::process::id()));
    std::fs::File::create(&token_file)
        .unwrap()
        .write_all(TOKEN.as_bytes())
        .unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_eve-pty-agent"))
        .env("EVE_PTY_TOKEN_FILE", &token_file)
        .env("EVE_PTY_RELAY_ADDR", &addr)
        .env("EVE_PTY_DIRECT", "1")
        .spawn()
        .expect("lancer l'agent");
    let _agent = Agent {
        child,
        _token_file: token_file,
    };

    let (stream, _) = listener.accept().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let mut ws: WebSocket<TcpStream> = accept(stream).unwrap();
    // Auth agent, puis auth_ok + open.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(Instant::now() < deadline, "auth agent non reçue");
        match ws.read() {
            Ok(Message::Text(t)) => {
                assert!(t.contains(r#""role":"agent""#), "auth inattendue: {t}");
                break;
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(e) => panic!("lecture auth: {e}"),
        }
    }
    ws.send(Message::text(r#"{"type":"auth_ok"}"#.to_string()))
        .unwrap();
    ws.send(Message::text(
        r#"{"type":"open","cols":80,"rows":24}"#.to_string(),
    ))
    .unwrap();
    ws.flush().unwrap();

    // Lancer le flot continu, laisser couler, puis Ctrl+C et une commande.
    let mut sent_yes = false;
    let mut sent_ctrl_c: Option<Instant> = None;
    let mut sent_echo = false;
    let mut output_bytes: usize = 0;
    let mut acc = String::new();
    let start = Instant::now();
    let deadline = start + Duration::from_secs(20);
    loop {
        assert!(
            Instant::now() < deadline,
            "FIN-42 jamais reçu : Ctrl+C affamé par la sortie PTY ({output_bytes} octets)"
        );
        if !sent_yes && start.elapsed() > Duration::from_millis(500) {
            ws.send(Message::text(input_frame(b"yes\n"))).unwrap();
            ws.flush().unwrap();
            sent_yes = true;
        }
        if sent_yes && sent_ctrl_c.is_none() && output_bytes > 200_000 {
            ws.send(Message::text(input_frame(&[0x03]))).unwrap();
            ws.flush().unwrap();
            sent_ctrl_c = Some(Instant::now());
        }
        if let Some(t) = sent_ctrl_c {
            if !sent_echo && t.elapsed() > Duration::from_millis(500) {
                ws.send(Message::text(input_frame(b"echo FIN-$((40+2))\n")))
                    .unwrap();
                ws.flush().unwrap();
                sent_echo = true;
            }
        }
        match ws.read() {
            Ok(Message::Text(t)) => {
                // Décoder data_b64 pour chercher le marqueur.
                if let Some(b64) = t
                    .split("\"data_b64\":\"")
                    .nth(1)
                    .and_then(|r| r.split('"').next())
                {
                    if let Ok(data) = STANDARD.decode(b64) {
                        output_bytes += data.len();
                        // Ne garder qu'une fenêtre pour le marqueur.
                        acc.push_str(&String::from_utf8_lossy(&data));
                        if acc.len() > 65_536 {
                            let cut = acc.len() - 32_768;
                            acc.drain(..cut);
                        }
                        if acc.contains("FIN-42") {
                            break;
                        }
                    }
                }
            }
            Ok(Message::Close(_)) => panic!("agent a fermé avant FIN-42"),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(e) => panic!("lecture sortie: {e}"),
        }
    }
    // Le flot a bien été interrompu : pas des centaines de Mio en file.
    assert!(
        output_bytes < 64 * 1024 * 1024,
        "sortie non bornée avant FIN-42 : {output_bytes} octets"
    );
}
