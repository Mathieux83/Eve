//! Sonde étape 2 : latence push WS agents.* (commande loopback -> delta reçu),
//! p95 mesuré sur rafale de changements de statut (émission immédiate §10.4).
//! Usage: registry-probe <ws-url> <http-base> <read-token-file> <write-token-file> [n]
//! Prérequis : Bob (ID 1) affecté en running. Ne jamais afficher les jetons.
use eve_core::protocol::{Envelope, Kind};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::Message;

fn p95(mut values: Vec<f64>) -> f64 {
    if values.is_empty() {
        return -1.0;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let idx = ((values.len() as f64) * 0.95).ceil() as usize;
    values[idx.saturating_sub(1).min(values.len() - 1)]
}

fn post_command(
    http_base: &str,
    token: &str,
    typ: &str,
    payload: serde_json::Value,
) -> Result<(), String> {
    // HTTPS validé nom épinglé (ou HTTP loopback shadow) via le helper CLI.
    eve_core::cli::request_with_token(
        http_base,
        token,
        "POST",
        "/api/v1/agents/commands",
        Some(&json!({"type": typ, "id": eve_core::protocol::new_ulid(), "payload": payload})),
    )
    .map(|_| ())
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(url), Some(http_base), Some(read_file), Some(write_file)) =
        (args.first(), args.get(1), args.get(2), args.get(3))
    else {
        eprintln!(
            "usage: registry-probe <wss-url> <https-base> <read-token-file> <write-token-file> [n]"
        );
        std::process::exit(2);
    };
    let n: usize = args.get(4).and_then(|v| v.parse().ok()).unwrap_or(40);
    let read_token = std::fs::read_to_string(read_file)
        .expect("read token")
        .trim()
        .to_string();
    let write_token = std::fs::read_to_string(write_file)
        .expect("write token")
        .trim()
        .to_string();

    let (mut ws, _) = tokio_tungstenite::connect_async(url.as_str())
        .await
        .expect("connexion WS");
    let hello = Envelope::new(
        Kind::Control,
        "sys.hello",
        "sys",
        "dashboard-pc",
        json!({
            "protocol_versions": [1], "client_id": "dashboard-pc", "client_kind": "dashboard-pc",
            "last_seq": 0, "token": read_token, "channels": ["sys", "agents"],
        }),
    );
    ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
        .await
        .unwrap();
    // Attendre le snapshot registre.
    let identities = loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("timeout")
            .expect("flux")
            .expect("ws");
        if let Message::Text(text) = msg {
            let env: Envelope = serde_json::from_str(&text).unwrap();
            if env.typ == "agents.snapshot" {
                break env.payload["agents"]
                    .as_array()
                    .map(|a| a.len())
                    .unwrap_or(0);
            }
        }
    };
    let mut latencies = Vec::new();
    for i in 0..n {
        let status = if i % 2 == 0 { "blocked" } else { "running" };
        let t0 = Instant::now();
        post_command(
            http_base,
            &write_token,
            "agents.set_status",
            json!({"agent_id": 1, "status": status}),
        )
        .expect("commande set_status");
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
                .await
                .expect("timeout push")
                .expect("flux")
                .expect("ws");
            if let Message::Text(text) = msg {
                let env: Envelope = serde_json::from_str(&text).unwrap();
                if env.typ == "sys.heartbeat" {
                    let hb = Envelope::new(
                        Kind::Control,
                        "sys.heartbeat",
                        "sys",
                        "dashboard-pc",
                        json!({}),
                    );
                    let _ = ws
                        .send(Message::Text(serde_json::to_string(&hb).unwrap().into()))
                        .await;
                    continue;
                }
                if env.typ == "agents.status_changed"
                    && env.payload["card"]["agent_id"] == 1
                    && env.payload["card"]["status"] == status
                {
                    latencies.push(t0.elapsed().as_secs_f64() * 1000.0);
                    break;
                }
            }
        }
    }
    println!(
        "{}",
        json!({
            "identities_snapshot": identities,
            "push_n": latencies.len(),
            "push_p95_ms": (p95(latencies.clone()) * 10.0).round() / 10.0,
            "push_max_ms": (latencies.iter().cloned().fold(0.0, f64::max) * 10.0).round() / 10.0,
            "push_min_ms": (latencies.iter().cloned().fold(f64::MAX, f64::min) * 10.0).round() / 10.0,
        })
    );
}
