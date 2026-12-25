//! Agent VM Eve Core (point 3.2 + étapes 4-6) : connexion WSS sortante unique vers Core,
//! abonné aux canaux sys + plans + chat (pont messages Eve shadow : snapshot/delta
//! reçus, déduplication par id, last_seq repris à la reconnexion, aucun contenu
//! de message journalisé),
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
//!   EVE_VM_AGENT_PANEL_HOME  home panneau (défaut $HOME ; preuve sur copie)
//!   EVE_VM_AGENT_PANEL_JOURNAL journal panneau (défaut eve-file-writes.jsonl)
//!   EVE_VM_AGENT_TARGET      optionnel host:port cible du CONNECT
//!                            (défaut : hôte URL + port explicite ou
//!                            port du schéma 443/80)
//! Sécurité : wss:// partout, ws:// uniquement hôte exactement
//! loopback (localhost/127.0.0.1/::1, userinfo refusé) — le token ne
//! part jamais en clair hors loopback exact. Connexion globale
//! bornée à 10 s (directe et proxy). Backoff reset après welcome.
//! `--once` : collecte un snapshot, l'imprime en JSON, sort (mesure/preuve).
#[cfg(not(unix))]
fn main() {
    eprintln!("eve-vm-agent : Linux uniquement (collecteur /proc), binaire non supporté ici");
    std::process::exit(2);
}

#[cfg(unix)]
use eve_core::monitor_vm::{VmCollector, CHANNEL, PUBLISH_TYPE};
#[cfg(unix)]
use eve_core::panel::PanelExecutor;
#[cfg(unix)]
use eve_core::protocol::{Envelope, Kind};
#[cfg(unix)]
use eve_core::vm_agent::{backoff_delay, connect_ws, parse_agent_url};
#[cfg(unix)]
use futures_util::{SinkExt, StreamExt};
#[cfg(unix)]
use serde_json::json;
#[cfg(unix)]
use std::time::Duration;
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
    // Validation AVANT lecture du token : hôte parsé exactement,
    // ws:// refusé hors loopback exact (token jamais en clair).
    if let Err(e) = parse_agent_url(&url) {
        eprintln!("eve-vm-agent: URL refusée: {e}");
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
    let proxy = env("EVE_VM_AGENT_PROXY");
    let target = env("EVE_VM_AGENT_TARGET");
    let mut backoff = Duration::from_secs(1);
    // Étape 5 : seq repris entre sessions (replay sans perte) + ids chat
    // déjà vus (aucun doublon traité deux fois après reconnexion).
    // Étape 6 : exécutant panneau (seul code qui touche les 7 fichiers VM).
    let panel = match PanelExecutor::from_env() {
        Ok(p) => {
            eprintln!("eve-vm-agent: panneau actif home={}", p.home().display());
            std::sync::Arc::new(p)
        }
        Err(e) => {
            eprintln!("eve-vm-agent: panneau refusé: {e}");
            std::process::exit(2);
        }
    };
    let mut last_seq: u64 = 0;
    let mut seen_chat: std::collections::HashSet<String> = std::collections::HashSet::new();
    loop {
        let mut healthy = false;
        match run_session(
            &url,
            proxy.as_deref(),
            target.as_deref(),
            &client_id,
            &token,
            every,
            &mut collector,
            &mut healthy,
            &mut last_seq,
            &mut seen_chat,
            &panel,
        )
        .await
        {
            Ok(()) => eprintln!("eve-vm-agent: session fermée, reconnexion…"),
            Err(e) => eprintln!("eve-vm-agent: session en échec ({e}), reconnexion…"),
        }
        // Session saine (welcome reçu) : backoff reset à 1 s.
        let (delay, next) = backoff_delay(backoff, healthy);
        tokio::time::sleep(delay).await;
        backoff = next;
    }
}

