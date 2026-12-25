//! Boucle de connexion WebSocket : lecture, relais, presence.

use super::*;

pub(crate) async fn handle_conn(stream: TcpStream, addr: SocketAddr, shared: Arc<Shared>) {
    let role_slot: Arc<Mutex<Option<Role>>> = Arc::new(Mutex::new(None));
    let slot = role_slot.clone();
    let expected_token = shared.token.clone();

    let ws = tokio_tungstenite::accept_hdr_async(
        stream,
        move |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
            let authorization = req
                .headers()
                .get("authorization")
                .and_then(|v| v.to_str().ok());
            let role = authorize_handshake(req.uri().query(), authorization, &expected_token);
            if role.is_none() {
                let mut err = ErrorResponse::new(Some("unauthorized".to_string()));
                *err.status_mut() = StatusCode::FORBIDDEN;
                return Err(err);
            }
            *slot.lock().unwrap() = role;
            Ok(resp)
        },
    )
    .await;

    let ws = match ws {
        Ok(ws) => ws,
        Err(e) => {
            eprintln!("[eve-chat-server] handshake refusé ({addr}) : {e}");
            return;
        }
    };
    let role = match *role_slot.lock().unwrap() {
        Some(r) => r,
        None => return,
    };
    let conn_id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let role_name = match role {
        Role::Client => "client",
        Role::Bridge => "bridge",
    };
    println!("[eve-chat-server] connexion {role_name} #{conn_id} depuis {addr}");

    let (mut write, mut read) = ws.split();
    let mut rx = shared.tx.subscribe();

    // Présence : compter cette connexion puis diffuser.
    {
        let mut p = shared.presence.lock().unwrap();
        match role {
            Role::Client => p.0 += 1,
            Role::Bridge => p.1 += 1,
        }
    }

    // Historique (100 derniers) puis présence courante.
    let history_env = {
        let hist = shared.history.lock().unwrap();
        let start = hist.len().saturating_sub(HISTORY_SEND);
        Envelope::History {
            messages: hist[start..].to_vec(),
        }
    };
    if let Ok(json) = serde_json::to_string(&history_env) {
        let _ = write.send(Message::Text(json.into())).await;
    }
    broadcast_presence(&shared);

    // Tâche d'écriture : relaie la diffusion interne vers ce pair.
    let write_task = tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(fan) => {
                    if !fanout_visible(&fan, conn_id, role) {
                        continue; // echo emetteur, ou cible role/connexion autre
                    }
                    if write.send(Message::Text(fan.json.into())).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    // Boucle de lecture.
    while let Some(frame) = read.next().await {
        let frame = match frame {
            Ok(f) => f,
            Err(_) => break,
        };
        let text = match frame {
            Message::Text(t) => t.to_string(),
            Message::Ping(_) | Message::Pong(_) => continue,
            Message::Close(_) => break,
            _ => continue,
        };
        let env: Envelope = match serde_json::from_str(&text) {
            Ok(e) => e,
            Err(_) => {
                // Trame trop grosse illisible en enveloppe : refus
                // explicite si l'id (eve_file_write / eve_command /
                // eve_command_result) est extractible, sinon drop
                // journalise sans contenu.
                if text.len() > EVE_FILE_WRITE_MAX_FRAME {
                    if role == Role::Client {
                        if let Some(id) = extract_eve_file_write_id(&text) {
                            eprintln!(
                                "[eve-chat-server] eve_file_write trop grosse refusee (connexion #{conn_id}, {} octets)",
                                text.len()
                            );
                            let _ = shared.tx.send(eve_file_write_error_fanout(
                                conn_id,
                                &id,
                                "trame trop grosse",
                            ));
                            continue;
                        }
                        if let Some(id) = extract_eve_command_id(&text) {
                            eprintln!(
                                "[eve-chat-server] eve_command trop grosse refusee (connexion #{conn_id}, {} octets)",
                                text.len()
                            );
                            let _ = shared.tx.send(eve_command_error_fanout(
                                conn_id,
                                &id,
                                "trame trop grosse",
                            ));
                            continue;
                        }
                    }
                    if role == Role::Bridge {
                        if let Some(id) = extract_eve_command_result_id(&text) {
                            eprintln!(
                                "[eve-chat-server] eve_command_result trop gros non relaye (connexion #{conn_id}, {} octets)",
                                text.len()
                            );
                            let tracked = {
                                let mut pending = shared.pending_commands.lock().unwrap();
                                pending.remove(&id)
                            };
                            if let Some(tracked) = tracked {
                                let _ = shared.tx.send(eve_command_error_fanout(
                                    tracked.conn,
                                    &id,
                                    "resultat trop gros",
                                ));
                            }
                            continue;
                        }
                    }
                    eprintln!(
                        "[eve-chat-server] trame trop grosse illisible droppee (connexion #{conn_id}, {} octets)",
                        text.len()
                    );
                }
                continue;
            }
        };
        match env {
            Envelope::Msg(body) => {
                // L'expéditeur est déterminé par le rôle, pas par le payload.
                let mut msg: Msg = body.into();
                msg.from = role
                    .sender_name(&shared.user_name, &shared.agent_name)
                    .to_string();
                if uuid::Uuid::parse_str(&msg.id).is_err() {
                    msg.id = uuid::Uuid::new_v4().to_string();
                }
                if chrono::DateTime::parse_from_rfc3339(&msg.ts).is_err() {
                    msg.ts = chrono::Local::now().to_rfc3339();
                }
                if msg.text.trim().is_empty() {
                    continue;
                }
                append_to_log(&msg);
                {
                    let mut hist = shared.history.lock().unwrap();
                    hist.push(msg.clone());
                    let excess = hist.len().saturating_sub(HISTORY_KEEP);
                    if excess > 0 {
                        hist.drain(..excess);
                    }
                }
                let out = Envelope::Msg(msg.into());
                if let Ok(json) = serde_json::to_string(&out) {
                    let _ = shared.tx.send(Fanout {
                        sender: conn_id,
                        target: FanoutTarget::All,
                        json,
                    });
                }
            }
            Envelope::Status { snapshot } => {
                // Seul le bridge (Eve) publie l'état ; jamais rediffusé au chat.
                if role == Role::Bridge {
                    persist_status(&snapshot);
                }
            }
            Envelope::EveSystem { system } => {
                // F1 : seul le bridge publie le systeme VM ; jamais rediffuse au chat.
                if role == Role::Bridge {
                    if eve_system_valide(&system) {
                        persist_eve_system(&system);
                    } else {
                        eprintln!("[eve-chat-server] eve_system rejete (garde : objet, schema 1, <= 64 Kio)");
                    }
                }
            }
            Envelope::EveInfo { info } => {
                // F3a : seul le bridge publie les infos Eve ; persiste
                // dans eve-info.json, jamais rediffuse au chat. Garde
                // eve_info_valide (objet, schema 1, <= 4 Mio serialise) ;
                // rejet ignore, journalise sans contenu.
                if eve_info_persist_allowed(role, &info) {
                    persist_eve_info(&info);
                } else {
                    eprintln!(
                        "[eve-chat-server] eve_info rejete (connexion #{conn_id}, role {role_name})"
                    );
                }
            }
            Envelope::EveFileWrite { id, .. } => {
                // F3a : demande d'ecriture de l'app (role client) relayee
                // aux bridges seuls. Le contenu n'est jamais journalise.
                // L'emettrice est suivie par id pour cibler le resultat.
                // Tout refus (trame trop grosse, plafond pending, id
                // deja en attente) est explicite : resultat error a la
                // seule connexion emettrice, jamais de drop silencieux.
                let action = {
                    let mut pending = shared.pending_writes.lock().unwrap();
                    eve_file_write_action(role, text.len(), &id, conn_id, &mut pending)
                };
                match action {
                    EveFileWriteAction::Relay => {
                        let _ = shared.tx.send(Fanout {
                            sender: conn_id,
                            target: FanoutTarget::Role(Role::Bridge),
                            json: text.clone(),
                        });
                    }
                    EveFileWriteAction::Error(fan) => {
                        eprintln!(
                            "[eve-chat-server] eve_file_write refusee (connexion #{conn_id}, {} octets)",
                            text.len()
                        );
                        let _ = shared.tx.send(fan);
                    }
                    EveFileWriteAction::Ignore => {}
                }
            }
            Envelope::EveFileWriteResult { id, status, .. } => {
                // F3a : resultat du bridge relaye a la seule connexion
                // emettrice suivie par id ; id inconnu = aucun relais.
                // "pending" est relaye sans consommer le suivi.
                // Borne symetrique : un resultat > 4 Mio n'est pas
                // relaye tel quel (log sans contenu, erreur synthetique
                // a l'emettrice suivie).
                let action = {
                    let mut pending = shared.pending_writes.lock().unwrap();
                    eve_file_write_result_action(
                        role,
                        text.len(),
                        &id,
                        &status,
                        conn_id,
                        &mut pending,
                    )
                };
                match action {
                    EveFileWriteResultAction::Relay(target) => {
                        let _ = shared.tx.send(Fanout {
                            sender: conn_id,
                            target,
                            json: text.clone(),
                        });
                    }
                    EveFileWriteResultAction::Oversize(error_fan) => {
                        eprintln!(
                            "[eve-chat-server] eve_file_write_result trop gros non relaye (connexion #{conn_id}, {} octets)",
                            text.len()
                        );
                        if let Some(fan) = error_fan {
                            let _ = shared.tx.send(fan);
                        }
                    }
                    EveFileWriteResultAction::Ignore => {}
                }
            }
            Envelope::EveCommand { id, cmd } => {
                // F3b : commande de l'app (role client) relayee aux
                // bridges seuls. Ni la cmd ni les sorties ne sont
                // journalisees. L'emettrice est suivie par id pour
                // cibler le resultat et retrouver la cmd a
                // l'historisation. Tout refus (trame trop grosse,
                // plafond pending, id deja en attente) est explicite :
                // resultat synthetique a la seule connexion emettrice.
                let action = {
                    let mut pending = shared.pending_commands.lock().unwrap();
                    eve_command_action(role, text.len(), &id, &cmd, conn_id, &mut pending)
                };
                match action {
                    EveCommandAction::Relay => {
                        let _ = shared.tx.send(Fanout {
                            sender: conn_id,
                            target: FanoutTarget::Role(Role::Bridge),
                            json: text.clone(),
                        });
                    }
                    EveCommandAction::Error(fan) => {
                        eprintln!(
                            "[eve-chat-server] eve_command refusee (connexion #{conn_id}, {} octets)",
                            text.len()
                        );
                        let _ = shared.tx.send(fan);
                    }
                    EveCommandAction::Ignore => {}
                }
            }
            Envelope::EveCommandCancel { id } => {
                // Annulation de l'app (role client) relayee aux bridges
                // seuls si l'id est en attente ; sinon no-op silencieux.
                // Meme connexion ou reconnexion : le suivi est rebind
                // sur cette connexion, pending conserve, le resultat
                // arrete sert d'accuse, relaye ici et historise.
                let action = {
                    let mut pending = shared.pending_commands.lock().unwrap();
                    eve_command_cancel_action(role, text.len(), &id, conn_id, &mut pending)
                };
                if matches!(action, EveCommandCancelAction::Relay) {
                    let _ = shared.tx.send(Fanout {
                        sender: conn_id,
                        target: FanoutTarget::Role(Role::Bridge),
                        json: text.clone(),
                    });
                }
            }
            Envelope::EveCommandResult {
                id,
                exit,
                stdout,
                stderr,
                duration_ms,
                truncated,
                error,
            } => {
                // F3b : resultat du bridge relaye a la seule connexion
                // emettrice suivie par id ; id inconnu = aucun relais
                // ni historisation. Borne symetrique : un resultat
                // > 4 Mio n'est pas relaye tel quel (log sans contenu,
                // erreur synthetique a l'emettrice suivie). Un
                // resultat relaye est historise (20 dernieres lignes,
                // reecriture atomique) avec la cmd suivie.
                let action = {
                    let mut pending = shared.pending_commands.lock().unwrap();
                    eve_command_result_action(role, text.len(), &id, conn_id, &mut pending)
                };
                match action {
                    EveCommandResultAction::Relay(target, cmd) => {
                        let line = eve_command_history_line(
                            &id,
                            &chrono::Local::now().to_rfc3339(),
                            &cmd,
                            exit,
                            duration_ms,
                            truncated,
                            &stdout,
                            &stderr,
                            error.as_deref(),
                        );
                        {
                            let _guard = shared.commands_history.lock().unwrap();
                            persist_eve_command_history(&line);
                        }
                        let _ = shared.tx.send(Fanout {
                            sender: conn_id,
                            target,
                            json: text.clone(),
                        });
                    }
                    EveCommandResultAction::Oversize(error_fan) => {
                        eprintln!(
                            "[eve-chat-server] eve_command_result trop gros non relaye (connexion #{conn_id}, {} octets)",
                            text.len()
                        );
                        if let Some(fan) = error_fan {
                            let _ = shared.tx.send(fan);
                        }
                    }
                    EveCommandResultAction::Ignore => {}
                }
            }
            Envelope::Typing { .. } => {
                let out = Envelope::Typing {
                    from: role
                        .sender_name(&shared.user_name, &shared.agent_name)
                        .to_string(),
                };
                if let Ok(json) = serde_json::to_string(&out) {
                    let _ = shared.tx.send(Fanout {
                        sender: conn_id,
                        target: FanoutTarget::All,
                        json,
                    });
                }
            }
            _ => {}
        }
    }

    // Déconnexion.
    {
        let mut p = shared.presence.lock().unwrap();
        match role {
            Role::Client => p.0 = p.0.saturating_sub(1),
            Role::Bridge => p.1 = p.1.saturating_sub(1),
        }
    }
    {
        let mut pending = shared.pending_writes.lock().unwrap();
        pending.retain(|_, conn| *conn != conn_id);
    }
    // pending_commands n'est pas purge a la deconnexion (spec
    // amendee) : le plafond 128 borne la map, chaque resultat retire
    // son entree, et un cancel apres reconnexion rebind le suivi sur
    // la connexion vivante pour recevoir le resultat arrete.
    broadcast_presence(&shared);
    write_task.abort();
    println!("[eve-chat-server] déconnexion {role_name} #{conn_id} ({addr})");
}
