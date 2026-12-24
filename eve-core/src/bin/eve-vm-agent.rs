//! Agent VM Eve Core (point 3.2) : connexion WSS sortante unique vers Core,
//! publie monitor.vm_publish toutes les 2–5 s (coalescé côté Core, hub
//! 150 ms), reconnexion backoff exponentiel borné. Token depuis fichier ou
//! env, jamais loggé. Client WebSocket : tokio-tungstenite déjà dépendance
//! du crate (rustls + webpki-roots, certificat Tailscale validé).
//!
//! Env :
//!   EVE_VM_AGENT_URL         wss://<core>:2027/ws (requis hors --once)
//!   EVE_VM_AGENT_TOKEN_FILE  fichier token (prioritaire, recommandé)
//!   EVE_VM_AGENT_TOKEN       token en env (jamais loggé)
//!   EVE_VM_AGENT_CLIENT_ID   défaut "agent-vm"
//!   EVE_VM_AGENT_INTERVAL_S  défaut 3, borné 2..5
//!   EVE_VM_AGENT_PROXY       optionnel host:port d'un proxy HTTP CONNECT
//!                            (VM Eve : tunnel tailnet, TLS bout-en-bout,
//!                            SNI/certificat depuis l'URL wss)
//!   EVE_VM_AGENT_TARGET      optionnel host:port cible du CONNECT
//!                            (défaut : host:port de l'URL)
//! `--once` : collecte un snapshot, l'imprime en JSON, sort (mesure/preuve).
#[cfg(not(unix))]
fn main() {
    eprintln!("eve-vm-agent : Linux uniquement (collecteur /proc), binaire non supporté ici");
    std::process::exit(2);
}

#[cfg(unix)]
use eve_core::monitor_vm::{VmCollector, CHANNEL, PUBLISH_TYPE};
#[cfg(unix)]
use eve_core::protocol::{Envelope, Kind};
#[cfg(unix)]
use futures_util::{SinkExt, StreamExt};
#[cfg(unix)]
use serde_json::json;
#[cfg(unix)]
use std::time::Duration;
#[cfg(unix)]
use tokio::io::{AsyncReadExt, AsyncWriteExt};
#[cfg(unix)]
use tokio_tungstenite::tungstenite::Message;

#[cfg(unix)]
fn env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

#[cfg(unix)]
fn load_token() -> Result<String, String> {
    if let Some(path) = env("EVE_VM_AGENT_TOKEN_FILE") {
        let token = std::fs::read_to_string(&path)
            .map_err(|e| format!("token file illisible ({path}): {e}"))?;
        let token = token.trim().to_string();
        if token.is_empty() {
            return Err("token file vide".into());
        }
        return Ok(token);
    }
    env("EVE_VM_AGENT_TOKEN")
        .ok_or_else(|| "EVE_VM_AGENT_TOKEN_FILE ou EVE_VM_AGENT_TOKEN requis (jamais loggé)".into())
}

#[cfg(unix)]
fn interval() -> Duration {
    let secs: u64 = env("EVE_VM_AGENT_INTERVAL_S")
        .and_then(|v| v.parse().ok())
        .unwrap_or(3)
        .clamp(2, 5);
    Duration::from_secs(secs)
}

#[cfg(unix)]
#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut collector = VmCollector::default();
    if args.iter().any(|a| a == "--once") {
        // Deux collectes espacées : la seconde a un delta CPU réel.
        let _ = collector.collect();
        tokio::time::sleep(Duration::from_millis(300)).await;
        match collector.collect() {
            Some(snap) => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&snap).unwrap_or_else(|_| "{}".into())
                );
            }
            None => {
                eprintln!("eve-vm-agent: collecte impossible (/proc/meminfo illisible)");
                std::process::exit(1);
            }
        }
        return;
    }

    let url = match env("EVE_VM_AGENT_URL") {
        Some(u) => u,
        None => {
            eprintln!("eve-vm-agent: EVE_VM_AGENT_URL requis (wss://…/ws)");
            std::process::exit(2);
        }
    };
    if !url.starts_with("wss://") && !url.starts_with("ws://127.0.0.1") {
        eprintln!("eve-vm-agent: URL refusée, wss:// requis (ws:// loopback toléré en test)");
        std::process::exit(2);
    }
    let token = match load_token() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("eve-vm-agent: {e}");
            std::process::exit(2);
        }
    };
    let client_id = env("EVE_VM_AGENT_CLIENT_ID").unwrap_or_else(|| "agent-vm".into());
    let every = interval();
    let mut backoff = Duration::from_secs(1);
    loop {
        match run_session(&url, &client_id, &token, every, &mut collector).await {
            Ok(()) => eprintln!("eve-vm-agent: session fermée, reconnexion…"),
            Err(e) => eprintln!("eve-vm-agent: session en échec ({e}), reconnexion…"),
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

/// Connexion WSS, directe ou via proxy HTTP CONNECT (opt-in env).
/// Le TLS reste bout-en-bout : le proxy ne voit que le CONNECT,
/// le certificat est validé pour le nom de l'URL wss.
#[cfg(unix)]
async fn connect_ws(
    url: &str,
) -> Result<
    tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    String,
> {
    let Some(proxy) = env("EVE_VM_AGENT_PROXY") else {
        let (ws, _) = tokio_tungstenite::connect_async(url)
            .await
            .map_err(|e| format!("connexion WSS: {e}"))?;
        return Ok(ws);
    };
    let target = env("EVE_VM_AGENT_TARGET").unwrap_or_else(|| {
        url.trim_start_matches("wss://")
            .trim_start_matches("ws://")
            .split('/')
            .next()
            .unwrap_or_default()
            .to_string()
    });
    let mut stream = tokio::net::TcpStream::connect(&proxy)
        .await
        .map_err(|e| format!("proxy CONNECT {proxy} injoignable: {e}"))?;
    let req = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n");
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| format!("proxy CONNECT écriture: {e}"))?;
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        let n = stream
            .read(&mut byte)
            .await
            .map_err(|e| format!("proxy CONNECT lecture: {e}"))?;
        if n == 0 || buf.len() > 8192 {
            return Err("proxy CONNECT: réponse tronquée ou trop longue".into());
        }
        buf.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&buf);
    if !head.starts_with("HTTP/1.1 200") && !head.starts_with("HTTP/1.0 200") {
        let status = head.lines().next().unwrap_or("?");
        return Err(format!("proxy CONNECT refusé: {status}"));
    }
    let (ws, _) = tokio_tungstenite::client_async_tls(url, stream)
        .await
        .map_err(|e| format!("connexion WSS via proxy: {e}"))?;
    Ok(ws)
}