#[cfg(unix)]
async fn run_session(
    url: &str,
    proxy: Option<&str>,
    target: Option<&str>,
    client_id: &str,
    token: &str,
    every: Duration,
    collector: &mut VmCollector,
    healthy: &mut bool,
    last_seq: &mut u64,
    seen_chat: &mut std::collections::HashSet<String>,
    panel: &std::sync::Arc<PanelExecutor>,
) -> Result<(), String> {
    // Timeout global 10 s dans vm_agent::connect_ws (direct + proxy).
    let mut ws = connect_ws(url, proxy, target).await?;
    let hello = Envelope::new(
        Kind::Control,
        "sys.hello",
        "sys",
        client_id,
        json!({
            "client_id": client_id,
            "token": token,
            "protocol_versions": [1],
            "channels": ["sys", "plans", "chat", "panel"],
            "last_seq": *last_seq,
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
                            "sys.welcome" => { *healthy = true; break }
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
                            // Étape 6 : demande panneau unicast du Core,
                            // exécution locale allowlist/CAS, réponse
                            // corrélée. Jamais de contenu journalisé.
                            if env.kind == Kind::Command
                                && matches!(env.typ.as_str(), "panel.list" | "panel.read" | "panel.write")
                            {
                                let command_id = env.payload.get("command_id")
                                    .and_then(|v| v.as_str()).unwrap_or("").to_string();
                                let actor = env.payload.get("actor_client_id")
                                    .and_then(|v| v.as_str()).unwrap_or("?").to_string();
                                let path_key = env.payload.get("path_key")
                                    .and_then(|v| v.as_str()).unwrap_or("-").to_string();
                                let panel = panel.clone();
                                let typ = env.typ.clone();
                                let payload = env.payload.clone();
                                let result = tokio::task::spawn_blocking(move || {
                                    panel.execute(&typ, &payload, &command_id, &actor)
                                }).await;
                                let payload = match result {
                                    Ok(Ok(value)) => json!({ "ok": true, "result": value }),
                                    Ok(Err(e)) => {
                                        eprintln!("eve-vm-agent: {} {} refusé {}", env.typ, path_key, e.code);
                                        json!({ "ok": false, "error": serde_json::to_value(&e).unwrap_or(json!(null)) })
                                    }
                                    Err(e) => json!({ "ok": false, "error": { "code": "internal", "message": format!("exécutant panneau interrompu: {e}"), "retryable": true, "details": null } }),
                                };
                                let mut resp = Envelope::new(
                                    Kind::Response, "panel.result", "panel", client_id, payload);
                                resp.correlation_id = Some(env.id.clone());
                                let text = serde_json::to_string(&resp).map_err(|e| e.to_string())?;
                                ws.send(Message::Text(text.into())).await
                                    .map_err(|e| format!("panel.result: {e}"))?;
                                eprintln!("eve-vm-agent: {} {} traité", env.typ, path_key);
                            }
                            if let Some(seq) = env.seq {
                                if seq > *last_seq {
                                    *last_seq = seq;
                                }
                            }
                            // Pont chat Eve shadow : type/auteur/id seulement,
                            // jamais le texte ; doublon replay ignoré.
                            if env.typ.starts_with("chat.") {
                                let msg = env.payload.get("message");
                                let id = msg.and_then(|m| m.get("id"))
                                    .and_then(|v| v.as_str()).unwrap_or("");
                                let author = msg.and_then(|m| m.get("author"))
                                    .and_then(|v| v.as_str()).unwrap_or("?");
                                if env.typ == "chat.snapshot" {
                                    let n = env.payload.get("messages")
                                        .and_then(|v| v.as_array()).map(|a| a.len())
                                        .unwrap_or(0);
                                    eprintln!("eve-vm-agent: chat.snapshot {n} message(s) shadow");
                                } else if !id.is_empty() && !seen_chat.insert(id.to_string()) {
                                    eprintln!("eve-vm-agent: {} doublon ignoré id={id}", env.typ);
                                } else {
                                    eprintln!("eve-vm-agent: {} auteur={author} id={id}", env.typ);
                                }
                                if seen_chat.len() > 5000 {
                                    seen_chat.clear();
                                }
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
