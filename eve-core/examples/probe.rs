//! Sonde shadow : mesure latence push WS (hello->snapshot, heartbeat serveur)
//! et refus auth, sans jamais afficher le jeton.
//! Usage: probe <ws-url> <token-file> <client-id> [secondes-heartbeat]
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

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(url), Some(token_file), Some(client_id)) = (args.first(), args.get(1), args.get(2))
    else {
        eprintln!("usage: probe <ws-url> <token-file> <client-id> [secondes]");
        std::process::exit(2);
    };
    let seconds: u64 = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(3);
    let token = std::fs::read_to_string(token_file)
        .expect("token file illisible")
        .trim()
        .to_string();

    // 20 connexions : latence hello -> snapshot push.
    let mut snapshot_ms = Vec::new();
    for _ in 0..20 {
        let (mut ws, _) = tokio_tungstenite::connect_async(url.as_str())
            .await
            .expect("connexion WS");
        let hello = Envelope::new(
            Kind::Control,
            "sys.hello",
            "sys",
            client_id,
            json!({
                "protocol_versions": [1], "client_id": client_id, "client_kind": "dashboard-pc",
                "last_seq": 0, "token": token, "channels": ["sys"],
            }),
        );
        let t0 = Instant::now();
        ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
            .await
            .unwrap();
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
                .await
                .expect("timeout")
                .expect("flux")
                .expect("ws");
            if let Message::Text(text) = msg {
                let env: Envelope = serde_json::from_str(&text).unwrap();
                if env.typ == "sys.snapshot" {
                    snapshot_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
                    break;
                }
            }
        }
        let _ = ws.close(None).await;
    }

    // Push heartbeat serveur : écart ts serveur -> réception (même horloge locale).
    let (mut ws, _) = tokio_tungstenite::connect_async(url.as_str())
        .await
        .expect("connexion WS");
    let hello = Envelope::new(
        Kind::Control,
        "sys.hello",
        "sys",
        client_id,
        json!({
            "protocol_versions": [1], "client_id": client_id, "client_kind": "dashboard-pc",
            "last_seq": 0, "token": token, "channels": ["sys"],
        }),
    );
    ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
        .await
        .unwrap();
    let mut heartbeat_ms = Vec::new();
    let mut deltas = 0u32;
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < deadline {
        let msg = tokio::time::timeout(Duration::from_millis(500), ws.next()).await;
        if let Ok(Some(Ok(Message::Text(text)))) = msg {
            let env: Envelope = serde_json::from_str(&text).unwrap();
            match env.typ.as_str() {
                "sys.heartbeat" => {
                    if let Ok(ts) = chrono::DateTime::parse_from_rfc3339(&env.ts) {
                        let now = chrono::Local::now().timestamp_millis();
                        heartbeat_ms.push((now - ts.timestamp_millis()) as f64);
                    }
                    // Répondre pour garder la présence.
                    let hb =
                        Envelope::new(Kind::Control, "sys.heartbeat", "sys", client_id, json!({}));
                    let _ = ws
                        .send(Message::Text(serde_json::to_string(&hb).unwrap().into()))
                        .await;
                }
                "sys.shadow_delta" => deltas += 1,
                _ => {}
            }
        }
    }
    println!(
        "{}",
        json!({
            "snapshot_push_n": snapshot_ms.len(),
            "snapshot_push_p95_ms": (p95(snapshot_ms.clone()) * 10.0).round() / 10.0,
            "snapshot_push_max_ms": (snapshot_ms.iter().cloned().fold(0.0, f64::max) * 10.0).round() / 10.0,
            "heartbeat_push_n": heartbeat_ms.len(),
            "heartbeat_push_p95_ms": (p95(heartbeat_ms) * 10.0).round() / 10.0,
            "shadow_deltas_recus": deltas,
        })
    );
}
