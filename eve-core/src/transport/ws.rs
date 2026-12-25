//! Session WebSocket /ws : hello, snapshots, boucle priorisee, dispatch.
use super::*;

pub(super) async fn ws_session<S>(
    state: Arc<AppState>,
    ws: tokio_tungstenite::WebSocketStream<Prefixed<S>>,
    peer: SocketAddr,
    header_principal: Option<Principal>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut sink, mut source) = ws.split();
    // Hello obligatoire sous 5 s (§5.2).
    let hello = tokio::time::timeout(Duration::from_secs(5), source.next()).await;
    let hello_env: Envelope = match hello {
        Ok(Some(Ok(Message::Text(text)))) => match serde_json::from_str::<Envelope>(&text) {
            Ok(env) => env,
            Err(_) => {
                send_error(
                    &mut sink,
                    &ApiError::new("validation_failed", "Hello illisible"),
                    None,
                )
                .await;
                return;
            }
        },
        _ => return,
    };
    if hello_env.typ != "sys.hello" || hello_env.kind != Kind::Control {
        send_error(
            &mut sink,
            &ApiError::new("validation_failed", "Premier message: sys.hello attendu"),
            Some(&hello_env),
        )
        .await;
        return;
    }
    let versions: Vec<u64> = hello_env
        .payload
        .get("protocol_versions")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_u64()).collect())
        .unwrap_or_default();
    if !versions.contains(&(PROTOCOL_VERSION as u64)) {
        send_error(
            &mut sink,
            &ApiError::new("protocol_unsupported", "Protocole v1 requis"),
            Some(&hello_env),
        )
        .await;
        return;
    }
    let client_id = hello_env
        .payload
        .get("client_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let principal = match header_principal {
        Some(p) if p.client_id == client_id => p,
        Some(_) => {
            send_error(&mut sink, &ApiError::unauthorized(), Some(&hello_env)).await;
            return;
        }
        None => {
            let token = hello_env.payload.get("token").and_then(|v| v.as_str());
            match state.auth.authenticate_reason(token, Some(&client_id)) {
                Ok(p) => p,
                Err((e, reason)) => {
                    log(&format!(
                        "refus WS hello depuis {} client {}: {} ({})",
                        peer.ip(),
                        client_id,
                        e.code,
                        reason
                    ));
                    send_error(&mut sink, &e, Some(&hello_env)).await;
                    return;
                }
            }
        }
    };
    let requested: Vec<String> = hello_env
        .payload
        .get("channels")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_else(|| vec!["sys".into()]);
    // Un client ne reçoit que les canaux de ses scopes (§5.3) :
    // agents -> agents:read, monitor -> monitor:read (point 3.1).
    let monitor_denied =
        requested.iter().any(|c| c == "monitor") && principal.require("monitor:read").is_err();
    // Plans étape 4 : canal `plans` (alias `plans:<project_id>` normalisé,
    // filtrage projet côté client), scope plans:read.
    let plans_denied = requested
        .iter()
        .any(|c| c == "plans" || c.starts_with("plans:"))
        && principal.require("plans:read").is_err();
    // Chat shadow étape 5 : canal `chat` (alias `chat:<canal>` normalisé,
    // filtrage canal côté client), scope chat:read.
    let chat_denied = requested
        .iter()
        .any(|c| c == "chat" || c.starts_with("chat:"))
        && principal.require("chat:read").is_err();
    // Panneau étape 6 : canal panel, dashboard panel:read ou agent-vm
    // panel:execute ; iPhone aucun accès même si un scope fuit.
    let panel_allowed = (principal.kind == "dashboard-pc"
        && principal.require("panel:read").is_ok())
        || (principal.kind == "agent-vm" && principal.require("panel:execute").is_ok());
    let panel_denied = requested.iter().any(|c| c == "panel") && !panel_allowed;
    // Eve Run shadow étape 7 : canal run, dashboard/agent-vm/iphone
    // run:read (lecture vues rédigées) ; écriture refusée côté gates.
    let run_allowed = matches!(
        principal.kind.as_str(),
        "dashboard-pc" | "agent-vm" | "iphone"
    ) && principal.require("run:read").is_ok();
    let run_denied = requested.iter().any(|c| c == "run") && !run_allowed;
    // PTY etape 8 : canal pty (alias pty:<session_id> normalise),
    // dashboard pty:read ou agent-vm pty:execute ; iPhone aucun acces.
    let pty_allowed = (principal.kind == "dashboard-pc" && principal.require("pty:read").is_ok())
        || (principal.kind == "agent-vm" && principal.require("pty:execute").is_ok());
    let pty_denied = requested
        .iter()
        .any(|c| c == "pty" || c.starts_with("pty:"))
        && !pty_allowed;
    let mut channels: Vec<String> = Vec::new();
    for c in requested {
        let normalized = if c == "plans" || c.starts_with("plans:") {
            "plans".to_string()
        } else if c == "chat" || c.starts_with("chat:") {
            "chat".to_string()
        } else if c == "pty" || c.starts_with("pty:") {
            "pty".to_string()
        } else {
            c
        };
        let allowed = normalized == "sys"
            || (normalized == "agents" && principal.require("agents:read").is_ok())
            || (normalized == "monitor" && principal.require("monitor:read").is_ok())
            || (normalized == "plans" && principal.require("plans:read").is_ok())
            || (normalized == "chat" && principal.require("chat:read").is_ok())
            || (normalized == "panel" && panel_allowed)
            || (normalized == "run" && run_allowed)
            || (normalized == "pty" && pty_allowed);
        if allowed && !channels.contains(&normalized) {
            channels.push(normalized);
        }
    }
    let channels = if channels.is_empty() {
        vec!["sys".to_string()]
    } else {
        channels
    };

    let mut sub = state.hub.subscribe(channels.clone());
    let welcome = Envelope {
        correlation_id: Some(hello_env.id.clone()),
        ..Envelope::new(
            Kind::Control,
            "sys.welcome",
            "sys",
            "eve-core",
            json!({
                "protocol": PROTOCOL_VERSION,
                "server_version": env!("CARGO_PKG_VERSION"),
                "seq_head": state.hub.head_seq(),
                "channels": channels,
                "client_id": principal.client_id,
                "client_kind": principal.kind,
                "scopes": principal.scopes,
                "tls": state.cfg.tls_mode(),
                "shadow": true,
                "registry_identities": state.registry.try_read().map(|r| r.identities.len()).unwrap_or(0),
                "write_policy": if state.cfg.tls_cert.is_none() { "loopback_only_tls_pending" } else { "tls_authenticated" },
            }),
        )
    };
    if !send_env(&mut sink, &welcome).await {
        state.hub.unsubscribe(sub.id);
        return;
    }
    if monitor_denied {
        send_error(
            &mut sink,
            &ApiError::forbidden_scope("monitor:read"),
            Some(&hello_env),
        )
        .await;
    }
    if plans_denied {
        send_error(
            &mut sink,
            &ApiError::forbidden_scope("plans:read"),
            Some(&hello_env),
        )
        .await;
    }
    if chat_denied {
        send_error(
            &mut sink,
            &ApiError::forbidden_scope("chat:read"),
            Some(&hello_env),
        )
        .await;
    }
    if panel_denied {
        send_error(
            &mut sink,
            &ApiError::forbidden_scope("panel:read").with_details(json!({
                "reason": if principal.kind == "iphone" { "iphone_aucun_acces_panel" } else { "panel_scope_absent" },
                "client_kind": principal.kind,
            })),
            Some(&hello_env),
        )
        .await;
    }
    if run_denied {
        send_error(
            &mut sink,
            &ApiError::forbidden_scope("run:read").with_details(json!({
                "reason": "run_scope_absent",
                "client_kind": principal.kind,
            })),
            Some(&hello_env),
        )
        .await;
    }
    // Enregistrement exécutant panneau : agent-vm panel:execute seul.
    if pty_denied {
        send_error(
            &mut sink,
            &ApiError::forbidden_scope("pty:read").with_details(json!({
                "reason": if principal.kind == "iphone" { "iphone_aucun_acces_pty" } else { "pty_scope_absent" },
                "client_kind": principal.kind,
            })),
            Some(&hello_env),
        )
        .await;
    }
    let (panel_session, mut panel_rx) = if crate::panel::executor_gate(&principal).is_ok() {
        let (session, rx) = state.panel.lock().unwrap().register(&principal.client_id);
        (Some(session), Some(rx))
    } else {
        (None, None)
    };
    // Enregistrement executant PTY : agent-vm pty:execute seul.
    let (pty_agent_session, mut pty_agent_rx) = if crate::pty::executor_gate(&principal).is_ok() {
        let (gen, rx) = state
            .pty
            .lock()
            .unwrap()
            .register_agent(&principal.client_id);
        (Some(gen), Some(rx))
    } else {
        (None, None)
    };
    let mut pty_agent_open = pty_agent_rx.is_some();
    // File unicast sortie PTY vers ce controleur (bornee).
    let (pty_ctrl_tx, mut pty_ctrl_rx) = mpsc::channel::<Envelope>(crate::pty::CONTROLLER_QUEUE);
    let mut pty_ctrl_open = true;
    if channels.iter().any(|c| c == "monitor") {
        // Le snapshot initial ci-dessous compte pour la cadence 2 s :
        // pas de push périodique collé juste derrière.
        state.monitor.lock().unwrap().last_push = Some(Instant::now());
    }
    // Resync : replay si couvert, sinon resync_required + snapshot (§5.3).
    let last_seq = hello_env
        .payload
        .get("last_seq")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    match state.hub.replay(last_seq) {
        Some(events) if last_seq > 0 && !events.is_empty() => {
            for env in events
                .into_iter()
                .filter(|e| e.channel == "sys" || channels.contains(&e.channel))
            {
                if !send_env(&mut sink, &env).await {
                    break;
                }
            }
        }
        Some(_) if last_seq > 0 => {} // déjà à jour
        _ => {
            if last_seq > 0 {
                let resync = Envelope::new(
                    Kind::Control,
                    "sys.resync_required",
                    "sys",
                    "eve-core",
                    json!({ "channel": "sys", "reason": "hors fenêtre de replay", "seq_head": state.hub.head_seq() }),
                );
                let _ = send_env(&mut sink, &resync).await;
            }
            if principal.require("agents:read").is_ok() {
                if let Ok(snap) = state.snapshot_value() {
                    let mut env =
                        Envelope::new(Kind::Event, "sys.snapshot", "sys", "eve-core", snap);
                    env.seq = Some(state.hub.head_seq());
                    let _ = send_env(&mut sink, &env).await;
                }
            }
        }
    }
    // Snapshot registre (même source Liste/Pyramide) si canal agents abonné :
    // toujours, même en reconnexion last_seq > 0. L'agent VM ne publie
    // status-source qu'après ce seed ; sans snapshot au reconnect, sa
    // publication meurt en silence (régression étape 6 prouvée en réel).
    if channels.iter().any(|c| c == "agents") {
        let mut snap = state.registry.read().unwrap().snapshot();
        snap["seq_head"] = json!(state.hub.head_seq());
        let mut env = Envelope::new(Kind::Event, "agents.snapshot", "agents", "eve-core", snap);
        env.seq = Some(state.hub.head_seq());
        let _ = send_env(&mut sink, &env).await;
    }
    // Snapshot Plans (étape 4) si canal plans abonné et pas de replay
    // couvrant : snapshot + delta live ensuite.
    if channels.iter().any(|c| c == "plans") && last_seq == 0 {
        let mut snap = state.plans.read().unwrap().snapshot();
        snap["seq_head"] = json!(state.hub.head_seq());
        let mut env = Envelope::new(Kind::Event, "plans.snapshot", "plans", "eve-core", snap);
        env.seq = Some(state.hub.head_seq());
        let _ = send_env(&mut sink, &env).await;
    }
    // Snapshot Chat shadow (étape 5) si canal chat abonné et pas de replay
    // couvrant : derniers messages + présence, delta live ensuite.
    if channels.iter().any(|c| c == "chat") && last_seq == 0 {
        let mut snap = state
            .chat
            .read()
            .unwrap()
            .snapshot(crate::chat::DEFAULT_CHANNEL, 100);
        snap["seq_head"] = json!(state.hub.head_seq());
        snap["presence"] = json!(state
            .chat_presence
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect::<Vec<_>>());
        let mut env = Envelope::new(Kind::Event, "chat.snapshot", "chat", "eve-core", snap);
        env.seq = Some(state.hub.head_seq());
        let _ = send_env(&mut sink, &env).await;
    }
    if channels.iter().any(|c| c == "chat") {
        let author = crate::chat::author_for_kind(&principal.kind).unwrap_or("inconnu");
        state.chat_presence.lock().unwrap().insert(
            principal.client_id.clone(),
            json!({
                "client_id": principal.client_id, "client_kind": principal.kind,
                "author": author, "online": true,
                "since": crate::protocol::now_iso(),
            }),
        );
        state.hub.publish_coalesced_ephemeral(state.hub.event(
            "chat.presence_changed",
            "chat",
            json!({
                "client_id": principal.client_id, "client_kind": principal.kind,
                "author": author, "online": true,
                "coalesce_key": format!("presence-{}", principal.client_id),
                "shadow": true,
            }),
        ));
    }
    // Snapshot Panneau (étape 6) : allowlist + présence agent, aucun
    // contenu ; la lecture passe par panel.read / GET API.
    if channels.iter().any(|c| c == "panel") && last_seq == 0 {
        let mut env = Envelope::new(
            Kind::Event,
            "panel.snapshot",
            crate::panel::CHANNEL,
            "eve-core",
            json!({
                "files": crate::panel::ConfigKey::all().iter().map(|k| json!({
                    "path_key": k.path_key(), "file_name": k.file_name(),
                    "display_path": k.display_path(),
                })).collect::<Vec<_>>(),
                "agent_online": state.panel.lock().unwrap().agent_online(),
                "shadow": true, "write_queue_v5": "fallback_conserve",
            }),
        );
        env.seq = Some(state.hub.head_seq());
        let _ = send_env(&mut sink, &env).await;
    }
    // Snapshot Eve Run shadow (étape 7) : historique récent + pont,
    // sortie en queue seulement ; delta live ensuite.
    if channels.iter().any(|c| c == "run") && last_seq == 0 {
        let mut env = Envelope::new(
            Kind::Event,
            "run.snapshot",
            crate::run_executor::CHANNEL,
            "eve-core",
            state.run.lock().unwrap().snapshot(),
        );
        env.seq = Some(state.hub.head_seq());
        let _ = send_env(&mut sink, &env).await;
    }
    // Snapshot initial monitoring (point 3.1) puis push périodique serveur.
    if channels.iter().any(|c| c == "pty") && last_seq == 0 {
        let mut env = Envelope::new(
            Kind::Event,
            "pty.snapshot",
            crate::pty::CHANNEL,
            "eve-core",
            {
                let mut snap = state.pty.lock().unwrap().snapshot();
                snap["pc_bridge_online"] = json!(pty_pc_bridge_fresh(&state.cfg.data_dir));
                snap
            },
        );
        env.seq = Some(state.hub.head_seq());
        let _ = send_env(&mut sink, &env).await;
    }
    if channels.iter().any(|c| c == "monitor") {
        match monitor_snapshot(&state).await {
            Ok(snap) => {
                let env = Envelope::new(
                    Kind::Event,
                    "monitor.pc_snapshot",
                    "monitor",
                    "eve-core",
                    snap,
                );
                let _ = send_env(&mut sink, &env).await;
            }
            Err(e) => send_error(&mut sink, &e, None).await,
        }
    }
    // Snapshot monitoring VM initial si canal monitor abonné (offline
    // honnête si aucun publish), delta live ensuite (point 3.2).
    if channels.iter().any(|c| c == "monitor") {
        // Éphémère comme le push live : aucun seq (jamais journalisé).
        let env = Envelope::new(
            Kind::Event,
            crate::monitor_vm::SNAPSHOT_TYPE,
            crate::monitor_vm::CHANNEL,
            "eve-core",
            state.monitor_vm.view(),
        );
        let _ = send_env(&mut sink, &env).await;
    }
    if let Err(e) = state.hub.publish(state.hub.event(
        "sys.presence_changed",
        "sys",
        json!({
            "client_id": principal.client_id, "client_kind": principal.kind, "online": true,
            "since": crate::protocol::now_iso(),
        }),
    )) {
        log(&format!("publish sys.presence_changed échoué : {e}"));
    }

    let heartbeat = Duration::from_millis(state.cfg.heartbeat_ms.max(100));
    let mut tick = tokio::time::interval(heartbeat);
    let mut last_seen = Instant::now();
    let mut msg_window_start = Instant::now();
    let mut msg_count: u32 = 0;
    // Priorites d'envoi bornees (plan 5.2) : controle > hub
    // (agents/chat/run) > commandes agent/panel > sortie PTY >
    // monitoring (coalesce hub), mais rafales plafonnees pour ne
    // jamais affamer l'entrant (Ctrl+C pendant un flood PTY).
    let mut pty_paused_since: Option<Instant> = None;
    let mut hub_streak: u32 = 0;
    let mut agent_streak: u32 = 0;
    let mut pty_streak: u32 = 0;
    loop {
        tokio::select! {
            biased;
            _ = tick.tick() => {
                hub_streak = 0;
                agent_streak = 0;
                pty_streak = 0;
                if last_seen.elapsed() > heartbeat * 2 + Duration::from_secs(1) {
                    log(&format!("WS heartbeat manqué, fermeture client {}", principal.client_id));
                    break;
                }
                let env = Envelope::new(Kind::Control, "sys.heartbeat", "sys", "eve-core",
                    json!({ "ts": crate::protocol::now_iso() }));
                if !send_env(&mut sink, &env).await { break; }
            }
            pushed = sub.rx.recv(), if hub_streak < 32 => {
                hub_streak += 1;
                match pushed {
                    Some(env) => {
                        if !send_env(&mut sink, &env).await { break; }
                    }
                    None => {
                        // File débordée ou désinscrit : slow_consumer puis fermeture (§5.3).
                        let env = Envelope::new(Kind::Control, "sys.slow_consumer", "sys", "eve-core",
                            json!({ "channel": "sys", "dropped": 1 }));
                        let _ = send_env(&mut sink, &env).await;
                        break;
                    }
                }
            }
            panel_env = async {
                match &mut panel_rx {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                if let Some(env) = panel_env {
                    if !send_env(&mut sink, &env).await { break; }
                }
            }
            pty_cmd = async {
                match &mut pty_agent_rx {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            }, if pty_agent_open && agent_streak < 32 => {
                agent_streak += 1;
                match pty_cmd {
                    Some(env) => {
                        if !send_env(&mut sink, &env).await { break; }
                    }
                    None => pty_agent_open = false,
                }
            }
            pty_out = pty_ctrl_rx.recv(), if pty_ctrl_open && pty_streak < 8 => {
                pty_streak += 1;
                match pty_out {
                    Some(env) => {
                        if !send_env(&mut sink, &env).await { break; }
                    }
                    None => pty_ctrl_open = false,
                }
            }
            // Rafales epuisees et aucun entrant : reset temporise
            // (sinon un flood PTY attendrait le heartbeat).
            _ = tokio::time::sleep(Duration::from_millis(5)),
                if hub_streak >= 32 || agent_streak >= 32 || pty_streak >= 8
                    || pty_paused_since.is_some() =>
            {
                hub_streak = 0;
                agent_streak = 0;
                pty_streak = 0;
                if let Some(since) = pty_paused_since {
                    if since.elapsed() > Duration::from_secs(2) {
                        let events =
                            state.pty.lock().unwrap().detach_slow_controllers();
                        state.publish_pty_events(events);
                        pty_paused_since = None;
                    } else if !state
                        .pty
                        .lock()
                        .unwrap()
                        .flush_pending_controllers()
                    {
                        pty_paused_since = None;
                    }
                }
            }
            incoming = source.next(), if pty_paused_since.is_none() => {
                let msg = match incoming {
                    Some(Ok(m)) => m,
                    _ => break,
                };
                last_seen = Instant::now();
                hub_streak = 0;
                agent_streak = 0;
                pty_streak = 0;
                if msg_window_start.elapsed() > Duration::from_secs(10) {
                    msg_window_start = Instant::now();
                    msg_count = 0;
                }
                match msg {
                    Message::Text(text) => {
                        if text.len() > crate::panel::MAX_PANEL_FRAME_BYTES {
                            send_error(&mut sink, &ApiError::new("frame_too_large", "Frame trop grande"), None).await;
                            break;
                        }
                        let env: Envelope = match serde_json::from_str(&text) {
                            Ok(e) => e,
                            Err(_) => {
                                msg_count += 1;
                                if msg_count > 120 {
                                    send_error(&mut sink, &ApiError::new("rate_limited", "Trop de messages")
                                        .with_details(json!({ "retry_after_ms": 1000 })), None).await;
                                    break;
                                }
                                send_error(&mut sink, &ApiError::new("validation_failed", "Enveloppe illisible"), None).await;
                                continue;
                            }
                        };
                        // Flux PTY (frappe/sortie/scrollback) exemptes du
                        // compteur generique 120/10 s : bornes octets et
                        // files dediees a la place (flood sans coupure).
                        let pty_stream = matches!(
                            env.typ.as_str(),
                            "pty.input" | "pty.output" | "pty.scrollback"
                        );
                        if !pty_stream {
                            msg_count += 1;
                            if msg_count > 120 {
                                send_error(&mut sink, &ApiError::new("rate_limited", "Trop de messages")
                                    .with_details(json!({ "retry_after_ms": 1000 })), None).await;
                                break;
                            }
                        }
                        if text.len() > MAX_FRAME_BYTES && !env.typ.starts_with("panel.") {
                            send_error(&mut sink, &ApiError::new("frame_too_large", "Frame trop grande hors panneau"), None).await;
                            break;
                        }
                        if env.typ == "sys.heartbeat" {
                            continue;
                        }
                        if env.typ == "sys.resync" {
                            // Resync explicite : replay si couvert, sinon snapshot registre.
                            let since = env.payload.get("since_seq").and_then(|v| v.as_u64()).unwrap_or(0);
                            match state.hub.replay(since) {
                                Some(events) if since > 0 => {
                                    for replayed in events.into_iter().filter(|e| {
                                        e.channel == "sys" || channels.contains(&e.channel)
                                    }) {
                                        if !send_env(&mut sink, &replayed).await { break; }
                                    }
                                }
                                _ => {
                                    if principal.require("agents:read").is_ok() {
                                        let mut snap = state.registry.read().unwrap().snapshot();
                                        snap["seq_head"] = json!(state.hub.head_seq());
                                        let mut snap_env = Envelope::new(Kind::Event, "agents.snapshot", "agents", "eve-core", snap);
                                        snap_env.seq = Some(state.hub.head_seq());
                                        let _ = send_env(&mut sink, &snap_env).await;
                                    }
                                    if channels.iter().any(|c| c == "chat")
                                        && principal.require("chat:read").is_ok() {
                                        let mut snap = state.chat.read().unwrap().snapshot(
                                            crate::chat::DEFAULT_CHANNEL, 100);
                                        snap["seq_head"] = json!(state.hub.head_seq());
                                        let mut snap_env = Envelope::new(Kind::Event, "chat.snapshot", "chat", "eve-core", snap);
                                        snap_env.seq = Some(state.hub.head_seq());
                                        let _ = send_env(&mut sink, &snap_env).await;
                                    }
                                    if channels.iter().any(|c| c == "plans")
                                        && principal.require("plans:read").is_ok() {
                                        let mut snap = state.plans.read().unwrap().snapshot();
                                        snap["seq_head"] = json!(state.hub.head_seq());
                                        let mut snap_env = Envelope::new(Kind::Event, "plans.snapshot", "plans", "eve-core", snap);
                                        snap_env.seq = Some(state.hub.head_seq());
                                        let _ = send_env(&mut sink, &snap_env).await;
                                    }
                                }
                            }
                            continue;
                        }
                        if env.typ == crate::monitor_vm::PUBLISH_TYPE
                            && env.kind == Kind::Command
                        {
                            match state.apply_monitor_vm_publish(&principal, peer, &env.payload) {
                                Ok(response) => {
                                    let mut resp = Envelope::new(
                                        Kind::Response,
                                        "monitor.command_result",
                                        crate::monitor_vm::CHANNEL,
                                        "eve-core",
                                        response,
                                    );
                                    resp.correlation_id = Some(env.id.clone());
                                    if !send_env(&mut sink, &resp).await { break; }
                                }
                                Err(e) => {
                                    log(&format!("refus WS {} client {} depuis {}: {}", env.typ, principal.client_id, peer.ip(), e.code));
                                    send_error(&mut sink, &e, Some(&env)).await;
                                }
                            }
                            continue;
                        }
                        if env.typ.starts_with("monitor.") && env.kind == Kind::Command {
                            // Point 3.1 : iPhone lecture seule, sinon scope
                            // monitor:read ; publish VM traité ci-dessus (monitor:write).
                            if principal.kind == "iphone" {
                                send_error(&mut sink, &iphone_monitor_error(&principal), Some(&env)).await;
                            } else if env.typ == "monitor.pc_snapshot" {
                                match principal.require("monitor:read") {
                                    Ok(()) => {
                                        state.monitor.lock().unwrap().last_push =
                                            Some(Instant::now());
                                        match monitor_snapshot(&state).await {
                                            Ok(snap) => {
                                                let mut resp = Envelope::new(
                                                    Kind::Response,
                                                    "monitor.pc_snapshot",
                                                    "monitor",
                                                    "eve-core",
                                                    snap,
                                                );
                                                resp.correlation_id = Some(env.id.clone());
                                                if !send_env(&mut sink, &resp).await { break; }
                                            }
                                            Err(e) => send_error(&mut sink, &e, Some(&env)).await,
                                        }
                                    }
                                    Err(e) => send_error(&mut sink, &e, Some(&env)).await,
                                }
                            } else if env.typ == crate::monitor_vm::SNAPSHOT_TYPE {
                                match principal.require("monitor:read") {
                                    Ok(()) => {
                                        let mut resp = Envelope::new(
                                            Kind::Response,
                                            crate::monitor_vm::SNAPSHOT_TYPE,
                                            crate::monitor_vm::CHANNEL,
                                            "eve-core",
                                            state.monitor_vm.view(),
                                        );
                                        resp.correlation_id = Some(env.id.clone());
                                        if !send_env(&mut sink, &resp).await { break; }
                                    }
                                    Err(e) => send_error(&mut sink, &e, Some(&env)).await,
                                }
                            } else {
                                let err = match reserved_stage(&env.typ) {
                                    Some(stage) => ApiError::not_implemented(stage),
                                    None => ApiError::new("validation_failed", "Type inconnu"),
                                };
                                send_error(&mut sink, &err, Some(&env)).await;
                            }
                            continue;
                        }
                        if env.typ.starts_with("agents.") && env.kind == Kind::Command {
                            match state.apply_agent_command(&principal, peer, &env.typ, &env.payload, &env.id) {
                                Ok(response) => {
                                    let mut resp = Envelope::new(
                                        Kind::Response,
                                        "agents.command_result",
                                        "agents",
                                        "eve-core",
                                        response,
                                    );
                                    resp.correlation_id = Some(env.id.clone());
                                    if !send_env(&mut sink, &resp).await { break; }
                                }
                                Err(e) => {
                                    log(&format!("refus WS {} client {} depuis {}: {}", env.typ, principal.client_id, peer.ip(), e.code));
                                    send_error(&mut sink, &e, Some(&env)).await;
                                }
                            }
                            continue;
                        }
                        if env.typ.starts_with("plans.") && env.kind == Kind::Command {
                            match state.apply_plan_command(&principal, peer, &env.typ, &env.payload, &env.id) {
                                Ok(response) => {
                                    let mut resp = Envelope::new(
                                        Kind::Response,
                                        "plans.command_result",
                                        "plans",
                                        "eve-core",
                                        response,
                                    );
                                    resp.correlation_id = Some(env.id.clone());
                                    if !send_env(&mut sink, &resp).await { break; }
                                }
                                Err(e) => {
                                    log(&format!("refus WS {} client {} depuis {}: {}", env.typ, principal.client_id, peer.ip(), e.code));
                                    send_error(&mut sink, &e, Some(&env)).await;
                                }
                            }
                            continue;
                        }
                        if env.typ.starts_with("chat.") && env.kind == Kind::Command {
                            match state.apply_chat_command(&principal, peer, &env.typ, &env.payload, &env.id) {
                                Ok(response) => {
                                    let mut resp = Envelope::new(
                                        Kind::Response,
                                        "chat.command_result",
                                        "chat",
                                        "eve-core",
                                        response,
                                    );
                                    resp.correlation_id = Some(env.id.clone());
                                    if !send_env(&mut sink, &resp).await { break; }
                                }
                                Err(e) => {
                                    log(&format!("refus WS {} client {} depuis {}: {}", env.typ, principal.client_id, peer.ip(), e.code));
                                    send_error(&mut sink, &e, Some(&env)).await;
                                }
                            }
                            continue;
                        }
                        if env.typ == "panel.result" && env.kind == Kind::Response {
                            // Résultat exécutant : agent-vm panel:execute seul.
                            match crate::panel::executor_gate(&principal) {
                                Ok(()) => {
                                    let correlation = env.correlation_id.clone().unwrap_or_default();
                                    let result = if env.payload.get("ok").and_then(|v| v.as_bool()) == Some(true) {
                                        Ok(env.payload.get("result").cloned().unwrap_or(Value::Null))
                                    } else {
                                        let err_value = env.payload.get("error").cloned().unwrap_or(Value::Null);
                                        Err(serde_json::from_value::<ApiError>(err_value)
                                            .unwrap_or_else(|_| ApiError::new("internal", "Erreur panneau agent illisible")))
                                    };
                                    if !state.panel.lock().unwrap().resolve(&correlation, result) {
                                        log(&format!("panel.result corrélation inconnue client {}", principal.client_id));
                                    }
                                }
                                Err(e) => {
                                    log(&format!("refus WS panel.result client {} depuis {}: {}", principal.client_id, peer.ip(), e.code));
                                    send_error(&mut sink, &e, Some(&env)).await;
                                }
                            }
                            continue;
                        }
                        if env.typ.starts_with("panel.") && env.kind == Kind::Command {
                            match state.panel_request(&principal, peer, &env.typ, &env.payload, &env.id).await {
                                Ok(response) => {
                                    let mut resp = Envelope::new(
                                        Kind::Response,
                                        "panel.command_result",
                                        crate::panel::CHANNEL,
                                        "eve-core",
                                        response,
                                    );
                                    resp.correlation_id = Some(env.id.clone());
                                    if !send_env(&mut sink, &resp).await { break; }
                                }
                                Err(e) => {
                                    log(&format!("refus WS {} client {} depuis {}: {}", env.typ, principal.client_id, peer.ip(), e.code));
                                    send_error(&mut sink, &e, Some(&env)).await;
                                }
                            }
                            continue;
                        }
                        if env.typ.starts_with("run.") && env.kind == Kind::Command {
                            match state.apply_run_command(&principal, peer, &env.typ, &env.payload, &env.id) {
                                Ok(response) => {
                                    let mut resp = Envelope::new(
                                        Kind::Response,
                                        "run.command_result",
                                        crate::run_executor::CHANNEL,
                                        "eve-core",
                                        response,
                                    );
                                    resp.correlation_id = Some(env.id.clone());
                                    if !send_env(&mut sink, &resp).await { break; }
                                }
                                Err(e) => {
                                    log(&format!("refus WS {} client {} depuis {}: {}", env.typ, principal.client_id, peer.ip(), e.code));
                                    send_error(&mut sink, &e, Some(&env)).await;
                                }
                            }
                            continue;
                        }
                        // Types réservés étapes 8-9 : refus typé, aucun branchement.
                        if env.typ.starts_with("pty.") && env.kind == Kind::Command {
                            match state
                                .apply_pty_command(
                                    &principal,
                                    peer,
                                    &env.typ,
                                    &env.payload,
                                    &env.id,
                                    Some((sub.id, pty_ctrl_tx.clone())),
                                )
                                .await
                            {
                                Ok(response) => {
                                    let mut resp = Envelope::new(
                                        Kind::Response,
                                        "pty.command_result",
                                        crate::pty::CHANNEL,
                                        "eve-core",
                                        response,
                                    );
                                    resp.correlation_id = Some(env.id.clone());
                                    if !send_env(&mut sink, &resp).await { break; }
                                }
                                Err(e) => {
                                    log(&format!("refus WS {} client {} depuis {}: {}", env.typ, principal.client_id, peer.ip(), e.code));
                                    send_error(&mut sink, &e, Some(&env)).await;
                                }
                            }
                            continue;
                        }
                        if matches!(
                            env.typ.as_str(),
                            "pty.opened" | "pty.output" | "pty.exited"
                                | "pty.error" | "pty.announce" | "pty.scrollback"
                        ) && env.kind == Kind::Event
                        {
                            match state.handle_pty_agent_event(&principal, &env) {
                                Ok(true) => {
                                    if pty_paused_since.is_none() {
                                        pty_paused_since = Some(Instant::now());
                                    }
                                }
                                Ok(false) => {}
                                Err(e) => {
                                    log(&format!("refus WS {} client {} depuis {}: {}", env.typ, principal.client_id, peer.ip(), e.code));
                                    send_error(&mut sink, &e, Some(&env)).await;
                                }
                            }
                            continue;
                        }
                        let err = match reserved_stage(&env.typ) {
                            Some(stage) => ApiError::not_implemented(stage),
                            None => ApiError::new("validation_failed", "Type inconnu"),
                        };
                        log(&format!("refus WS {} client {}: {}", env.typ, principal.client_id, err.code));
                        send_error(&mut sink, &err, Some(&env)).await;
                    }
                    Message::Ping(data) => {
                        let _ = sink.send(Message::Pong(data)).await;
                    }
                    Message::Close(_) => break,
                    _ => {
                        send_error(&mut sink, &ApiError::new("validation_failed", "Binaire non utilise : octets PTY en base64 dans enveloppe"), None).await;
                    }
                }
            }
        }
    }
    state.hub.unsubscribe(sub.id);
    if let Some(session) = panel_session {
        state.panel.lock().unwrap().unregister(session);
    }
    if let Some(gen) = pty_agent_session {
        state.pty.lock().unwrap().unregister_agent(gen);
    }
    // Controleur parti : sessions conservees pour rattachement,
    // agent notifie (timeout idle detache), aucun shell tue ici.
    // Garde temporaire interdite ici : elle vivrait pendant tout le
    // corps de boucle et publish_pty_events reverrouillerait le broker.
    let detached_sessions = state.pty.lock().unwrap().detach_connection(sub.id);
    for session_id in detached_sessions {
        state.publish_pty_events(vec![(
            "pty.controller_detached".into(),
            json!({
                "session_id": session_id, "reason": "disconnect",
                "shadow": true,
            }),
        )]);
    }
    if channels.iter().any(|c| c == "chat") {
        state
            .chat_presence
            .lock()
            .unwrap()
            .remove(&principal.client_id);
        state.hub.publish_coalesced_ephemeral(state.hub.event(
            "chat.presence_changed",
            "chat",
            json!({
                "client_id": principal.client_id, "client_kind": principal.kind,
                "author": crate::chat::author_for_kind(&principal.kind).unwrap_or("inconnu"),
                "online": false,
                "coalesce_key": format!("presence-{}", principal.client_id),
                "shadow": true,
            }),
        ));
    }
    if let Err(e) = state.hub.publish(state.hub.event(
        "sys.presence_changed",
        "sys",
        json!({
            "client_id": principal.client_id, "client_kind": principal.kind, "online": false,
            "since": crate::protocol::now_iso(),
        }),
    )) {
        log(&format!("publish sys.presence_changed échoué : {e}"));
    }
}

pub(super) async fn send_env<S>(
    sink: &mut futures_util::stream::SplitSink<
        tokio_tungstenite::WebSocketStream<Prefixed<S>>,
        Message,
    >,
    env: &Envelope,
) -> bool
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let text = serde_json::to_string(env).unwrap_or_default();
    sink.send(Message::Text(text.into())).await.is_ok()
}

pub(super) async fn send_error<S>(
    sink: &mut futures_util::stream::SplitSink<
        tokio_tungstenite::WebSocketStream<Prefixed<S>>,
        Message,
    >,
    err: &ApiError,
    cause: Option<&Envelope>,
) where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut env = Envelope::new(
        Kind::Error,
        "sys.error",
        "sys",
        "eve-core",
        serde_json::to_value(err).unwrap_or(Value::Null),
    );
    if let Some(c) = cause {
        env.correlation_id = Some(c.id.clone());
    }
    let _ = send_env(sink, &env).await;
}
