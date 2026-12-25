//! Panneau Eve : requetes unicast vers l'executant agent-vm (etape 6).
use super::*;

impl AppState {
    /// Relit la v5 (lecture seule), met à jour le cache, publie un delta coalescé si les compteurs changent.
    /// Panneau Eve étape 6 : Core orchestre/autorise, agent-vm exécute.
    /// Demande unicast WSS corrélée, timeout 15 s, événement
    /// panel.file_changed / panel.write_conflict sans contenu.
    pub async fn panel_request(
        &self,
        principal: &Principal,
        peer: SocketAddr,
        typ: &str,
        payload: &Value,
        command_id: &str,
    ) -> Result<Value, ApiError> {
        let write = typ == "panel.write";
        if !matches!(typ, "panel.list" | "panel.read" | "panel.write") {
            return Err(ApiError::new(
                "validation_failed",
                "Type de commande panneau inconnu",
            ));
        }
        crate::panel::requester_gate(principal, peer, self.cfg.tls_cert.is_some(), write)?;
        // Validation Core avant forwarding (l'agent revalide tout).
        if typ != "panel.list" {
            let raw = payload
                .get("path_key")
                .or_else(|| payload.get("path"))
                .and_then(|v| v.as_str())
                .ok_or_else(|| ApiError::new("validation_failed", "path_key requis"))?;
            crate::panel::ConfigKey::resolve(raw)?;
        }
        if write {
            let content = payload
                .get("content")
                .and_then(|v| v.as_str())
                .ok_or_else(|| ApiError::new("validation_failed", "content requis (UTF-8)"))?;
            let base = payload
                .get("base_sha256")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            crate::panel::validate_write(content, base)?;
            if let Some(previous) = self.panel.lock().unwrap().processed_get(command_id) {
                let mut replayed = previous;
                replayed["replayed"] = json!(true);
                replayed["result"]["replayed"] = json!(true);
                return Ok(replayed);
            }
        }
        let (request_id, tx, resp_rx) = self.panel.lock().unwrap().begin()?;
        let mut forwarded = payload.clone();
        forwarded["command_id"] = json!(command_id);
        forwarded["actor_client_id"] = json!(principal.client_id);
        let mut env = Envelope::new(
            Kind::Command,
            typ,
            crate::panel::CHANNEL,
            "eve-core",
            forwarded,
        );
        env.id = request_id.clone();
        if tx.send(env).is_err() {
            self.panel.lock().unwrap().cancel(&request_id);
            return Err(ApiError::new(
                "panel_agent_offline",
                "Agent VM déconnecté : panneau indisponible, write-queue v5 inchangée",
            ));
        }
        let result = match tokio::time::timeout(Duration::from_secs(15), resp_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(ApiError::new(
                "panel_agent_offline",
                "Agent VM déconnecté pendant la demande panneau",
            )),
            Err(_) => {
                self.panel.lock().unwrap().cancel(&request_id);
                Err(ApiError::new(
                    "panel_timeout",
                    "Agent VM sans réponse panneau sous 15 s",
                ))
            }
        };
        match result {
            Ok(value) => {
                let mut response = json!({
                    "ok": true, "type": typ, "result": value, "shadow": true,
                });
                if write && value["replayed"] != json!(true) {
                    let event = self.hub.event(
                        "panel.file_changed",
                        crate::panel::CHANNEL,
                        json!({
                            "path_key": value["path_key"], "base_sha256": value["base_sha256"],
                            "new_sha256": value["new_sha256"], "backup_name": value["backup_name"],
                            "actor_client_id": principal.client_id, "shadow": true,
                        }),
                    );
                    if let Err(e) = self.hub.publish(event) {
                        log(&format!("publish panel.file_changed échoué : {e}"));
                    }
                }
                response["seq_head"] = json!(self.hub.head_seq());
                if write {
                    self.panel
                        .lock()
                        .unwrap()
                        .processed_put(command_id, response.clone());
                }
                Ok(response)
            }
            Err(e) => {
                if write && e.code == "conflict" {
                    let event = self.hub.event(
                        "panel.write_conflict",
                        crate::panel::CHANNEL,
                        json!({
                            "path_key": e.details["path_key"],
                            "current_sha256": e.details["current_sha256"],
                            "actor_client_id": principal.client_id, "shadow": true,
                        }),
                    );
                    if let Err(err) = self.hub.publish(event) {
                        log(&format!("publish panel.write_conflict échoué : {err}"));
                    }
                }
                Err(e)
            }
        }
    }
}
