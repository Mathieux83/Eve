//! Commandes registre agents + publish monitoring VM (gates, persistance).
use super::*;

impl AppState {
    /// Persiste le registre (projection atomique) + export v5 shadow dédié.
    /// Toute erreur est journalisée ET remontée à l'appelant.
    pub fn persist_registry(&self) -> Result<(), String> {
        let registry = self.registry.read().unwrap();
        self.persist_registry_inner(&registry)
    }

    pub(super) fn persist_registry_inner(&self, registry: &Registry) -> Result<(), String> {
        let mut errors = Vec::new();
        match serde_json::to_value(registry) {
            Ok(value) => {
                if let Err(e) = self.hub.store().save_projection("registry", &value) {
                    errors.push(format!("projection registry: {e}"));
                }
            }
            Err(e) => errors.push(format!("sérialisation registry: {e}")),
        }
        if let Err(e) = self.write_export_shadow(registry) {
            errors.push(format!("export v5 shadow: {e}"));
        }
        if errors.is_empty() {
            Ok(())
        } else {
            let msg = errors.join("; ");
            log(&format!("persist_registry échoué : {msg}"));
            Err(msg)
        }
    }

    pub(super) fn write_export_shadow(&self, registry: &Registry) -> Result<(), String> {
        // Fichier shadow dédié uniquement (config refuse les chemins prod v5).
        let path = &self.cfg.v5_export_shadow;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("{}: {e}", parent.display()))?;
            }
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, registry.export_v5().to_string())
            .map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Porte d'écriture étape 2 : authentifié + scope, loopback uniquement tant
    /// que le certificat Tailscale est absent ; tailnet/iPhone lecture seule.
    pub fn write_gate(
        &self,
        principal: &Principal,
        peer: SocketAddr,
        typ: &str,
    ) -> Result<(), ApiError> {
        let admin_types = [
            "agents.create",
            "agents.rename",
            "agents.set_role",
            "agents.archive",
            "agents.reactivate",
        ];
        if principal.kind == "iphone" {
            return Err(
                ApiError::forbidden_scope("agents:write").with_details(json!({
                    "reason": "iphone_read_only", "client_kind": principal.kind,
                    "required_scope": "agents:write"
                })),
            );
        }
        if admin_types.contains(&typ) {
            principal.require("admin")?;
        } else {
            principal.require("agents:write")?;
        }
        if self.cfg.tls_cert.is_none() && !peer.ip().is_loopback() {
            return Err(
                ApiError::forbidden_scope("agents:write").with_details(json!({
                    "reason": "write_loopback_only_tls_pending",
                    "tls": self.cfg.tls_mode(),
                    "peer": peer.ip().to_string()
                })),
            );
        }
        Ok(())
    }

    /// Commande registre (WS ou API) : idempotence, persistance, push carte
    /// complète, coalescing progression / statut immédiat via le hub.
    pub fn apply_agent_command(
        &self,
        principal: &Principal,
        peer: SocketAddr,
        typ: &str,
        payload: &Value,
        command_id: &str,
    ) -> Result<Value, ApiError> {
        self.write_gate(principal, peer, typ)?;
        let (response, events) = {
            let mut registry = self.registry.write().unwrap();
            if !command_id.is_empty() {
                if let Some(previous) = registry.processed.get(command_id) {
                    let mut replayed = previous.clone();
                    replayed["replayed"] = json!(true);
                    return Ok(replayed);
                }
            }
            let applied = registry.apply(typ, payload)?;
            let mut events = Vec::new();
            let mut main_card = Value::Null;
            for (i, event) in applied.iter().enumerate() {
                if let Some(card) = registry.card(event.agent_id) {
                    if i == 0 {
                        main_card = card.clone();
                    }
                    events.push((
                        event.typ.clone(),
                        event.coalesce,
                        json!({"card": card,
                               "assignment": registry.latest_assignment(event.agent_id),
                               "memory": registry.memory_entries(event.agent_id),
                               "coalesce_key": format!("agent-{}", event.agent_id)}),
                    ));
                }
            }
            let response = json!({
                "ok": true, "type": typ, "card": main_card,
                "identities_total": registry.identities.len(),
            });
            // Persistance AVANT idempotence et avant tout OK : si la
            // projection ou l'export échoue, la commande répond en erreur
            // typée (retryable), jamais ok, et n'est pas mémorisée.
            self.persist_registry_inner(&registry).map_err(|e| {
                ApiError::new("internal", "Persistance du registre échouée")
                    .with_details(json!({"cause": e}))
            })?;
            registry.remember_command(command_id, response.clone());
            (response, events)
        };
        for (event_typ, coalesce, payload) in events {
            let env = self.hub.event(&event_typ, "agents", payload);
            if coalesce {
                self.hub.publish_coalesced(env);
            } else if let Err(e) = self.hub.publish(env) {
                log(&format!("publish {event_typ} échoué : {e}"));
            }
        }
        let mut response = response;
        response["seq_head"] = json!(self.hub.head_seq());
        Ok(response)
    }

    /// Publish monitoring VM (point 3.2) : gate scope+kind dans monitor_vm,
    /// stocke le dernier snapshot, pousse monitor.vm_snapshot éphémère
    /// coalescé (hub 150 ms, dernier état gagne, jamais journalisé ni
    /// seq — comme monitor.pc_snapshot) aux abonnés monitor:read.
    pub fn apply_monitor_vm_publish(
        &self,
        principal: &Principal,
        peer: SocketAddr,
        payload: &Value,
    ) -> Result<Value, ApiError> {
        let view =
            self.monitor_vm
                .publish(principal, peer, self.cfg.tls_cert.is_some(), payload)?;
        let env = self.hub.event(
            crate::monitor_vm::SNAPSHOT_TYPE,
            crate::monitor_vm::CHANNEL,
            view.clone(),
        );
        self.hub.publish_coalesced_ephemeral(env);
        Ok(json!({ "ok": true, "type": crate::monitor_vm::PUBLISH_TYPE, "snapshot": view }))
    }
}
