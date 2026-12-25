//! Routes HTTP /api/v1 (une fonction, un job : le routage).
use super::*;

pub(super) async fn handle_http<S: AsyncWrite + Unpin>(
    state: &Arc<AppState>,
    stream: &mut S,
    head: &RequestHead,
    path: &str,
    peer: SocketAddr,
) {
    let cors = if is_cors_path(path) {
        cors_headers(
            head.headers.get("origin").map(|s| s.as_str()),
            &state.cfg.origins,
        )
    } else {
        String::new()
    };
    let token = bearer(head);
    let principal = match state.auth.authenticate_reason(token.as_deref(), None) {
        Ok(p) => p,
        Err((e, reason)) => {
            log(&format!(
                "refus HTTP {} depuis {}: {} ({})",
                path,
                peer.ip(),
                e.code,
                reason
            ));
            write_error_h(stream, &e, &cors).await;
            return;
        }
    };
    if head.method == "PUT" {
        // Panneau étape 6 : PUT /api/v1/panel/files/{key} ou
        // PUT /api/v1/files?path={key}, If-Match: base_sha256 (plan §5.3).
        let source_key = path
            .strip_prefix("/api/v1/plans/source-files/")
            .map(|k| k.to_string());
        let key = if let Some(k) = &source_key {
            k.clone()
        } else if let Some(k) = path.strip_prefix("/api/v1/panel/files/") {
            k.to_string()
        } else if path == "/api/v1/files" {
            query_param(&head.path, "path")
        } else {
            write_error_h(
                stream,
                &ApiError::new("not_found", "Endpoint inconnu"),
                &cors,
            )
            .await;
            return;
        };
        let body: Value = match serde_json::from_slice(&head.body) {
            Ok(v) => v,
            Err(_) => {
                write_error_h(
                    stream,
                    &ApiError::new("validation_failed", "Corps JSON illisible"),
                    &cors,
                )
                .await;
                return;
            }
        };
        let if_match = head
            .headers
            .get("if-match")
            .map(|v| v.trim().trim_matches('"').to_string());
        let base_body = body
            .get("base_sha256")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        if let (Some(a), Some(b)) = (&if_match, &base_body) {
            if a != b {
                write_error_h(
                    stream,
                    &ApiError::new("validation_failed", "If-Match et base_sha256 divergent"),
                    &cors,
                )
                .await;
                return;
            }
        }
        let payload = json!({
            "path_key": key,
            "content": body.get("content").cloned().unwrap_or(Value::Null),
            "base_sha256": if_match.or(base_body).unwrap_or_default(),
        });
        let command_id = body.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let put_result = if source_key.is_some() {
            // Point 4.2 : meme contrat CAS que le panneau, executant Core PC.
            match body.get("content").and_then(|v| v.as_str()) {
                Some(content) => state.plan_source_write(
                    &principal,
                    peer,
                    &key,
                    content,
                    payload["base_sha256"].as_str().unwrap_or(""),
                    command_id,
                ),
                None => Err(ApiError::new("validation_failed", "content requis (UTF-8)")),
            }
        } else {
            state
                .panel_request(&principal, peer, "panel.write", &payload, command_id)
                .await
        };
        match put_result {
            Ok(body) => write_json_h(stream, 200, &body, &cors).await,
            Err(e) => {
                log(&format!(
                    "refus HTTP PUT {} client {} depuis {}: {}",
                    path,
                    principal.client_id,
                    peer.ip(),
                    e.code
                ));
                write_error_h(stream, &e, &cors).await;
            }
        }
        return;
    }
    if head.method == "POST" {
        // Seule écriture API étape 2 : commandes registre, loopback authentifié
        // tant que le certificat Tailscale est absent (write_gate).
        let result: Result<Value, ApiError> = if path == "/api/v1/agents/commands" {
            let body: Value = match serde_json::from_slice(&head.body) {
                Ok(v) => v,
                Err(_) => {
                    write_error_h(
                        stream,
                        &ApiError::new("validation_failed", "Corps JSON illisible"),
                        &cors,
                    )
                    .await;
                    return;
                }
            };
            let typ = body.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let command_id = body.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let payload = body.get("payload").cloned().unwrap_or(json!({}));
            if typ.starts_with("monitor.") {
                // Commande monitor point 3.1 : lecture déguisée, scope
                // monitor:read, iPhone toujours refusé (lecture seule).
                if typ == crate::monitor_vm::PUBLISH_TYPE {
                    // Écriture VM : gate monitor:write + kind agent-vm (iPhone 403).
                    state.apply_monitor_vm_publish(&principal, peer, &payload)
                } else if principal.kind == "iphone" {
                    Err(iphone_monitor_error(&principal))
                } else if typ == "monitor.pc_snapshot" {
                    match principal.require("monitor:read") {
                        Ok(()) => monitor_snapshot(state).await,
                        Err(e) => Err(e),
                    }
                } else if typ == crate::monitor_vm::SNAPSHOT_TYPE {
                    match principal.require("monitor:read") {
                        Ok(()) => Ok(state.monitor_vm.view()),
                        Err(e) => Err(e),
                    }
                } else {
                    Err(match reserved_stage(typ) {
                        Some(stage) => ApiError::not_implemented(stage),
                        None => ApiError::new("validation_failed", "Type de commande inconnu"),
                    })
                }
            } else if !typ.starts_with("agents.") {
                Err(match reserved_stage(typ) {
                    Some(stage) => ApiError::not_implemented(stage),
                    None => ApiError::new("validation_failed", "Type de commande inconnu"),
                })
            } else {
                state.apply_agent_command(&principal, peer, typ, &payload, command_id)
            }
        } else if path == "/api/v1/plans/commands" || path == "/api/v1/plans/import" {
            // Plans étape 4 : écriture agent-vm plans:write uniquement.
            let body: Value = match serde_json::from_slice(&head.body) {
                Ok(v) => v,
                Err(_) => {
                    write_error_h(
                        stream,
                        &ApiError::new("validation_failed", "Corps JSON illisible"),
                        &cors,
                    )
                    .await;
                    return;
                }
            };
            if path == "/api/v1/plans/import" {
                let command_id = body.get("id").and_then(|v| v.as_str()).unwrap_or("");
                state.apply_plan_import(&principal, peer, &body, command_id)
            } else {
                let typ = body.get("type").and_then(|v| v.as_str()).unwrap_or("");
                let command_id = body.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let payload = body.get("payload").cloned().unwrap_or(json!({}));
                if typ.starts_with("plans.") {
                    state.apply_plan_command(&principal, peer, typ, &payload, command_id)
                } else {
                    Err(ApiError::new(
                        "validation_failed",
                        "Type de commande inconnu",
                    ))
                }
            }
        } else if path == "/api/v1/chat/commands" || path == "/api/v1/chat/attachments" {
            // Chat shadow : chat:write dashboard/iphone (mathieux)
            // ou agent-vm (eve), gate dans apply/upload.
            let body: Value = match serde_json::from_slice(&head.body) {
                Ok(v) => v,
                Err(_) => {
                    write_error_h(
                        stream,
                        &ApiError::new("validation_failed", "Corps JSON illisible"),
                        &cors,
                    )
                    .await;
                    return;
                }
            };
            if path == "/api/v1/chat/attachments" {
                state.upload_chat_attachment(&principal, peer, &body)
            } else {
                let typ = body.get("type").and_then(|v| v.as_str()).unwrap_or("");
                let command_id = body.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let payload = body.get("payload").cloned().unwrap_or(json!({}));
                if typ.starts_with("chat.") {
                    state.apply_chat_command(&principal, peer, typ, &payload, command_id)
                } else {
                    Err(ApiError::new(
                        "validation_failed",
                        "Type de commande inconnu",
                    ))
                }
            }
        } else if path == "/api/v1/panel/commands" {
            // Panneau étape 6 : même commande que le WSS panel.*.
            let body: Value = match serde_json::from_slice(&head.body) {
                Ok(v) => v,
                Err(_) => {
                    write_error_h(
                        stream,
                        &ApiError::new("validation_failed", "Corps JSON illisible"),
                        &cors,
                    )
                    .await;
                    return;
                }
            };
            let typ = body.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let command_id = body.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let payload = body.get("payload").cloned().unwrap_or(json!({}));
            state
                .panel_request(&principal, peer, typ, &payload, command_id)
                .await
        } else if path == "/api/v1/run/commands" {
            // Eve Run shadow étape 7 : même commande que le WSS run.*.
            let body: Value = match serde_json::from_slice(&head.body) {
                Ok(v) => v,
                Err(_) => {
                    write_error_h(
                        stream,
                        &ApiError::new("validation_failed", "Corps JSON illisible"),
                        &cors,
                    )
                    .await;
                    return;
                }
            };
            let typ = body.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let command_id = body.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let payload = body.get("payload").cloned().unwrap_or(json!({}));
            if typ.starts_with("run.") {
                state.apply_run_command(&principal, peer, typ, &payload, command_id)
            } else {
                Err(ApiError::new(
                    "validation_failed",
                    "Type de commande inconnu",
                ))
            }
        } else if path == "/api/v1/pty/commands" {
            // PTY etape 8 : close/list/get via API, open/input/resize
            // WSS uniquement (connexion controleur).
            let body: Value = match serde_json::from_slice(&head.body) {
                Ok(v) => v,
                Err(_) => {
                    write_error_h(
                        stream,
                        &ApiError::new("validation_failed", "Corps JSON illisible"),
                        &cors,
                    )
                    .await;
                    return;
                }
            };
            let typ = body.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let command_id = body.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let payload = body.get("payload").cloned().unwrap_or(json!({}));
            if typ.starts_with("pty.") {
                state
                    .apply_pty_command(&principal, peer, typ, &payload, command_id, None)
                    .await
            } else {
                Err(ApiError::new(
                    "validation_failed",
                    "Type de commande inconnu",
                ))
            }
        } else if path == "/api/monitor/vm" || path == "/api/v1/monitor/vm" {
            // Publish VM en HTTP : même gate monitor:write + kind agent-vm
            // que le WS (iPhone lecture seule = 403).
            let body: Value = match serde_json::from_slice(&head.body) {
                Ok(v) => v,
                Err(_) => {
                    write_error_h(
                        stream,
                        &ApiError::new("validation_failed", "Corps JSON illisible"),
                        &cors,
                    )
                    .await;
                    return;
                }
            };
            let payload = body.get("payload").cloned().unwrap_or(body);
            state.apply_monitor_vm_publish(&principal, peer, &payload)
        } else {
            Err(ApiError::new("not_found", "Endpoint inconnu"))
        };
        match result {
            Ok(body) => write_json_h(stream, 200, &body, &cors).await,
            Err(e) => {
                log(&format!(
                    "refus HTTP POST {} client {} depuis {}: {}",
                    path,
                    principal.client_id,
                    peer.ip(),
                    e.code
                ));
                write_error_h(stream, &e, &cors).await;
            }
        }
        return;
    }
    if head.method != "GET" {
        write_error(
            stream,
            &ApiError::new("not_implemented", "Méthode non branchée")
                .with_details(json!({"stage": 2})),
        )
        .await;
        return;
    }
    if path == "/api/v1/pty" || path.starts_with("/api/v1/pty/") {
        // PTY etape 8 : liste/detail/scrollback, dashboard pty:read,
        // iPhone aucun acces (read_gate), proprietaire uniquement.
        let result = {
            let broker = state.pty.lock().unwrap();
            if path == "/api/v1/pty" {
                crate::pty::read_gate(&principal).map(|_| {
                    let mut body = broker.list(&principal.client_id);
                    body["pc_bridge_online"] = json!(pty_pc_bridge_fresh(&state.cfg.data_dir));
                    body
                })
            } else {
                let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
                if parts.len() == 4 {
                    crate::pty::read_gate(&principal)
                        .and_then(|_| broker.get(&principal.client_id, parts[3]))
                } else if parts.len() == 5 && parts[4] == "scrollback" {
                    crate::pty::read_gate(&principal)
                        .and_then(|_| broker.scrollback(&principal.client_id, parts[3]))
                } else {
                    Err(ApiError::new("not_found", "Endpoint inconnu"))
                }
            }
        };
        match result {
            Ok(body) => write_json_h(stream, 200, &body, &cors).await,
            Err(e) => write_error_h(stream, &e, &cors).await,
        }
        return;
    }
    if path == "/api/v1/run" || path.starts_with("/api/v1/run/") {
        // Eve Run shadow étape 7 : GET liste / détail / sortie paginée.
        let result = {
            let run = state.run.lock().unwrap();
            if path == "/api/v1/run" {
                let limit: usize = query_param(&head.path, "limit")
                    .parse()
                    .unwrap_or(50)
                    .min(200);
                run.list(&principal, &query_param(&head.path, "status"), limit)
            } else {
                let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
                if parts.len() == 4 {
                    run.get(&principal, parts[3])
                } else if parts.len() == 5 && parts[4] == "output" {
                    let offset: usize = query_param(&head.path, "offset").parse().unwrap_or(0);
                    let limit: usize = query_param(&head.path, "limit").parse().unwrap_or(65536);
                    run.output(&principal, parts[3], offset, limit)
                } else {
                    Err(ApiError::new("not_found", "Endpoint inconnu"))
                }
            }
        };
        match result {
            Ok(body) => write_json_h(stream, 200, &body, &cors).await,
            Err(e) => write_error_h(stream, &e, &cors).await,
        }
        return;
    }
    if path == "/api/v1/plans/source-files" || path.starts_with("/api/v1/plans/source-files/") {
        // Point 4.2 : liste/lecture des fichiers source declares.
        let result = if path == "/api/v1/plans/source-files" {
            state.plan_source_list(&principal, peer)
        } else {
            let key = path
                .strip_prefix("/api/v1/plans/source-files/")
                .unwrap_or("");
            state.plan_source_read(&principal, peer, key)
        };
        match result {
            Ok(body) => write_json_h(stream, 200, &body, &cors).await,
            Err(e) => write_error_h(stream, &e, &cors).await,
        }
        return;
    }
    if path == "/api/v1/panel/files"
        || path.starts_with("/api/v1/panel/files/")
        || path == "/api/v1/files"
    {
        // Panneau étape 6 : GET liste / lecture un fichier (agent-vm lit).
        let (typ, payload) = if path == "/api/v1/panel/files" {
            ("panel.list", json!({}))
        } else {
            let key = if let Some(k) = path.strip_prefix("/api/v1/panel/files/") {
                k.to_string()
            } else {
                query_param(&head.path, "path")
            };
            ("panel.read", json!({ "path_key": key }))
        };
        match state
            .panel_request(&principal, peer, typ, &payload, "")
            .await
        {
            Ok(body) => write_json_h(stream, 200, &body, &cors).await,
            Err(e) => write_error_h(stream, &e, &cors).await,
        }
        return;
    }
    if path.starts_with("/api/v1/chat/") {
        // Chat shadow étape 5, scope chat:read (iPhone lecture OK) :
        // GET /api/v1/chat/channels
        // GET /api/v1/chat/{channel}/messages?limit&cursor&before_id
        // GET /api/v1/chat/attachments/{file_id}[/meta]
        if let Err(e) = principal.require("chat:read") {
            write_error_h(stream, &e, &cors).await;
            return;
        }
        let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
        if path == "/api/v1/chat/channels" {
            let mut body = state.chat.read().unwrap().channels();
            body["seq_head"] = json!(state.hub.head_seq());
            write_json_h(stream, 200, &body, &cors).await;
            return;
        }
        if parts.len() == 5 && parts[2] == "chat" && parts[4] == "messages" {
            let limit: usize = query_param(&head.path, "limit")
                .parse()
                .unwrap_or(100)
                .min(500);
            let result = state.chat.read().unwrap().list(
                parts[3],
                &query_param(&head.path, "cursor"),
                &query_param(&head.path, "before_id"),
                limit,
            );
            match result {
                Ok(mut body) => {
                    body["seq_head"] = json!(state.hub.head_seq());
                    write_json_h(stream, 200, &body, &cors).await;
                }
                Err(e) => write_error_h(stream, &e, &cors).await,
            }
            return;
        }
        if parts.len() >= 5 && parts[2] == "chat" && parts[3] == "attachments" {
            match state.chat_attachment(parts[4]) {
                Ok((meta, bytes)) => {
                    if parts.get(5).copied() == Some("meta") {
                        write_json_h(
                            stream,
                            200,
                            &json!({"ok": true, "attachment": meta, "shadow": true}),
                            &cors,
                        )
                        .await;
                    } else {
                        write_bytes_h(stream, &meta.content_type, &meta.filename, &bytes, &cors)
                            .await;
                    }
                }
                Err(e) => write_error_h(stream, &e, &cors).await,
            }
            return;
        }
        write_error(stream, &ApiError::new("not_found", "Endpoint inconnu")).await;
        return;
    }
    if path.starts_with("/api/v1/plans/") && path.ends_with("/export.md") {
        // Export markdown lisible (étape 4), scope plans:read.
        let id = path
            .trim_start_matches("/api/v1/plans/")
            .trim_end_matches("/export.md");
        let exported = state.plans.read().unwrap().export_markdown(id);
        match principal.require("plans:read") {
            Ok(()) => match exported {
                Some(md) => write_text(stream, 200, "text/markdown; charset=utf-8", &md).await,
                None => write_error(stream, &ApiError::new("not_found", "Plan inconnu")).await,
            },
            Err(e) => write_error_h(stream, &e, &cors).await,
        }
        return;
    }
    if matches!(path, "/api/monitor/pc" | "/api/v1/monitor/pc") {
        // Snapshot PC frais point 3.1, scope monitor:read (iPhone lecture OK).
        let result = match principal.require("monitor:read") {
            Ok(()) => monitor_snapshot(state).await,
            Err(e) => Err(e),
        };
        match result {
            Ok(body) => write_json(stream, 200, &body).await,
            Err(e) => {
                log(&format!(
                    "refus HTTP {} client {}: {}",
                    path, principal.client_id, e.code
                ));
                write_error(stream, &e).await;
            }
        }
        return;
    }
    let result: Result<Value, ApiError> = {
        let registry = state.registry.read().unwrap();
        match path {
        "/api/v1/health" => Ok(state.health_value()),
        "/api/monitor/vm" | "/api/v1/monitor/vm" => principal
            .require("monitor:read")
            .map(|_| state.monitor_vm.view()),
        "/api/v1/shadow/overview" => principal.require("agents:read").and_then(|_| {
            let snap = state.snapshot_value()?;
            Ok(json!({
                "source": "v5-shadow",
                "generated_at": snap["generated_at"],
                "counters": snap["counters"],
                "seq_head": state.hub.head_seq(),
                "tls": state.cfg.tls_mode(),
            }))
        }),
        "/api/v1/shadow/agents" => principal.require("agents:read").and_then(|_| {
            let snap = state.snapshot_value()?;
            Ok(json!({ "source": "v5-shadow", "generated_at": snap["generated_at"], "agents": snap["agents"] }))
        }),
        "/api/v1/shadow/snapshot" => principal.require("agents:read").and_then(|_| {
            let mut snap = state.snapshot_value()?;
            snap["seq_head"] = json!(state.hub.head_seq());
            Ok(snap)
        }),
        "/api/v1/agents" => principal.require("agents:read").map(|_| {
            let status = query_param(&head.path, "status");
            let project = query_param(&head.path, "project_id");
            let repo = query_param(&head.path, "repo_id");
            let limit: usize = query_param(&head.path, "limit").parse().unwrap_or(200).min(500);
            let cursor: i64 = query_param(&head.path, "cursor").parse().unwrap_or(-1);
            let mut cards: Vec<Value> = registry
                .cards()
                .into_iter()
                .filter(|c| c["agent_id"].as_i64().unwrap_or(0) > cursor)
                .filter(|c| status.is_empty() || c["status"] == status)
                .filter(|c| project.is_empty() || c["project_id"] == project)
                .filter(|c| repo.is_empty() || c["repo_id"] == repo)
                .collect();
            let next_cursor = if cards.len() > limit {
                cards.truncate(limit);
                cards.last().and_then(|c| c["agent_id"].as_i64())
            } else {
                None
            };
            json!({"source": "eve-core-registry", "agents": cards, "next_cursor": next_cursor, "seq_head": state.hub.head_seq()})
        }),
        "/api/v1/plans" => principal.require("plans:read").map(|_| {
            let limit: usize = query_param(&head.path, "limit").parse().unwrap_or(200).min(500);
            let mut body = state.plans.read().unwrap().list(
                &query_param(&head.path, "project_id"),
                &query_param(&head.path, "status"),
                &query_param(&head.path, "q"),
                &query_param(&head.path, "cursor"),
                limit,
            );
            body["seq_head"] = json!(state.hub.head_seq());
            body
        }),
        "/api/v1/registry/export-v5" => principal
            .require("agents:read")
            .map(|_| registry.export_v5()),
        "/api/v1/registry/snapshot" => principal
            .require("agents:read")
            .map(|_| registry.snapshot()),
        _ => {
            // /api/v1/agents/{id}[/history|/memory|/memory/export]
            // /api/v1/projects/{id}/agents
            let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
            let routed = (|| -> Option<Result<Value, ApiError>> {
                if parts.len() >= 4 && parts[0] == "api" && parts[2] == "agents" {
                    let id: i64 = parts[3].parse().ok()?;
                    return Some(principal.require("agents:read").and_then(|_| {
                        match parts.get(4).copied() {
                            None => registry
                                .card(id)
                                .ok_or_else(|| ApiError::new("not_found", "Agent inconnu")),
                            Some("history") => Ok(registry.history(
                                id,
                                &query_param(&head.path, "project_id"),
                                &query_param(&head.path, "repo_id"),
                            )),
                            Some("memory") if parts.get(5).copied() == Some("export") => registry
                                .memory_export(id)
                                .ok_or_else(|| ApiError::new("not_found", "Agent inconnu")),
                            Some("memory") => registry
                                .memory_value(id)
                                .ok_or_else(|| ApiError::new("not_found", "Agent inconnu")),
                            _ => Err(ApiError::new("not_found", "Endpoint inconnu")),
                        }
                    }));
                }
                if parts.len() == 4 && parts[0] == "api" && parts[2] == "plans" {
                    return Some(principal.require("plans:read").and_then(|_| {
                        state.plans.read().unwrap().tree(parts[3])
                            .ok_or_else(|| ApiError::new("not_found", "Plan inconnu"))
                    }));
                }
                if parts.len() == 5 && parts[0] == "api" && parts[2] == "projects" && parts[4] == "plan" {
                    return Some(principal.require("plans:read").map(|_| {
                        let mut body = state.plans.read().unwrap().project_plans(parts[3]);
                        body["seq_head"] = json!(state.hub.head_seq());
                        body
                    }));
                }
                if parts.len() == 5 && parts[0] == "api" && parts[2] == "projects" && parts[4] == "agents" {
                    return Some(
                        principal
                            .require("agents:read")
                            .map(|_| registry.project_agents(parts[3])),
                    );
                }
                None
            })();
            routed.unwrap_or_else(|| Err(ApiError::new("not_found", "Endpoint inconnu")))
        }
        }
    };
    match result {
        Ok(body) => write_json(stream, 200, &body).await,
        Err(e) => {
            log(&format!(
                "refus HTTP {} client {}: {}",
                path, principal.client_id, e.code
            ));
            write_error(stream, &e).await;
        }
    }
}
