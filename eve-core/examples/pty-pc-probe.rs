//! Sonde PTY PC point 8.2 shadow isole : ouvre une session ConPTY
//! via Eve Core WSS (target pc, pont session), frappe, resize verifie
//! dans PowerShell, Ctrl+C, detachement/rattachement scrollback,
//! fermeture propre. Aucun jeton affiche. Usage :
//!   pty-pc-probe <ws-url> <token-file> <client-id>
use eve_core::protocol::{Envelope, Kind};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::Message;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Probe {
    ws: Ws,
    inbox: Vec<Envelope>,
    client_id: String,
    output: Vec<u8>,
}

impl Probe {
    async fn send(&mut self, env: &Envelope) {
        self.ws
            .send(Message::Text(serde_json::to_string(env).unwrap().into()))
            .await
            .unwrap();
    }
    async fn command(&mut self, typ: &str, payload: serde_json::Value) {
        let env = Envelope::new(Kind::Command, typ, "pty", &self.client_id, payload);
        self.send(&env).await;
    }
    async fn input(&mut self, session_id: &str, data: &[u8]) {
        self.command(
            "pty.input",
            json!({"session_id": session_id,
                   "data_b64": eve_core::chat::base64_encode(data)}),
        )
        .await;
    }
    async fn pump(&mut self, timeout: Duration) -> bool {
        match tokio::time::timeout(timeout, self.ws.next()).await {
            Ok(Some(Ok(Message::Text(text)))) => {
                if let Ok(env) = serde_json::from_str::<Envelope>(&text) {
                    if env.typ == "pty.output" {
                        let bytes = eve_core::chat::base64_decode(
                            env.payload["data_b64"].as_str().unwrap_or(""),
                        )
                        .unwrap_or_default();
                        self.output.extend_from_slice(&bytes);
                    } else if env.typ == "sys.heartbeat" {
                        let hb = Envelope::new(
                            Kind::Control,
                            "sys.heartbeat",
                            "sys",
                            &self.client_id,
                            json!({}),
                        );
                        self.send(&hb).await;
                    } else {
                        self.inbox.push(env);
                    }
                }
                true
            }
            _ => false,
        }
    }
    async fn wait_typ(&mut self, typ: &str, secs: u64) -> Envelope {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            if let Some(pos) = self.inbox.iter().position(|e| e.typ == typ) {
                return self.inbox.remove(pos);
            }
            assert!(Instant::now() < deadline, "timeout attente {typ}");
            self.pump(Duration::from_millis(250)).await;
        }
    }
    async fn wait_output(&mut self, needle: &str, secs: u64) {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            if String::from_utf8_lossy(&self.output).contains(needle) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timeout sortie {needle:?}, recu: {:?}",
                String::from_utf8_lossy(&self.output)
            );
            self.pump(Duration::from_millis(250)).await;
        }
    }
}

async fn connect(url: &str, token: &str, client_id: &str) -> Probe {
    let (ws, _) = tokio_tungstenite::connect_async(url)
        .await
        .expect("connexion WSS Core isole");
    let mut probe = Probe {
        ws,
        inbox: Vec::new(),
        client_id: client_id.to_string(),
        output: Vec::new(),
    };
    let hello = Envelope::new(
        Kind::Control,
        "sys.hello",
        "sys",
        client_id,
        json!({"client_id": client_id, "token": token,
               "protocol_versions": [1], "channels": ["sys", "pty"],
               "last_seq": 0}),
    );
    probe.send(&hello).await;
    probe.wait_typ("sys.welcome", 10).await;
    let snapshot = probe.wait_typ("pty.snapshot", 10).await;
    assert_eq!(
        snapshot.payload["pc_bridge_online"], true,
        "pont session PC hors ligne: {snapshot:?}"
    );
    probe
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(url), Some(token_file), Some(client_id)) = (args.first(), args.get(1), args.get(2))
    else {
        eprintln!("usage: pty-pc-probe <ws-url> <token-file> <client-id>");
        std::process::exit(2);
    };
    let token = std::fs::read_to_string(token_file)
        .expect("token file illisible")
        .trim()
        .to_string();
    let session_id = format!(
        "probe-pc-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    );
    let mut probe = connect(url, &token, client_id).await;
    let t0 = Instant::now();
    probe
        .command(
            "pty.open",
            json!({"session_id": session_id, "target": "pc", "cols": 100, "rows": 30}),
        )
        .await;
    let result = probe.wait_typ("pty.command_result", 15).await;
    let open_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(result.payload["session"]["target"], "pc", "{result:?}");
    let pid = result.payload["session"]["pid"].as_i64().unwrap_or(-1);
    assert!(pid > 0, "pid ConPTY absent: {result:?}");
    probe.wait_output("PS ", 15).await;

    let t0 = Instant::now();
    probe
        .input(&session_id, b"echo MARQUEUR-PC-8-2-OK\r\n")
        .await;
    probe.wait_output("MARQUEUR-PC-8-2-OK", 15).await;
    let echo_ms = t0.elapsed().as_secs_f64() * 1000.0;

    // Resize reel verifie depuis PowerShell.
    probe.output.clear();
    probe
        .command(
            "pty.resize",
            json!({"session_id": session_id, "cols": 132, "rows": 43}),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    probe
        .input(
            &session_id,
            b"\"TAILLE=$($Host.UI.RawUI.WindowSize.Width)x$($Host.UI.RawUI.WindowSize.Height)\"\r\n",
        )
        .await;
    probe.wait_output("TAILLE=132x43", 15).await;

    // Ctrl+C pendant une commande longue : la main revient.
    probe.output.clear();
    probe.input(&session_id, b"ping -t 127.0.0.1\r\n").await;
    tokio::time::sleep(Duration::from_millis(900)).await;
    probe.input(&session_id, &[0x03]).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    probe.input(&session_id, b"echo APRES-CTRL-C-OK\r\n").await;
    probe.wait_output("APRES-CTRL-C-OK", 15).await;

    // Detachement (fermeture WSS) puis rattachement : meme pid,
    // scrollback rejoue contenant le marqueur.
    drop(probe);
    tokio::time::sleep(Duration::from_millis(600)).await;
    let mut probe = connect(url, &token, client_id).await;
    probe
        .command(
            "pty.open",
            json!({"session_id": session_id, "target": "pc", "cols": 132, "rows": 43}),
        )
        .await;
    let result = probe.wait_typ("pty.command_result", 15).await;
    assert_eq!(result.payload["reattached"], true, "{result:?}");
    assert_eq!(result.payload["session"]["pid"], pid, "{result:?}");
    probe.wait_output("MARQUEUR-PC-8-2-OK", 15).await;
    let scrollback_replay = String::from_utf8_lossy(&probe.output).contains("APRES-CTRL-C-OK");

    probe
        .command("pty.close", json!({"session_id": session_id}))
        .await;
    let exited = probe.wait_typ("pty.exited", 15).await;
    println!(
        "{}",
        json!({
            "session_id": session_id, "target": "pc", "pid": pid,
            "open_ms": (open_ms * 10.0).round() / 10.0,
            "echo_ms": (echo_ms * 10.0).round() / 10.0,
            "resize_powershell": "132x43",
            "ctrl_c": "ok", "reattached_same_pid": true,
            "scrollback_replay": scrollback_replay,
            "exit_code": exited.payload["session"]["exit_code"],
            "exit_reason": exited.payload["session"]["exit_reason"],
        })
    );
}
