//! Eve Run shadow : commandes et publication d'evenements (etape 7).
use super::*;

impl AppState {
    /// Publie les événements run (canal `run`, journalisés, rédigés).
    pub fn publish_run_events(&self, events: Vec<crate::run_executor::RunEvent>) {
        for (typ, payload) in events {
            let event = self.hub.event(&typ, crate::run_executor::CHANNEL, payload);
            if let Err(e) = self.hub.publish(event) {
                log(&format!("publish {typ} échoué : {e}"));
            }
        }
    }

    /// Commande Eve Run shadow (WS ou API) : submit/cancel/get/list.
    /// Gates scopes/kind/TLS dans le module run_executor.
    pub fn apply_run_command(
        &self,
        principal: &Principal,
        peer: SocketAddr,
        typ: &str,
        payload: &Value,
        command_id: &str,
    ) -> Result<Value, ApiError> {
        let tls = self.cfg.tls_cert.is_some();
        let (response, events) = {
            let mut run = self.run.lock().unwrap();
            match typ {
                "run.submit" => run.submit(principal, peer, tls, payload, command_id)?,
                "run.cancel" => run.cancel(principal, peer, tls, payload)?,
                "run.get" => {
                    let id = payload.get("id").and_then(|v| v.as_str()).unwrap_or("");
                    (run.get(principal, id)?, Vec::new())
                }
                "run.list" => {
                    let status = payload.get("status").and_then(|v| v.as_str()).unwrap_or("");
                    let limit =
                        payload.get("limit").and_then(|v| v.as_u64()).unwrap_or(50) as usize;
                    (run.list(principal, status, limit)?, Vec::new())
                }
                _ => {
                    return Err(ApiError::new(
                        "validation_failed",
                        "Type de commande run inconnu",
                    ))
                }
            }
        };
        self.publish_run_events(events);
        // Tick immédiat : dispatch sans attendre le tick périodique.
        let events = self.run.lock().unwrap().tick();
        self.publish_run_events(events);
        Ok(response)
    }
}
