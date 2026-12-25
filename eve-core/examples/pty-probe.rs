//! Sonde PTY etape 8 shadow : ouvre une session VM via Core WSS,
//! mesure la latence echo commande->sortie (plancher DERP inclus),
//! verifie resize (stty size), flood + Ctrl+C, fermeture propre.
//! Aucun jeton affiche. Usage :
//!   pty-probe <wss-url> <token-file> <client-id> [echantillons]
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
            self.pump(Duration::from_millis(500)).await;
        }
    }
    async fn wait_output(&mut self, needle: &str, secs: u64) -> Duration {
        let started = Instant::now();
        let deadline = started + Duration::from_secs(secs);
        loop {
            if String::from_utf8_lossy(&self.output).contains(needle) {
                return started.elapsed();
            }
            assert!(
                Instant::now() < deadline,
                "timeout sortie {needle:?}, recu: {:?}",
                String::from_utf8_lossy(&self.output)
            );
            self.pump(Duration::from_millis(500)).await;
        }
    }
}

fn percentile(values: &[f64], q: f64) -> f64 {
    if values.is_empty() {
        return -1.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let idx = ((sorted.len() as f64) * q).ceil() as usize;
    sorted[idx.saturating_sub(1).min(sorted.len() - 1)]
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(url), Some(token_file), Some(client_id)) = (args.first(), args.get(1), args.get(2))
    else {
        eprintln!("usage: pty-probe <wss-url> <token-file> <client-id> [echantillons]");
        std::process::exit(2);
    };
    let samples: usize = args
        .get(3)
        .and_then(|v| v.parse().ok())
        .unwrap_or(20)
        .clamp(1, 200);
    let token = std::fs::read_to_string(token_file)
        .expect("token file illisible")
        .trim()
        .to_string();
    let session_id = format!(
        "probe-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    );
    let (ws, _) = tokio_tungstenite::connect_async(url.as_str())
        .await
        .expect("connexion WSS Core");
    let mut probe = Probe {
        ws,
        inbox: Vec::new(),
        client_id: client_id.clone(),
        output: Vec::new(),
    };
    let hello = Envelope::new(
        Kind::Control,
        "sys.hello",
        "sys",
        client_id,
        json!({
            "client_id": client_id, "token": token, "protocol_versions": [1],
            "channels": ["sys", "pty"], "last_seq": 0,
        }),
    );
    probe.send(&hello).await;
    probe.wait_typ("sys.welcome", 10).await;
    let snapshot = probe.wait_typ("pty.snapshot", 10).await;
    assert_eq!(
        snapshot.payload["agent_online"], true,
        "agent VM hors ligne"
    );

    let t0 = Instant::now();
    probe
        .command(
            "pty.open",
            json!({"session_id": session_id, "target": "vm", "cols": 100, "rows": 30}),
        )
        .await;
    let result = probe.wait_typ("pty.command_result", 15).await;
    let open_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let pid = result.payload["session"]["pid"].as_i64().unwrap_or(-1);
    assert!(pid > 0, "pid shell absent: {result:?}");
    // Prompt shell VM : "$ " ou "# " selon l'utilisateur.
    let prompt_deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let text = String::from_utf8_lossy(&probe.output).to_string();
        if text.contains("$ ") || text.contains("# ") {
            break;
        }
        assert!(Instant::now() < prompt_deadline, "timeout prompt shell");
        probe.pump(Duration::from_millis(500)).await;
    }

    // Latence echo : commande unique -> marqueur dans la sortie.
    let mut echo_ms = Vec::new();
    for i in 0..samples {
        let marker = format!("LAT-{i}-OK");
        probe.output.clear();
        let started = Instant::now();
        probe
            .command(
                "pty.input",
                json!({
                    "session_id": session_id,
                    "data_b64": eve_core::chat::base64_encode(
                        format!("echo {marker}\n").as_bytes()
                    ),
                }),
            )
            .await;
        probe.wait_output(&marker, 15).await;
        echo_ms.push(started.elapsed().as_secs_f64() * 1000.0);
    }

    // Resize reel verifie par stty dans le shell.
    probe.output.clear();
    probe
        .command(
            "pty.resize",
            json!({"session_id": session_id, "cols": 132, "rows": 43}),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    probe
        .command(
            "pty.input",
            json!({
                "session_id": session_id,
                "data_b64": eve_core::chat::base64_encode(b"stty size\n"),
            }),
        )
        .await;
    probe.wait_output("43 132", 15).await;

    // Flood + Ctrl+C : la main revient, aucune coupure.
    probe.output.clear();
    probe
        .command(
            "pty.input",
            json!({
                "session_id": session_id,
                "data_b64": eve_core::chat::base64_encode(b"yes flood-probe\n"),
            }),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    probe
        .command(
            "pty.input",
            json!({
                "session_id": session_id,
                "data_b64": eve_core::chat::base64_encode(&[0x03]),
            }),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    probe.output.clear();
    probe
        .command(
            "pty.input",
            json!({
                "session_id": session_id,
                "data_b64": eve_core::chat::base64_encode(b"echo APRES-FLOOD-OK\n"),
            }),
        )
        .await;
    probe.wait_output("APRES-FLOOD-OK", 20).await;

    probe
        .command("pty.close", json!({"session_id": session_id}))
        .await;
    let exited = probe.wait_typ("pty.exited", 15).await;
    println!(
        "{}",
        json!({
            "session_id": session_id, "pid": pid,
            "open_ms": (open_ms * 10.0).round() / 10.0,
            "echo_n": echo_ms.len(),
            "echo_min_ms": (percentile(&echo_ms, 0.0) * 10.0).round() / 10.0,
            "echo_p50_ms": (percentile(&echo_ms, 0.5) * 10.0).round() / 10.0,
            "echo_p95_ms": (percentile(&echo_ms, 0.95) * 10.0).round() / 10.0,
            "echo_max_ms": (percentile(&echo_ms, 1.0) * 10.0).round() / 10.0,
            "resize_stty": "43 132", "flood_ctrl_c": "ok",
            "exit_code": exited.payload["session"]["exit_code"],
            "exit_reason": exited.payload["session"]["exit_reason"],
        })
    );
}