#[cfg(unix)]
async fn run_session(
    url: &str,
    client_id: &str,
    token: &str,
    every: Duration,
    collector: &mut VmCollector,
) -> Result<(), String> {
    let mut ws = connect_ws(url).await?;
    let hello = Envelope::new(
        Kind::Control,
        "sys.hello",
        "sys",
        client_id,
        json!({
            "client_id": client_id,
            "token": token,
            "protocol_versions": [1],
            "channels": ["sys"],
        }),
    );
    ws.send(Message::Text(
        serde_json::to_string(&hello)
            .map_err(|e| e.to_string())?
            .into(),
    ))
    .await
    .map_err(|e| format!("hello: {e}"))?;

    // Attendre sys.welcome (ou sys.error) avant de publier.
    let welcome_deadline = tokio::time::sleep(Duration::from_secs(10));
    tokio::pin!(welcome_deadline);
    loop {
        tokio::select! {
            _ = &mut welcome_deadline => return Err("welcome absent sous 10 s".into()),
            msg = ws.next() => {
                match msg {
                    Some(Ok(Message::Text(t))) => {
                        let env: Envelope = serde_json::from_str(&t)
                            .map_err(|_| "réponse hello illisible".to_string())?;
                        match env.typ.as_str() {
                            "sys.welcome" => break,
                            "sys.error" => {
                                let code = env.payload.get("code")
                                    .and_then(|v| v.as_str()).unwrap_or("?");
                                return Err(format!("hello refusé: {code}"));
                            }
                            _ => continue,
                        }
                    }
                    Some(Ok(Message::Ping(data))) => {
                        ws.send(Message::Pong(data)).await.map_err(|e| e.to_string())?;
                    }
                    _ => return Err("connexion fermée pendant hello".into()),
                }
            }
        }
    }
    eprintln!(
        "eve-vm-agent: connecté à Core, publish toutes les {} s",
        every.as_secs()
    );

    let mut tick = tokio::time::interval(every);
    loop {
        tokio::select! {
            _ = tick.tick() => {
                if let Some(snap) = collector.collect() {
                    let payload = serde_json::to_value(&snap).map_err(|e| e.to_string())?;
                    let cmd = Envelope::new(Kind::Command, PUBLISH_TYPE, CHANNEL, client_id, payload);
                    let text = serde_json::to_string(&cmd).map_err(|e| e.to_string())?;
                    ws.send(Message::Text(text.into())).await
                        .map_err(|e| format!("publish: {e}"))?;
                } else {
                    eprintln!("eve-vm-agent: collecte ratée, publish sauté (pas de valeurs inventées)");
                }
            }
            msg = ws.next() => {
                match msg {
                    Some(Ok(Message::Text(t))) => {
                        if let Ok(env) = serde_json::from_str::<Envelope>(&t) {
                            if env.typ == "sys.heartbeat" {
                                let hb = Envelope::new(Kind::Control, "sys.heartbeat", "sys", client_id, json!({}));
                                let text = serde_json::to_string(&hb).map_err(|e| e.to_string())?;
                                ws.send(Message::Text(text.into())).await.map_err(|e| e.to_string())?;
                            } else if env.typ == "sys.error" {
                                let code = env.payload.get("code")
                                    .and_then(|v| v.as_str()).unwrap_or("?");
                                eprintln!("eve-vm-agent: erreur Core: {code}");
                            }
                        }
                    }
                    Some(Ok(Message::Ping(data))) => {
                        ws.send(Message::Pong(data)).await.map_err(|e| e.to_string())?;
                    }
                    Some(Ok(Message::Close(_))) | None => return Ok(()),
                    Some(Err(e)) => return Err(format!("lecture WSS: {e}")),
                    _ => {}
                }
            }
        }
    }
}
