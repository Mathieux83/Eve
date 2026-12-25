//! Commandes plans, import et fichiers source declares (etape 4).
use super::*;

impl AppState {
    pub fn persist_plans(&self) -> Result<(), String> {
        let plans = self.plans.read().unwrap();
        self.persist_plans_inner(&plans)
    }

    pub(super) fn persist_plans_inner(&self, plans: &Plans) -> Result<(), String> {
        let value = serde_json::to_value(plans).map_err(|e| e.to_string())?;
        self.hub
            .store()
            .save_projection("plans", &value)
            .map_err(|e| format!("projection plans: {e}"))
    }

    /// Porte d'écriture Plans (étape 4) : scope plans:write ET kind
    /// agent-vm uniquement. Dashboard et iPhone lecture seule, même si un
    /// scope d'écriture fuit dans leur config. Sans TLS, loopback seul.
    pub fn plans_write_gate(
        &self,
        principal: &Principal,
        peer: SocketAddr,
    ) -> Result<(), ApiError> {
        if principal.kind != "agent-vm" {
            let reason = if principal.kind == "iphone" {
                "iphone_read_only"
            } else if principal.kind == "dashboard-pc" {
                "dashboard_read_only_plans"
            } else {
                "agent_vm_only"
            };
            return Err(
                ApiError::forbidden_scope("plans:write").with_details(json!({
                    "reason": reason, "client_kind": principal.kind,
                    "required_scope": "plans:write"
                })),
            );
        }
        principal.require("plans:write")?;
        if self.cfg.tls_cert.is_none() && !peer.ip().is_loopback() {
            return Err(
                ApiError::forbidden_scope("plans:write").with_details(json!({
                    "reason": "write_loopback_only_tls_pending",
                    "tls": self.cfg.tls_mode(), "peer": peer.ip().to_string()
                })),
            );
        }
        Ok(())
    }

    pub(super) fn publish_plan_event(&self, typ: &str, payload: Value) {
        let env = self.hub.event(typ, crate::plans::CHANNEL, payload);
        if let Err(e) = self.hub.publish(env) {
            log(&format!("publish {typ} échoué : {e}"));
        }
    }

    /// Commande Plans (WS ou API) : idempotence, persistance avant OK,
    /// delta plans.node_changed (nœud + plan racine recalculé).
    pub fn apply_plan_command(
        &self,
        principal: &Principal,
        peer: SocketAddr,
        typ: &str,
        payload: &Value,
        command_id: &str,
    ) -> Result<Value, ApiError> {
        self.plans_write_gate(principal, peer)?;
        if typ == "plans.import" {
            return self.apply_plan_import_inner(payload, command_id);
        }
        let (response, event) = {
            let mut plans = self.plans.write().unwrap();
            if !command_id.is_empty() {
                if let Some(previous) = plans.processed.get(command_id) {
                    let mut replayed = previous.clone();
                    replayed["replayed"] = json!(true);
                    return Ok(replayed);
                }
            }
            let (node_id, event_typ) = plans.apply(typ, payload)?;
            let node = plans.tree(&node_id).unwrap_or(Value::Null);
            let root_id = node["root_id"].as_str().unwrap_or(&node_id).to_string();
            let plan = plans.tree(&root_id).unwrap_or(Value::Null);
            let response = json!({"ok": true, "type": typ, "node": node, "plan": plan});
            self.persist_plans_inner(&plans).map_err(|e| {
                ApiError::new("internal", "Persistance des plans échouée")
                    .with_details(json!({"cause": e}))
            })?;
            plans.remember_command(command_id, response.clone());
            let _ = self.persist_plans_inner(&plans);
            (
                response,
                (
                    event_typ,
                    json!({"node": node, "plan": plan,
                "coalesce_key": format!("plan-{node_id}")}),
                ),
            )
        };
        self.publish_plan_event(event.0, event.1);
        let mut response = response;
        response["seq_head"] = json!(self.hub.head_seq());
        Ok(response)
    }

    pub fn apply_plan_import(
        &self,
        principal: &Principal,
        peer: SocketAddr,
        payload: &Value,
        command_id: &str,
    ) -> Result<Value, ApiError> {
        self.plans_write_gate(principal, peer)?;
        self.apply_plan_import_inner(payload, command_id)
    }

