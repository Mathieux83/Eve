//! Sonde rattachement PTY etape 8 : ouvre une session, se deconnecte
//! (session conservee), se reconnecte, rattache le meme session_id
//! (meme pid, rejeu scrollback, aucun second shell), puis ferme.
//! Mode "leave" : ouvre et part sans fermer (preuve PDEATHSIG agent).
//! Usage : pty-reattach-probe <wss-url> <token-file> <client-id>
//!         <session-id> [leave]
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
    async fn connect(url: &str, token: &str, client_id: &str) -> Self {
        let (ws, _) = tokio_tungstenite::connect_async(url)
            .await
            .expect("connexion WSS Core");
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
            json!({
                "client_id": client_id, "token": token,
                "protocol_versions": [1],
                "channels": ["sys", "pty"], "last_seq": 0,
            }),
        );
        probe.send(&hello).await;
        probe.wait_typ("sys.welcome", 10).await;
        probe
    }
    async fn send(&mut self, env: &Envelope) {
        self.ws
            .send(Message::Text(serde_json::to_string(env).unwrap().into()))
            .await
            .unwrap();
    }
    async fn command(&mut self, typ: &str, payload: serde_json::Value) {
        let env = Envelope::new(Kind::Command, typ, "pty", &self.client_id.clone(), payload);
        self.send(&env).await;
    }
    async fn pump(&mut self, wait: Duration) {
        if let Ok(Some(Ok(Message::Text(text)))) = tokio::time::timeout(wait, self.ws.next()).await
        {
            if let Ok(env) = serde_json::from_str::<Envelope>(&text) {
                if env.typ == "pty.output" {
                    if let Some(data) = env
                        .payload
                        .get("data_b64")
                        .and_then(|v| v.as_str())
                        .and_then(|s| eve_core::chat::base64_decode(s).ok())
                    {
                        self.output.extend_from_slice(&data);
                    }
                }
                self.inbox.push(env);
            }
        }
    }
    async fn wait_typ(&mut self, typ: &str, secs: u64) -> Envelope {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            if let Some(pos) = self.inbox.iter().position(|e| e.typ == typ) {
                return self.inbox.remove(pos);
            }
            assert!(Instant::now() < deadline, "timeout attente {typ}");
            self.pump(Duration::from_millis(500)).await;
        }
    }
    async fn wait_output(&mut self, needle: &str, secs: u64) {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            if String::from_utf8_lossy(&self.output).contains(needle) {
                return;
            }
            assert!(Instant::now() < deadline, "timeout sortie {needle:?}");
            self.pump(Duration::from_millis(500)).await;
        }
    }
    async fn open(&mut self, session_id: &str) -> Envelope {
        // Conflit single_controller retryable pendant le detachement.
        for _ in 0..30 {
            self.command(
                "pty.open",
                json!({"session_id": session_id, "target": "vm",
                       "cols": 100, "rows": 30}),
            )
            .await;
            let deadline = Instant::now() + Duration::from_secs(15);
            loop {
                if let Some(pos) = self
                    .inbox
                    .iter()
                    .position(|e| e.typ == "pty.command_result" || e.typ == "sys.error")
                {
                    let env = self.inbox.remove(pos);
                    if env.typ == "pty.command_result" {
                        return env;
                    }
                    assert_eq!(env.payload["code"], "conflict", "{env:?}");
                    break;
                }
                assert!(Instant::now() < deadline, "timeout pty.open");
                self.pump(Duration::from_millis(500)).await;
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        panic!("pty.open jamais accepte");
    }
    async fn input(&mut self, session_id: &str, text: &str) {
        self.command(
            "pty.input",
            json!({
                "session_id": session_id,
                "data_b64": eve_core::chat::base64_encode(text.as_bytes()),
            }),
        )
        .await;
    }
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(url), Some(token_file), Some(client_id), Some(session_id)) =
        (args.first(), args.get(1), args.get(2), args.get(3))
    else {
        eprintln!(
            "usage: pty-reattach-probe <wss-url> <token-file> <client-id> <session-id> [leave]"
        );
        std::process::exit(2);
    };
    let leave = args.get(4).map(|v| v == "leave").unwrap_or(false);
    let token = std::fs::read_to_string(token_file)
        .expect("token file illisible")
        .trim()
        .to_string();

    let mut first = Probe::connect(url, &token, client_id).await;
    let result = first.open(session_id).await;
    let pid1 = result.payload["session"]["pid"].as_i64().unwrap_or(-1);
    assert!(pid1 > 0, "pid absent {result:?}");
    first.input(session_id, "echo MARQUEUR-AVANT-DECO\n").await;
    first.wait_output("MARQUEUR-AVANT-DECO", 15).await;
    drop(first);
    if leave {
        println!(
            "{}",
            json!({"session_id": session_id, "pid": pid1,
                   "mode": "leave", "detached": true})
        );
        return;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;

    let mut second = Probe::connect(url, &token, client_id).await;
    let result = second.open(session_id).await;
    let pid2 = result.payload["session"]["pid"].as_i64().unwrap_or(-1);
    assert_eq!(result.payload["reattached"], true, "{result:?}");
    assert_eq!(pid1, pid2, "second shell cree au rattachement");
    second.wait_output("MARQUEUR-AVANT-DECO", 15).await;
    second.output.clear();
    second
        .input(session_id, "echo MARQUEUR-APRES-RATTACH\n")
        .await;
    second.wait_output("MARQUEUR-APRES-RATTACH", 15).await;
    second
        .command("pty.close", json!({"session_id": session_id}))
        .await;
    let exited = second.wait_typ("pty.exited", 15).await;
    println!(
        "{}",
        json!({
            "session_id": session_id, "pid": pid1,
            "reattached": true, "same_pid": true,
            "replay_marker": true,
            "exit_code": exited.payload["exit_code"],
            "exit_reason": exited.payload["reason"],
        })
    );
}
