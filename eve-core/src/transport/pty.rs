//! PTY unifie : commandes broker, evenements agent et pont PC fichiers (etape 8).
use super::*;

impl AppState {
    /// Commande PTY etape 8 : dashboard controleur via WSS
    /// (open/input/resize), close/list/get aussi via API. Scopes
    /// pty:read/write dashboard, iPhone aucun acces, agent executant.
    pub async fn apply_pty_command(
        &self,
        principal: &Principal,
        peer: SocketAddr,
        typ: &str,
        payload: &Value,
        _command_id: &str,
        conn: Option<(u64, mpsc::Sender<Envelope>)>,
    ) -> Result<Value, ApiError> {
        let tls = self.cfg.tls_cert.is_some();
        let owner = principal.client_id.clone();
        let session_id = payload
            .get("session_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        match typ {
            "pty.open" => {
                crate::pty::write_gate(principal, peer, tls)?;
                let target = crate::pty::parse_target(payload)?;
                if target == "pc" && !pty_pc_bridge_fresh(&self.cfg.data_dir) {
                    return Err(ApiError::new(
                        "pty_pc_bridge_offline",
                        "Pont session PC hors ligne (heartbeat absent) : PTY PC ConPTY indisponible, v5 et relay intacts",
                    )
                    .with_details(json!({ "stage": 8, "point": "8.2", "target": "pc" })));
                }
                let (cols, rows) = crate::pty::parse_dims(payload)?;
                let wanted = payload.get("session_id").and_then(|v| v.as_str());
                let (conn_id, controller_tx) = conn.ok_or_else(|| {
                    ApiError::new(
                        "validation_failed",
                        "pty.open via WSS uniquement (connexion controleur)",
                    )
                })?;
                // Rattachement + rejeu scrollback sous le meme verrou :
                // aucun chunk live ne peut passer avant le rejeu.
                let plan = {
                    let mut broker = self.pty.lock().unwrap();
                    match broker.begin_open_target(
                        &owner,
                        wanted,
                        &target,
                        cols,
                        rows,
                        conn_id,
                        controller_tx.clone(),
                    )? {
                        crate::pty::OpenPlan::Reattached { view, replay } => {
                            let chunks = replay.len();
                            for env in replay {
                                let _ = controller_tx.try_send(env);
                            }
                            let note = Envelope::new(
                                Kind::Command,
                                "pty.controller",
                                crate::pty::CHANNEL,
                                "eve-core",
                                json!({
                                    "session_id": view["session_id"],
                                    "attached": true,
                                }),
                            );
                            if target == "vm" {
                                let _ = broker.send_agent(note);
                            }
                            return Ok(json!({
                                "ok": true, "session": view, "reattached": true,
                                "replay_chunks": chunks, "shadow": true,
                            }));
                        }
                        plan => plan,
                    }
                };
                let crate::pty::OpenPlan::Forward {
                    session_id,
                    target,
                    env,
                    resp_rx,
                } = plan
                else {
                    unreachable!("rattachement deja retourne");
                };
                if let Err(e) = self.pty.lock().unwrap().send_executor(&target, *env) {
                    self.pty.lock().unwrap().cancel_open(&session_id, false);
                    return Err(e);
                }
                match tokio::time::timeout(Duration::from_secs(10), resp_rx).await {
                    Ok(Ok(result)) => result,
                    Ok(Err(_)) => Err(ApiError::new(
                        "pty_executor_offline",
                        "Executant PTY deconnecte pendant l'ouverture, relay conserve",
                    )),
                    Err(_) => {
                        // Session conservee en opening : rattacher le
                        // meme session_id, aucun second shell.
                        self.pty.lock().unwrap().cancel_open(&session_id, true);
                        Err(ApiError::new(
                            "pty_timeout",
                            "Executant PTY sans reponse pty.opened sous 10 s : rattacher le meme session_id",
                        )
                        .with_details(json!({ "session_id": session_id })))
                    }
                }
            }
            "pty.input" => {
                crate::pty::write_gate(principal, peer, tls)?;
                let (conn_id, _) = conn.ok_or_else(|| {
                    ApiError::new("validation_failed", "pty.input via WSS uniquement")
                })?;
                let data = crate::pty::decode_input(payload)?;
                self.pty
                    .lock()
                    .unwrap()
                    .input(&owner, conn_id, &session_id, &data)
            }
            "pty.resize" => {
                crate::pty::write_gate(principal, peer, tls)?;
                let (conn_id, _) = conn.ok_or_else(|| {
                    ApiError::new("validation_failed", "pty.resize via WSS uniquement")
                })?;
                let (cols, rows) = crate::pty::parse_dims(payload)?;
                self.pty
                    .lock()
                    .unwrap()
                    .resize(&owner, conn_id, &session_id, cols, rows)
            }
            "pty.close" => {
                crate::pty::write_gate(principal, peer, tls)?;
                self.pty.lock().unwrap().close(&owner, &session_id)
            }
            "pty.list" => {
                crate::pty::read_gate(principal)?;
                Ok(self.pty.lock().unwrap().list(&owner))
            }
            "pty.get" => {
                crate::pty::read_gate(principal)?;
                self.pty.lock().unwrap().get(&owner, &session_id)
            }
            _ => Err(ApiError::new(
                "validation_failed",
                "Type de commande PTY inconnu",
            )),
        }
    }