    pub(super) fn apply_plan_import_inner(
        &self,
        payload: &Value,
        command_id: &str,
    ) -> Result<Value, ApiError> {
        let source = payload
            .get("source")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ApiError::new("validation_failed", "source requise à l'import"))?;
        let format = payload
            .get("format")
            .and_then(|v| v.as_str())
            .unwrap_or("json");
        let project = payload.get("project_id").and_then(|v| v.as_str());
        let (mut response, snapshot) = {
            let mut plans = self.plans.write().unwrap();
            if !command_id.is_empty() {
                if let Some(previous) = plans.processed.get(command_id) {
                    let mut replayed = previous.clone();
                    replayed["replayed"] = json!(true);
                    return Ok(replayed);
                }
            }
            let report = match format {
                "markdown" | "md" => {
                    let content =
                        payload
                            .get("content")
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| {
                                ApiError::new("validation_failed", "content markdown requis")
                            })?;
                    plans.import_markdown(source, content, project)?
                }
                "json" => {
                    let nodes = payload
                        .get("nodes")
                        .or_else(|| payload.get("plans"))
                        .and_then(|v| v.as_array())
                        .ok_or_else(|| ApiError::new("validation_failed", "nodes[] requis"))?;
                    plans.import_nodes(source, nodes, project)?
                }
                _ => {
                    return Err(ApiError::new(
                        "validation_failed",
                        "format inconnu (json|markdown)",
                    ))
                }
            };
            self.persist_plans_inner(&plans).map_err(|e| {
                ApiError::new("internal", "Persistance des plans échouée")
                    .with_details(json!({"cause": e}))
            })?;
            plans.remember_command(command_id, report.clone());
            let _ = self.persist_plans_inner(&plans);
            (report, plans.snapshot())
        };
        if response["replayed"] != json!(true) {
            self.publish_plan_event(
                "plans.imported",
                json!({
                    "report": response.clone(), "snapshot": snapshot,
                }),
            );
        }
        response["seq_head"] = json!(self.hub.head_seq());
        Ok(response)
    }

    /// Fichiers source des plans (point 4.2) : gate panneau reutilisee,
    /// allowlist EVE_CORE_PLANS_FILES, reimport markdown apres ecriture.
    pub fn plan_source_list(
        &self,
        principal: &Principal,
        peer: SocketAddr,
    ) -> Result<Value, ApiError> {
        crate::panel::requester_gate(principal, peer, self.cfg.tls_cert.is_some(), false)?;
        Ok(json!({ "ok": true, "type": "plans.source_list",
            "result": self.plan_sources.list(), "shadow": true,
            "seq_head": self.hub.head_seq() }))
    }

    pub fn plan_source_read(
        &self,
        principal: &Principal,
        peer: SocketAddr,
        key: &str,
    ) -> Result<Value, ApiError> {
        crate::panel::requester_gate(principal, peer, self.cfg.tls_cert.is_some(), false)?;
        Ok(json!({ "ok": true, "type": "plans.source_read",
            "result": self.plan_sources.read(key)?, "shadow": true,
            "seq_head": self.hub.head_seq() }))
    }

    pub fn plan_source_write(
        &self,
        principal: &Principal,
        peer: SocketAddr,
        key: &str,
        content: &str,
        base_sha256: &str,
        command_id: &str,
    ) -> Result<Value, ApiError> {
        crate::panel::requester_gate(principal, peer, self.cfg.tls_cert.is_some(), true)?;
        let mut result =
            self.plan_sources
                .write(key, content, base_sha256, command_id, &principal.client_id)?;
        if result["replayed"] != json!(true) {
            let payload = json!({ "source": result["file_name"], "format": "markdown",
                "content": content, "project_id": result["project_id"] });
            match self.apply_plan_import_inner(&payload, "") {
                Ok(report) => {
                    result["import"] = report;
                }
                Err(e) => {
                    result["import_error"] = json!(e.code);
                }
            }
        }
        Ok(
            json!({ "ok": true, "type": "plans.source_write", "result": result,
            "shadow": true, "seq_head": self.hub.head_seq() }),
        )
    }

    /// Rétention 30 jours des plans finis ; publie plans.purged si purge.
    pub fn purge_finished_plans(&self, now: &str) -> Vec<String> {
        let purged = {
            let mut plans = self.plans.write().unwrap();
            let purged = plans.purge_finished(now);
            if !purged.is_empty() {
                if let Err(e) = self.persist_plans_inner(&plans) {
                    log(&format!("persist_plans après purge échoué : {e}"));
                }
            }
            purged
        };
        if !purged.is_empty() {
            let snapshot = self.plans.read().unwrap().snapshot();
            self.publish_plan_event(
                "plans.purged",
                json!({
                    "purged": purged.clone(), "snapshot": snapshot,
                }),
            );
        }
        purged
    }
}
