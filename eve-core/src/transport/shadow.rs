//! Snapshot shadow v5, sante et vue d'ensemble.
use super::*;

impl AppState {
    pub fn refresh_shadow(&self, publish_delta: bool) -> Result<(), String> {
        self.reconcile_chat_v5(publish_delta);
        match read_shadow(&self.v5_paths) {
            Ok(snap) => {
                let changed = {
                    let cache = self.shadow.read().unwrap();
                    cache
                        .as_ref()
                        .map(|old| old.counters != snap.counters)
                        .unwrap_or(true)
                };
                if changed && publish_delta {
                    let env = self.hub.event(
                        "sys.shadow_delta",
                        "sys",
                        json!({
                            "source": "v5-shadow",
                            "generated_at": snap.generated_at,
                            "counters": snap.counters,
                        }),
                    );
                    self.hub.publish_coalesced(env);
                    if let Err(e) = self.hub.store().save_projection("shadow-overview", &json!({
                        "source": "v5-shadow", "generated_at": snap.generated_at, "counters": snap.counters,
                    })) {
                        log(&format!("projection shadow-overview échouée : {e}"));
                    }
                }
                *self.shadow.write().unwrap() = Some(snap);
                *self.shadow_error.write().unwrap() = None;
                Ok(())
            }
            Err(e) => {
                *self.shadow_error.write().unwrap() = Some(e.clone());
                Err(e)
            }
        }
    }

    pub(super) fn snapshot_value(&self) -> Result<Value, ApiError> {
        let cache = self.shadow.read().unwrap();
        match cache.as_ref() {
            Some(snap) => Ok(serde_json::to_value(snap).unwrap_or(Value::Null)),
            None => Err(ApiError::new("internal", "Snapshot shadow indisponible")
                .with_details(json!({ "cause": self.shadow_error.read().unwrap().clone() }))),
        }
    }

    pub(super) fn health_value(&self) -> Value {
        let shadow_ok = self.shadow.read().unwrap().is_some();
        json!({
            "status": if shadow_ok { "ok" } else { "degraded" },
            "version": env!("CARGO_PKG_VERSION"),
            "protocol": PROTOCOL_VERSION,
            "seq_head": self.hub.head_seq(),
            "uptime_s": self.started.elapsed().as_secs(),
            "shadow": true,
            "tls": self.cfg.tls_mode(),
            "tls_warning": if self.cfg.tls_cert.is_none() {
                Value::String("TLS en attente : activer HTTPS Certificates dans le dashboard Tailscale (D2), puis fournir EVE_CORE_TLS_CERT/KEY. Shadow loopback+tailnet WireGuard uniquement.".into())
            } else { Value::Null },
            "subscribers": self.hub.subscriber_count(),
            "clients_configured": !self.auth.is_empty(),
            "registry": match self.registry.try_read() {
                Ok(r) => json!({
                    "identities_total": r.identities.len(),
                    "active_assignments": r.assignments.iter().filter(|a| a.ended_at.is_none()).count(),
                    "divergences": r.divergences,
                }),
                Err(_) => json!({"identities_total": null, "active_assignments": null, "divergences": []}),
            },
            "plans": match self.plans.try_read() {
                Ok(p) => json!({
                    "plans_total": p.nodes.values().filter(|n| n.parent_id.is_none()).count(),
                    "nodes_total": p.nodes.len(),
                    "imports": p.imports.len(),
                    "retention_days": crate::plans::RETENTION_DAYS,
                }),
                Err(_) => json!({"plans_total": null, "nodes_total": null}),
            },
            "chat": match self.chat.try_read() {
                Ok(c) => json!({
                    "messages_total": c.messages.len(),
                    "attachments": c.attachments.len(),
                    "counts": c.counts(crate::chat::DEFAULT_CHANNEL),
                    "last_import": c.last_import,
                    "presence": self.chat_presence.lock().unwrap().len(),
                    "shadow": true,
                }),
                Err(_) => json!({"messages_total": null, "shadow": true}),
            },
            "panel": {
                "agent_online": self.panel.lock().map(|p| p.agent_online()).unwrap_or(false),
                "agent_client_id": self.panel.lock().ok().and_then(|p| p.agent_client_id()),
                "allowlist": crate::panel::ConfigKey::all().iter().map(|k| k.path_key()).collect::<Vec<_>>(),
                "shadow": true, "write_queue_v5": "fallback_conserve",
            },
            "run": self.run.lock().map(|r| r.health()).unwrap_or_else(|_| json!({"shadow": true})),
            "pty": self.pty.lock().map(|p| { let mut h = p.health(); h["pc_bridge_online"] = json!(pty_pc_bridge_fresh(&self.cfg.data_dir)); h }).unwrap_or_else(|_| json!({"shadow": true})),
            "write_policy": if self.cfg.tls_cert.is_none() { "loopback_only_tls_pending" } else { "tls_authenticated" },
        })
    }
}