    /// Publie les evenements d'etat PTY (canal pty, journalises, sans
    /// contenu) ; detachement controleur notifie a l'agent (idle).
    pub fn publish_pty_events(&self, events: Vec<(String, Value)>) {
        for (typ, payload) in events {
            if typ == "pty.controller_detached" {
                if let Some(id) = payload.get("session_id").and_then(|v| v.as_str()) {
                    if self.pty.lock().unwrap().session_target(id).as_deref() == Some("pc") {
                        let event = self.hub.event(&typ, crate::pty::CHANNEL, payload);
                        if let Err(e) = self.hub.publish(event) {
                            log(&format!("publish {typ} echoue : {e}"));
                        }
                        continue;
                    }
                    let note = Envelope::new(
                        Kind::Command,
                        "pty.controller",
                        crate::pty::CHANNEL,
                        "eve-core",
                        json!({ "session_id": id, "attached": false }),
                    );
                    let _ = self.pty.lock().unwrap().send_agent(note);
                }
            }
            let event = self.hub.event(&typ, crate::pty::CHANNEL, payload);
            if let Err(e) = self.hub.publish(event) {
                log(&format!("publish {typ} echoue : {e}"));
            }
        }
    }

    /// Evenement agent PTY (opened/output/exited/error/announce/
    /// scrollback) : executant agent-vm pty:execute seul, sinon spoof.
    /// Retourne true si backpressure controleur : le transport met
    /// la lecture de cette connexion agent en pause (TCP) jusqu'au
    /// drainage ou detachement slow_consumer apres 2 s.
    pub fn handle_pty_agent_event(
        &self,
        principal: &Principal,
        env: &Envelope,
    ) -> Result<bool, ApiError> {
        crate::pty::executor_gate(principal)?;
        let mut backpressure = false;
        let events = {
            let mut broker = self.pty.lock().unwrap();
            match env.typ.as_str() {
                "pty.opened" => broker.on_opened(&env.payload),
                "pty.output" => {
                    let (events, bp) = broker.on_output(&env.payload);
                    backpressure = bp;
                    events
                }
                "pty.exited" => broker.on_exited(&env.payload),
                "pty.error" => broker.on_agent_error(&env.payload),
                "pty.announce" => broker.on_announce(&env.payload),
                "pty.scrollback" => broker.on_scrollback(&env.payload),
                _ => {
                    return Err(ApiError::new(
                        "validation_failed",
                        "Type evenement PTY agent inconnu",
                    ))
                }
            }
        };
        self.publish_pty_events(events);
        Ok(backpressure)
    }
}

/// Point 8.2 : pont session PC frais ? Heartbeat bridge.alive < 3 s
/// (meme regle que le pont lui-meme). Sans pont frais, pty.open
/// target=pc est refuse honnetement, aucun shell fantome.
pub(super) fn pty_pc_bridge_fresh(data_dir: &std::path::Path) -> bool {
    std::fs::metadata(data_dir.join("run-shadow/bridge.alive"))
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < Duration::from_secs(3))
}

pub(super) struct PtyPcKnown {
    pub(super) offset: u64,
    pub(super) seq: u64,
    pub(super) opened: bool,
}

