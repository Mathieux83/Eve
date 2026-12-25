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
//!   EVE_VM_AGENT_PTY_DETACHED_IDLE_S idle sans controleur (defaut 600)
//!   EVE_VM_AGENT_PTY_IDLE_S        idle attache (defaut 3600)
//!   EVE_VM_AGENT_STATUS_SOURCE status-source.json publié vers Core
//!                            (défaut $HOME/workspace/eve-chat-v2/status-source.json)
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
use eve_core::chat_inbox::{default_state_dir, ChatInbox, ChatOutbox};
#[cfg(unix)]
use eve_core::monitor_vm::{VmCollector, CHANNEL, PUBLISH_TYPE};
#[cfg(unix)]
use eve_core::panel::PanelExecutor;
#[cfg(unix)]
use eve_core::protocol::{Envelope, Kind};
#[cfg(unix)]
use eve_core::pty_agent::{spawn_manager, PtyEvent, PtyManagerConfig, PtyManagerHandle};
#[cfg(unix)]
use eve_core::status_publish::{desired_from_status_source, Coalescer, Publisher};
#[cfg(unix)]
use eve_core::vm_agent::{backoff_delay, connect_ws, parse_agent_url};
#[cfg(unix)]
use futures_util::{SinkExt, StreamExt};
#[cfg(unix)]
use serde_json::json;
#[cfg(unix)]
use std::time::Duration;
#[cfg(unix)]
use tokio::sync::mpsc;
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
    // Etape 8 : manager PTY persistant (shells survivants aux
    // reconnexions WSS, annonce sans doublon a chaque welcome).
    let pty_config = PtyManagerConfig::from_env();
    eprintln!(
        "eve-vm-agent: PTY actif idle_detache={}s idle_attache={}s",
        pty_config.detached_idle.as_secs(),
        pty_config.attached_idle.as_secs()
    );
    let (pty_handle, mut pty_events) = spawn_manager(pty_config);
    let mut last_seq: u64 = 0;
    let mut status_publisher = Publisher::default();
    let status_source_path = env("EVE_VM_AGENT_STATUS_SOURCE").unwrap_or_else(|| {
        let home = std::env::var("HOME").unwrap_or_default();
        format!("{home}/workspace/eve-chat-v2/status-source.json")
    });
    eprintln!("eve-vm-agent: status-source publie depuis {status_source_path}");
    // Point 12 : inbox durable + outbox réponses Eve dans le dossier
    // dédié agent (~/.local/share/eve-vm-agent/state). Un échec d'ouverture
    // est fatal explicite : sans inbox, Eve ne serait jamais réveillée.
    let state_dir = default_state_dir();
    let mut chat_inbox = match ChatInbox::open(&state_dir) {
        Ok(inbox) => inbox,
        Err(e) => {
            eprintln!(
                "eve-vm-agent: inbox chat impossible ({}): {e}",
                state_dir.display()
            );
            std::process::exit(2);
        }
    };
    let mut chat_outbox = match ChatOutbox::open(&state_dir) {
        Ok(outbox) => outbox,
        Err(e) => {
            eprintln!(
                "eve-vm-agent: outbox chat impossible ({}): {e}",
                state_dir.display()
            );
            std::process::exit(2);
        }
    };
    eprintln!(
        "eve-vm-agent: inbox chat durable {} (réveil hook eve-chat-inbox, réponses outbox)",
        chat_inbox.inbox_path().display()
    );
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
            &mut chat_inbox,
            &mut chat_outbox,
            &panel,
            &pty_handle,
            &mut pty_events,
            &mut status_publisher,
            &status_source_path,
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
    chat_inbox: &mut ChatInbox,
    chat_outbox: &mut ChatOutbox,
    panel: &std::sync::Arc<PanelExecutor>,
    pty: &PtyManagerHandle,
    pty_events: &mut mpsc::Receiver<PtyEvent>,
    status_publisher: &mut Publisher,
    status_source_path: &str,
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
            "channels": ["sys", "agents", "plans", "chat", "panel", "pty"],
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
    // Etape 8 : writer prioritaire unique. Haut = controle/panel/
    // monitor/chat/etat PTY, bas = sortie PTY/scrollback. Un flood
    // PTY ne retarde jamais panel/monitor (plan 5.2), files bornees.
    let (mut sink, mut source) = ws.split();
    let (high_tx, mut high_rx) = mpsc::channel::<String>(128);
    let (low_tx, mut low_rx) = mpsc::channel::<String>(64);
    let (writer_done_tx, mut writer_done_rx) = tokio::sync::oneshot::channel::<()>();
    let writer = tokio::spawn(async move {
        loop {
            let text = tokio::select! {
                biased;
                msg = high_rx.recv() => match msg {
                    Some(t) => t,
                    None => break,
                },
                msg = low_rx.recv() => match msg {
                    Some(t) => t,
                    None => break,
                },
            };
            if sink.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
        let _ = writer_done_tx.send(());
    });
    let env_text = |env: &Envelope| serde_json::to_string(env).unwrap_or_default();
    // Annonce sessions PTY survivantes (adoption Core, anti-doublon).
    pty.announce();
    let mut pending_pty: Option<(bool, String)> = None;
    // Point 1.1 : watch status-source (poll 500 ms, coalescing 1 s stable).
    let mut status_coalescer = Coalescer::default();
    let mut status_tick = tokio::time::interval(Duration::from_millis(500));
    // Point 12 : réponses Eve déposées dans l'outbox par l'agent réveillé,
    // relues toutes les 500 ms et envoyées à Core (auteur eve).
    let mut outbox_tick = tokio::time::interval(Duration::from_millis(500));
    let mut status_seeded = false;
    let result: Result<(), String> = loop {
        tokio::select! {
            biased;
            _ = &mut writer_done_rx => {
                break Err("writer WSS termine".into());
            }
            _ = status_tick.tick(), if status_seeded => {
                if let Ok(bytes) = std::fs::read(status_source_path) {
                    use std::collections::hash_map::DefaultHasher;
                    use std::hash::{Hash, Hasher};
                    let mut hasher = DefaultHasher::new();
                    bytes.hash(&mut hasher);
                    let hash = hasher.finish();
                    let now_ms = chrono_now_ms();
                    if status_coalescer.observe(hash, now_ms) {
                        publish_status_source(status_publisher, &bytes, client_id, &high_tx);
                        status_coalescer.mark_published(hash);
                    }
                }
            }
            _ = outbox_tick.tick() => {
                match chat_outbox.poll() {
                    Ok((commands, end_offset, invalid)) => {
                        if invalid > 0 {
                            eprintln!("eve-vm-agent: outbox chat {invalid} ligne(s) invalide(s) ignoree(s)");
                        }
                        let mut queued = true;
                        for cmd in &commands {
                            let mut env = Envelope::new(
                                Kind::Command, &cmd.typ, "chat", client_id, cmd.payload.clone());
                            // Id stable : dédup commande + message côté Core.
                            env.id = cmd.id.clone();
                            if high_tx.try_send(env_text(&env)).is_err() {
                                queued = false;
                                eprintln!("eve-vm-agent: file haute pleine, reponse chat {} reportee", cmd.id);
                                break;
                            }
                        }
                        if queued && !commands.is_empty() {
                            eprintln!("eve-vm-agent: outbox chat {} commande(s) envoyee(s) a Core", commands.len());
                        }
                        if queued {
                            if let Err(e) = chat_outbox.commit(end_offset) {
                                eprintln!("eve-vm-agent: offset outbox non persiste: {e}");
                            }
                        }
                    }
                    Err(e) => eprintln!("eve-vm-agent: lecture outbox chat impossible: {e}"),
                }
            }
            _ = tick.tick() => {
                if let Some(snap) = collector.collect() {
                    let payload = serde_json::to_value(&snap).unwrap_or(json!(null));
                    let cmd = Envelope::new(Kind::Command, PUBLISH_TYPE, CHANNEL, client_id, payload);
                    // File haute pleine : publish saute, le prochain
                    // tick recoalesce (dernier etat gagne cote Core).
                    let _ = high_tx.try_send(env_text(&cmd));
                } else {
                    eprintln!("eve-vm-agent: collecte ratee, publish saute (pas de valeurs inventees)");
                }
            }
            event = pty_events.recv(), if pending_pty.is_none() => {
                match event {
                    Some((typ, payload, priority)) => {
                        let env = Envelope::new(Kind::Event, &typ, "pty", client_id, payload);
                        let text = env_text(&env);
                        let sent = if priority {
                            high_tx.try_send(text.clone()).is_ok()
                        } else {
                            low_tx.try_send(text.clone()).is_ok()
                        };
                        if !sent {
                            // Backpressure : un evenement en attente,
                            // le manager cesse de lire les masters.
                            pending_pty = Some((priority, text));
                        }
                    }
                    None => break Err("manager PTY termine".into()),
                }
            }
            permit = high_tx.reserve(), if matches!(pending_pty, Some((true, _))) => {
                match permit {
                    Ok(permit) => {
                        if let Some((_, text)) = pending_pty.take() {
                            permit.send(text);
                        }
                    }
                    Err(_) => break Err("file haute fermee".into()),
                }
            }
            permit = low_tx.reserve(), if matches!(pending_pty, Some((false, _))) => {
                match permit {
                    Ok(permit) => {
                        if let Some((_, text)) = pending_pty.take() {
                            permit.send(text);
                        }
                    }
                    Err(_) => break Err("file basse fermee".into()),
                }
            }
            msg = source.next() => {
                match msg {
                    Some(Ok(Message::Text(t))) => {
                        if let Ok(env) = serde_json::from_str::<Envelope>(&t) {
                            if env.typ == "sys.heartbeat" {
                                let hb = Envelope::new(Kind::Control, "sys.heartbeat", "sys", client_id, json!({}));
                                let _ = high_tx.try_send(env_text(&hb));
                            } else if env.typ == "sys.error" {
                                let code = env.payload.get("code")
                                    .and_then(|v| v.as_str()).unwrap_or("?");
                                eprintln!("eve-vm-agent: erreur Core: {code}");
                            }
                            // Etape 6 : demande panneau unicast, execution
                            // en tache (jamais de blocage tete de file
                            // pour l'entree PTY), reponse prioritaire.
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
                                let correlation = env.id.clone();
                                let high_tx = high_tx.clone();
                                let client_id = client_id.to_string();
                                tokio::spawn(async move {
                                    let typ_exec = typ.clone();
                                    let result = tokio::task::spawn_blocking(move || {
                                        panel.execute(&typ_exec, &payload, &command_id, &actor)
                                    }).await;
                                    let payload = match result {
                                        Ok(Ok(value)) => json!({ "ok": true, "result": value }),
                                        Ok(Err(e)) => {
                                            eprintln!("eve-vm-agent: {} {} refuse {}", typ, path_key, e.code);
                                            json!({ "ok": false, "error": serde_json::to_value(&e).unwrap_or(json!(null)) })
                                        }
                                        Err(e) => json!({ "ok": false, "error": { "code": "internal", "message": format!("executant panneau interrompu: {e}"), "retryable": true, "details": null } }),
                                    };
                                    let mut resp = Envelope::new(
                                        Kind::Response, "panel.result", "panel", &client_id, payload);
                                    resp.correlation_id = Some(correlation);
                                    let text = serde_json::to_string(&resp).unwrap_or_default();
                                    let _ = high_tx.send(text).await;
                                    eprintln!("eve-vm-agent: {} {} traite", typ, path_key);
                                });
                            }
                            // Etape 8 : commandes PTY du Core (validees
                            // ici aussi : id, dimensions, base64 borne).
                            if env.kind == Kind::Command && env.typ.starts_with("pty.") {
                                let sid = env.payload.get("session_id")
                                    .and_then(|v| v.as_str()).unwrap_or("");
                                if eve_core::pty::valid_session_id(sid) {
                                    match env.typ.as_str() {
                                        "pty.open" => {
                                            if let Ok((cols, rows)) =
                                                eve_core::pty::parse_dims(&env.payload)
                                            {
                                                let owner = env.payload.get("owner")
                                                    .and_then(|v| v.as_str())
                                                    .unwrap_or("dashboard-pc");
                                                pty.open(sid, owner, cols, rows);
                                            }
                                        }
                                        "pty.input" => {
                                            if let Ok(data) =
                                                eve_core::pty::decode_input(&env.payload)
                                            {
                                                pty.input(sid, data);
                                            }
                                        }
                                        "pty.resize" => {
                                            if let Ok((cols, rows)) =
                                                eve_core::pty::parse_dims(&env.payload)
                                            {
                                                pty.resize(sid, cols, rows);
                                            }
                                        }
                                        "pty.close" => {
                                            let reason = env.payload.get("reason")
                                                .and_then(|v| v.as_str())
                                                .unwrap_or("dashboard_close");
                                            pty.close(sid, reason);
                                        }
                                        "pty.controller" => {
                                            let attached = env.payload
                                                .get("attached")
                                                .and_then(|v| v.as_bool())
                                                .unwrap_or(false);
                                            pty.controller(sid, attached);
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            if env.typ == "agents.snapshot" {
                                if let Some(assignments) = env.payload.get("assignments") {
                                    status_publisher.seed_from_snapshot(assignments);
                                }
                                status_seeded = true;
                                if let Ok(bytes) = std::fs::read(status_source_path) {
                                    use std::collections::hash_map::DefaultHasher;
                                    use std::hash::{Hash, Hasher};
                                    let mut hasher = DefaultHasher::new();
                                    bytes.hash(&mut hasher);
                                    publish_status_source(status_publisher, &bytes, client_id, &high_tx);
                                    status_coalescer.mark_published(hasher.finish());
                                }
                            }
                            if env.typ == "agents.command_result" {
                                let card = env.payload.get("card");
                                let name = card.and_then(|c| c.get("name")).and_then(|v| v.as_str()).unwrap_or("?");
                                let status = card.and_then(|c| c.get("status")).and_then(|v| v.as_str()).unwrap_or("?");
                                eprintln!("eve-vm-agent: agents.command_result {name} status={status}");
                            }
                            if let Some(seq) = env.seq {
                                if seq > *last_seq {
                                    *last_seq = seq;
                                }
                            }
                            if env.typ.starts_with("chat.") {
                                // Point 12 : dépôt durable inbox (dédup
                                // id+edited_at+deleted_at, édition =
                                // correction relue, suppression signalée),
                                // signal de réveil pour le hook Eve.
                                // Aucun contenu de message journalisé.
                                match chat_inbox.handle_event(&env.typ, &env.payload, env.seq) {
                                    Ok(deposited) if deposited > 0 => {
                                        eprintln!(
                                            "eve-vm-agent: {} depose en inbox chat ({deposited})",
                                            env.typ
                                        );
                                        // Présence/typing cohérents : Eve a
                                        // reçu et va répondre (le hook la
                                        // réveille) ; typing éphémère borné
                                        // côté dashboard si le réveil échoue.
                                        if env.typ != "chat.snapshot" {
                                            let typing = Envelope::new(
                                                Kind::Command, "chat.typing", "chat", client_id,
                                                json!({ "channel": "main", "typing": true }));
                                            let _ = high_tx.try_send(env_text(&typing));
                                            if let Some(mid) = env.payload.get("message")
                                                .and_then(|m| m.get("id"))
                                                .and_then(|v| v.as_str())
                                            {
                                                let read = Envelope::new(
                                                    Kind::Command, "chat.read", "chat", client_id,
                                                    json!({ "channel": "main", "up_to_message_id": mid }));
                                                let _ = high_tx.try_send(env_text(&read));
                                            }
                                        }
                                    }
                                    Ok(_) => {}
                                    Err(e) => eprintln!(
                                        "eve-vm-agent: depot inbox chat impossible ({}): {e}",
                                        env.typ
                                    ),
                                }
                            }
                        }
                    }
                    Some(Ok(Message::Ping(data))) => {
                        // Pong via file haute impossible (binaire) :
                        // tungstenite repond seul aux ping en lecture
                        // suivante ; aucun envoi direct (writer unique).
                        let _ = data;
                    }
                    Some(Ok(Message::Close(_))) | None => break Ok(()),
                    Some(Err(e)) => break Err(format!("lecture WSS: {e}")),
                    _ => {}
                }
            }
        }
    };
    writer.abort();
    result
}

#[cfg(unix)]
fn chrono_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Point 1.1 : diff status-source -> commandes agents.* (file haute).
/// JSON illisible = aucun envoi, jamais d'affectation fantôme.
#[cfg(unix)]
fn publish_status_source(
    publisher: &mut Publisher,
    bytes: &[u8],
    client_id: &str,
    high_tx: &mpsc::Sender<String>,
) {
    let value: serde_json::Value = match serde_json::from_slice(bytes) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("eve-vm-agent: status-source illisible, publish saute ({e})");
            return;
        }
    };
    let desired = desired_from_status_source(&value);
    let now_epoch = chrono_now_ms() / 1000;
    let commands = publisher.diff(&desired, now_epoch);
    if commands.is_empty() {
        return;
    }
    eprintln!(
        "eve-vm-agent: status-source -> {} commande(s) agents.* ({} identite(s))",
        commands.len(),
        desired.len()
    );
    for (typ, payload) in commands {
        let env = Envelope::new(Kind::Command, &typ, "agents", client_id, payload);
        let text = serde_json::to_string(&env).unwrap_or_default();
        if high_tx.try_send(text).is_err() {
            eprintln!("eve-vm-agent: file haute pleine, commande {typ} sautee (re-diff au prochain changement)");
        }
    }
}