/// Client Core du flux PTY PC : commandes broker -> requetes fichiers
/// atomiques pty-pc/requests/, sortie/etape pont -> broker
/// (on_opened/on_output/on_exited, memes evenements que l'agent VM).
/// Poll 20 ms seulement quand une session PC est connue, sinon 500 ms
/// en attente de commande. Aucun reseau, file shadow uniquement.
pub(super) async fn pty_pc_client_loop(state: Arc<AppState>) {
    let dir = state.cfg.data_dir.join("run-shadow");
    let requests_dir = dir.join("pty-pc/requests");
    let sessions_dir = dir.join("pty-pc/sessions");
    let output_dir = dir.join("pty-pc/output");
    for sub in [&requests_dir, &sessions_dir, &output_dir] {
        let _ = std::fs::create_dir_all(sub);
    }
    let (_gen, mut rx) = state.pty.lock().unwrap().register_pc_bridge();
    let mut known: HashMap<String, PtyPcKnown> = HashMap::new();
    let mut counter: u64 = 0;
    loop {
        // Commandes broker en attente (open/input/resize/close).
        loop {
            match rx.try_recv() {
                Ok(env) => {
                    let id = env.payload["session_id"].as_str().unwrap_or("").to_string();
                    if !crate::pty::valid_session_id(&id) {
                        continue;
                    }
                    let op = match env.typ.as_str() {
                        "pty.open" => "open",
                        "pty.input" => "input",
                        "pty.resize" => "resize",
                        "pty.close" => "close",
                        _ => continue,
                    };
                    let mut req = env.payload.clone();
                    req["op"] = json!(op);
                    counter += 1;
                    let millis = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0);
                    let name = format!("{millis:020}-{counter:010}-{id}.json");
                    let tmp = requests_dir.join(format!("{name}.tmp"));
                    if std::fs::write(&tmp, req.to_string()).is_ok() {
                        let _ = std::fs::rename(&tmp, requests_dir.join(&name));
                    }
                    if op == "open" {
                        known.entry(id).or_insert(PtyPcKnown {
                            offset: 0,
                            seq: 0,
                            opened: false,
                        });
                    }
                }
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => return,
            }
        }
        // Sortie + etat des sessions connues.
        let ids: Vec<String> = known.keys().cloned().collect();
        for id in ids {
            let st: Option<Value> =
                std::fs::read_to_string(sessions_dir.join(format!("{id}.json")))
                    .ok()
                    .and_then(|t| serde_json::from_str(&t).ok());
            // Sortie brute par offset (seek, jamais le fichier entier),
            // chunks bornes broker, un chunk par tick (20 ms).
            {
                use std::io::{Read, Seek, SeekFrom};
                let path = output_dir.join(format!("{id}.bin"));
                if let Ok(mut file) = std::fs::File::open(&path) {
                    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
                    let entry = known.get_mut(&id).unwrap();
                    if len < entry.offset {
                        entry.offset = 0; // tronque (flood borne/reouverture)
                    }
                    if len > entry.offset && file.seek(SeekFrom::Start(entry.offset)).is_ok() {
                        let mut buf = vec![0u8; crate::pty::MAX_OUTPUT_CHUNK];
                        if let Ok(n) = file.read(&mut buf) {
                            if n > 0 {
                                entry.seq += 1;
                                let payload = json!({
                                    "session_id": id, "pty_seq": entry.seq,
                                    "data_b64": crate::chat::base64_encode(&buf[..n]),
                                });
                                let (events, _backpressure) =
                                    state.pty.lock().unwrap().on_output(&payload);
                                state.publish_pty_events(events);
                                entry.offset += n as u64;
                            }
                        }
                    }
                }
            }
            let Some(st) = st else { continue };
            match st["state"].as_str().unwrap_or("") {
                "open" => {
                    let entry = known.get_mut(&id).unwrap();
                    if !entry.opened {
                        entry.opened = true;
                        let events = state.pty.lock().unwrap().on_opened(&json!({
                            "session_id": id, "pid": st["pid"],
                            "cols": st["cols"], "rows": st["rows"],
                        }));
                        state.publish_pty_events(events);
                    }
                }
                "exited" => {
                    known.remove(&id);
                    let events = state.pty.lock().unwrap().on_exited(&json!({
                        "session_id": id,
                        "exit_code": st["exit_code"],
                        "reason": st["exit_reason"],
                    }));
                    state.publish_pty_events(events);
                }
                _ => {}
            }
        }
        tokio::time::sleep(Duration::from_millis(if known.is_empty() {
            200
        } else {
            20
        }))
        .await;
    }
}
