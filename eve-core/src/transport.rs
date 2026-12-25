//! Transport (§5.4, point 1.1) : un seul port, HTTP /api/v1 + WebSocket /ws.
//! TLS rustls réel si cert/key fournis ; sinon shadow explicite (D2 bloqué :
//! dashboard Tailscale HTTPS à activer par Mathieux) sur loopback+tailnet
//! chiffré WireGuard, health `tls=pending_tailscale_dashboard`. Jamais LAN/public.
use crate::auth::{AuthStore, Principal};
use crate::chat::Chat;
use crate::config::Config;
use crate::hub::Hub;
use crate::monitor_pc::Collector;
use crate::panel::PanelBroker;
use crate::plans::Plans;
use crate::protocol::{
    reserved_stage, ApiError, Envelope, Kind, MAX_FRAME_BYTES, PROTOCOL_VERSION,
};
use crate::pty::PtyBroker;
use crate::registry::Registry;
use crate::run_executor::RunExecutor;
use crate::v5::{read_shadow, ShadowSnapshot, V5Paths};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Cursor;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex, RwLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

pub struct AppState {
    pub cfg: Config,
    pub auth: AuthStore,
    pub hub: Arc<Hub>,
    pub v5_paths: V5Paths,
    pub started: Instant,
    pub shadow: RwLock<Option<ShadowSnapshot>>,
    pub shadow_error: RwLock<Option<String>>,
    /// Registre permanent étape 2 (runtime Core, D5), persisté en projection.
    pub registry: RwLock<Registry>,
    /// Monitoring PC point 3.1 : collecteur + dernier push (cadence 2 s max).
    pub monitor: Arc<Mutex<MonitorState>>,
    /// Dernier snapshot monitoring VM (point 3.2), stale/offline calculés.
    pub monitor_vm: crate::monitor_vm::VmMonitor,
    /// Plans live étape 4, persistés en projection `plans`.
    pub plans: RwLock<Plans>,
    /// Fichiers source declares des plans (point 4.2, allowlist config).
    pub plan_sources: crate::plans_source::PlanSourceFiles,
    /// Chat Core shadow étape 5, persisté en projection `chat`.
    pub chat: RwLock<Chat>,
    /// Présence chat éphémère : client_id -> {author, kind, since}.
    pub chat_presence: Mutex<HashMap<String, Value>>,
    /// Cache métadonnées du fichier v5 chat (réconciliation sans relecture).
    pub chat_v5_meta: Mutex<Option<(u64, std::time::SystemTime)>>,
    /// Panneau Eve étape 6 : broker unicast Core -> agent-vm exécutant.
    pub panel: Mutex<PanelBroker>,
    /// Eve Run executor unique shadow étape 7 : planificateur Core,
    /// pont session utilisateur séparé, file shadow dédiée, v5 prod intacte.
    pub run: Mutex<RunExecutor>,
    /// PTY unifie shadow etape 8 : broker sessions/controleurs,
    /// agent-vm executant, relay 8767/8768 fallback conserve.
    pub pty: Mutex<PtyBroker>,
}

/// État monitoring : deltas CPU du collecteur et cadence du push périodique.
pub struct MonitorState {
    collector: Collector,
    last_push: Option<Instant>,
}

/// iPhone lecture seule : toute commande monitor refusée, lecture autorisée.
fn iphone_monitor_error(principal: &Principal) -> ApiError {
    ApiError::forbidden_scope("monitor:read").with_details(json!({
        "reason": "iphone_read_only", "client_kind": principal.kind,
        "required_scope": "monitor:read"
    }))
}

/// Collecte un snapshot PC frais (FFI bloquant : spawn_blocking).
async fn monitor_snapshot(state: &Arc<AppState>) -> Result<Value, ApiError> {
    let monitor = state.monitor.clone();
    tokio::task::spawn_blocking(move || monitor.lock().unwrap().collector.snapshot())
        .await
        .map_err(|e| {
            ApiError::new("internal", "Collecte monitoring interrompue")
                .with_details(json!({ "cause": e.to_string() }))
        })?
        .map_err(|e| {
            ApiError::new("internal", "Collecte monitoring PC échouée")
                .with_details(json!({ "cause": e }))
        })
}

impl AppState {
    pub fn new(cfg: Config, auth: AuthStore, hub: Arc<Hub>) -> Arc<Self> {
        let v5_paths = V5Paths::resolve(
            cfg.v5_status.clone(),
            cfg.v5_chat.clone(),
            cfg.v5_commands.clone(),
        );
        let mut registry: Registry = hub
            .store()
            .load_projection("registry")
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        if let Some(seed_path) = &cfg.registry_seed {
            match std::fs::read_to_string(seed_path)
                .map_err(|e| e.to_string())
                .and_then(|text| serde_json::from_str::<Value>(&text).map_err(|e| e.to_string()))
                .and_then(|seed| registry.import_seed(&seed).map_err(|e| e.to_string()))
            {
                Ok(n) => log(&format!(
                    "registre seed VM importé : {n} nouvelle(s) identité(s), {} au total, {} divergence(s) signalée(s)",
                    registry.identities.len(),
                    registry.divergences.len()
                )),
                Err(e) => log(&format!("registre seed illisible ({}): {e}", seed_path.display())),
            }
        }
        // Plans étape 4 : projection relue, puis double lecture instantané
        // JSON + fichiers markdown configurés (import idempotent, état live
        // jamais écrasé, écarts journalisés), rétention 30 jours.
        let mut plans: Plans = hub
            .store()
            .load_projection("plans")
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        if let Some(snapshot_path) = &cfg.plans_snapshot {
            let imported = std::fs::read_to_string(snapshot_path)
                .map_err(|e| e.to_string())
                .and_then(|text| serde_json::from_str::<Value>(&text).map_err(|e| e.to_string()))
                .and_then(|value| {
                    let nodes = value
                        .get("nodes")
                        .or_else(|| value.get("plans"))
                        .and_then(|v| v.as_array())
                        .cloned()
                        .or_else(|| value.as_array().cloned())
                        .ok_or_else(|| "instantané plans sans tableau nodes/plans".to_string())?;
                    let source = value
                        .get("source")
                        .and_then(|v| v.as_str())
                        .unwrap_or("instantane-plans")
                        .to_string();
                    plans
                        .import_nodes(&source, &nodes, None)
                        .map_err(|e| e.to_string())
                });
            match imported {
                Ok(report) => log(&format!(
                    "plans instantané importé : +{} nœud(s), {} divergence(s), replayed={}",
                    report["added"],
                    report["divergences"]
                        .as_array()
                        .map(|a| a.len())
                        .unwrap_or(0),
                    report["replayed"]
                )),
                Err(e) => log(&format!(
                    "plans instantané illisible ({}): {e}",
                    snapshot_path.display()
                )),
            }
        }
        for (plan_file, plan_project) in &cfg.plans_files {
            let source = plan_file
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| plan_file.display().to_string());
            match std::fs::read_to_string(plan_file)
                .map_err(|e| e.to_string())
                .and_then(|text| {
                    plans
                        .import_markdown(&source, &text, plan_project.as_deref())
                        .map_err(|e| e.to_string())
                }) {
                Ok(report) => log(&format!(
                    "plans fichier {source} importé : +{} nœud(s), replayed={}",
                    report["added"], report["replayed"]
                )),
                Err(e) => log(&format!(
                    "plans fichier illisible ({}): {e}",
                    plan_file.display()
                )),
            }
        }
        let purged = plans.purge_finished(&crate::protocol::now_iso());
        if !purged.is_empty() {
            log(&format!(
                "plans rétention 30 j : purgés {}",
                purged.join(",")
            ));
        }
        // Chat étape 5 : projection relue, puis import historique v5 en
        // lecture seule (idempotent, compteurs journalisés sans contenu).
        // Source actuelle = v5_paths.chat résolu (ProgramData) ; l'ancien
        // Public\eve-chat\chat.jsonl n'est relu en contrôle de
        // déduplication que si la source est bien le chemin prod réel.
        let mut chat: Chat = hub
            .store()
            .load_projection("chat")
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let chat_v5_meta = import_chat_v5(&mut chat, &v5_paths.chat);
        // Eve Run shadow étape 7 : file dédiée sous data_dir, jamais la
        // file prod v5 ; projection `run` relue (reprise sans doublon).
        let run = RunExecutor::new(
            cfg.data_dir.join("run-shadow"),
            crate::run_executor::lanes_from_env(),
            hub.store().clone(),
        );
        let plan_sources = crate::plans_source::PlanSourceFiles::new(
            cfg.plans_files.clone(),
            cfg.data_dir.join("plans-source-writes.jsonl"),
        );
        let state = Arc::new(Self {
            cfg,
            auth,
            hub,
            v5_paths,
            started: Instant::now(),
            shadow: RwLock::new(None),
            shadow_error: RwLock::new(None),
            registry: RwLock::new(registry),
            monitor: Arc::new(Mutex::new(MonitorState {
                collector: Collector::default(),
                last_push: None,
            })),
            monitor_vm: crate::monitor_vm::VmMonitor::new(),
            plans: RwLock::new(plans),
            plan_sources,
            chat: RwLock::new(chat),
            chat_presence: Mutex::new(HashMap::new()),
            chat_v5_meta: Mutex::new(chat_v5_meta),
            panel: Mutex::new(PanelBroker::default()),
            run: Mutex::new(run),
            pty: Mutex::new(PtyBroker::default()),
        });
        // Échec initial journalisé par persist_registry, jamais silencieux.
        let _ = state.persist_registry();
        if let Err(e) = state.persist_plans() {
            log(&format!("persist_plans initial échoué : {e}"));
        }
        if let Err(e) = state.persist_chat() {
            log(&format!("persist_chat initial échoué : {e}"));
        }
        state
    }
    /// Persiste le registre (projection atomique) + export v5 shadow dédié.
    /// Toute erreur est journalisée ET remontée à l'appelant.
    pub fn persist_registry(&self) -> Result<(), String> {
        let registry = self.registry.read().unwrap();
        self.persist_registry_inner(&registry)
    }
    fn persist_registry_inner(&self, registry: &Registry) -> Result<(), String> {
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
    fn write_export_shadow(&self, registry: &Registry) -> Result<(), String> {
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
    pub fn persist_plans(&self) -> Result<(), String> {
        let plans = self.plans.read().unwrap();
        self.persist_plans_inner(&plans)
    }
    fn persist_plans_inner(&self, plans: &Plans) -> Result<(), String> {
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
    fn publish_plan_event(&self, typ: &str, payload: Value) {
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
    fn apply_plan_import_inner(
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

    pub fn persist_chat(&self) -> Result<(), String> {
        let chat = self.chat.read().unwrap();
        self.persist_chat_inner(&chat)
    }
    fn persist_chat_inner(&self, chat: &Chat) -> Result<(), String> {
        let value = serde_json::to_value(chat).map_err(|e| e.to_string())?;
        self.hub
            .store()
            .save_projection("chat", &value)
            .map_err(|e| format!("projection chat: {e}"))
    }
    /// Porte d'ecriture Chat shadow : scope chat:write requis,
    /// dashboard-pc et iphone auteur mathieux, agent-vm auteur eve.
    /// Pour iphone, chat:write est la seule ecriture du clamp de
    /// scopes (auth::IPHONE_SCOPES) : tout le reste reste refuse.
    /// Sans TLS, loopback seul (meme politique que registre/plans).
    pub fn chat_write_gate(
        &self,
        principal: &Principal,
        peer: SocketAddr,
    ) -> Result<&'static str, ApiError> {
        principal.require("chat:write")?;
        let author = crate::chat::author_for_kind(&principal.kind).ok_or_else(|| {
            ApiError::forbidden_scope("chat:write").with_details(json!({
                "reason": "kind_sans_auteur_chat", "client_kind": principal.kind
            }))
        })?;
        if self.cfg.tls_cert.is_none() && !peer.ip().is_loopback() {
            return Err(ApiError::forbidden_scope("chat:write").with_details(json!({
                "reason": "write_loopback_only_tls_pending",
                "tls": self.cfg.tls_mode(), "peer": peer.ip().to_string()
            })));
        }
        Ok(author)
    }
    fn publish_chat_event(&self, typ: &str, payload: Value) {
        let env = self.hub.event(typ, crate::chat::CHANNEL, payload);
        if let Err(e) = self.hub.publish(env) {
            log(&format!("publish {typ} échoué : {e}"));
        }
    }
    /// Commande Chat (WS ou API) : idempotence, persistance avant OK, delta
    /// journalisé seq (replay/resync), typing/read éphémères coalescés.
    /// Écriture shadow uniquement : rien n'est écrit vers la v5 prod.
    pub fn apply_chat_command(
        &self,
        principal: &Principal,
        peer: SocketAddr,
        typ: &str,
        payload: &Value,
        command_id: &str,
    ) -> Result<Value, ApiError> {
        if typ == "chat.typing" {
            let author = self.chat_write_gate(principal, peer)?;
            let channel = payload
                .get("channel")
                .and_then(|v| v.as_str())
                .unwrap_or(crate::chat::DEFAULT_CHANNEL)
                .to_string();
            if !crate::chat::valid_channel(&channel) {
                return Err(ApiError::new("validation_failed", "channel invalide"));
            }
            let env = self.hub.event(
                "chat.typing_changed",
                crate::chat::CHANNEL,
                json!({
                    "channel": channel, "author": author,
                    "client_id": principal.client_id,
                    "typing": payload.get("typing").and_then(|v| v.as_bool()).unwrap_or(true),
                    "coalesce_key": format!("typing-{author}"), "shadow": true,
                }),
            );
            self.hub.publish_coalesced_ephemeral(env);
            return Ok(json!({"ok": true, "type": typ, "shadow": true}));
        }
        if typ == "chat.read" {
            principal.require("chat:read")?;
            let view = {
                let mut chat = self.chat.write().unwrap();
                let view = chat.mark_read(&principal.client_id, payload)?;
                self.persist_chat_inner(&chat).map_err(|e| {
                    ApiError::new("internal", "Persistance du chat échouée")
                        .with_details(json!({"cause": e}))
                })?;
                view
            };
            let env = self.hub.event(
                "chat.read_changed",
                crate::chat::CHANNEL,
                json!({
                    "channel": view["channel"], "client_id": principal.client_id,
                    "up_to_message_id": view["up_to_message_id"],
                    "coalesce_key": format!("read-{}", principal.client_id),
                    "shadow": true,
                }),
            );
            self.hub.publish_coalesced_ephemeral(env);
            return Ok(json!({"ok": true, "type": typ, "read": view, "shadow": true}));
        }
        let author = self.chat_write_gate(principal, peer)?;
        let (mut response, event) = {
            let mut chat = self.chat.write().unwrap();
            // Idempotence par client : un id de commande d'un autre
            // appareil ne rejoue ni ne supprime l'envoi de celui-ci.
            let command_key = format!("{}:{}", principal.client_id, command_id);
            if !command_id.is_empty() {
                if let Some(previous) = chat.processed.get(&command_key) {
                    let mut replayed = previous.clone();
                    replayed["replayed"] = json!(true);
                    return Ok(replayed);
                }
            }
            let (message, duplicate, event_typ) = match typ {
                "chat.post" => {
                    let (view, duplicate) = chat.post(author, &principal.client_id, payload)?;
                    (view, duplicate, "chat.message_posted")
                }
                "chat.edit" => (chat.edit(author, payload)?, false, "chat.message_edited"),
                "chat.delete" => (chat.delete(author, payload)?, false, "chat.message_deleted"),
                _ => {
                    return Err(ApiError::new(
                        "validation_failed",
                        "Type de commande chat inconnu",
                    ))
                }
            };
            let response = json!({
                "ok": true, "type": typ, "message": message,
                "duplicate": duplicate, "shadow": true,
            });
            self.persist_chat_inner(&chat).map_err(|e| {
                ApiError::new("internal", "Persistance du chat échouée")
                    .with_details(json!({"cause": e}))
            })?;
            chat.remember_command(&command_key, response.clone());
            let _ = self.persist_chat_inner(&chat);
            let event = if duplicate {
                None
            } else {
                Some((
                    event_typ,
                    json!({
                        "channel": response["message"]["channel"],
                        "message": response["message"], "shadow": true,
                    }),
                ))
            };
            (response, event)
        };
        if let Some((event_typ, payload)) = event {
            self.publish_chat_event(event_typ, payload);
        }
        response["seq_head"] = json!(self.hub.head_seq());
        Ok(response)
    }
    /// Upload pièce jointe shadow : base64 borné, type allowlist, hash
    /// SHA-256, octets en fichier `chat-attachments/<file_id>.bin` sous le
    /// data_dir shadow (jamais un chemin prod v5).
    pub fn upload_chat_attachment(
        &self,
        principal: &Principal,
        peer: SocketAddr,
        payload: &Value,
    ) -> Result<Value, ApiError> {
        let author = self.chat_write_gate(principal, peer)?;
        let filename = payload
            .get("filename")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ApiError::new("validation_failed", "filename requis"))?;
        let content_type = payload
            .get("content_type")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ApiError::new("validation_failed", "content_type requis"))?;
        let (filename, content_type) = crate::chat::validate_attachment(filename, content_type)?;
        let encoded = payload
            .get("content_base64")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ApiError::new("validation_failed", "content_base64 requis"))?;
        let bytes = crate::chat::base64_decode(encoded)?;
        let meta = crate::chat::AttachmentMeta {
            file_id: crate::protocol::new_ulid(),
            filename,
            content_type,
            size: bytes.len(),
            sha256: crate::chat::sha256_hex(&bytes),
            uploaded_by: author.to_string(),
            uploaded_at: crate::protocol::now_iso(),
        };
        let dir = self.cfg.data_dir.join("chat-attachments");
        std::fs::create_dir_all(&dir).map_err(|e| {
            ApiError::new("internal", "Dossier pièces jointes impossible")
                .with_details(json!({"cause": e.to_string()}))
        })?;
        let tmp = dir.join(format!("{}.bin.tmp", meta.file_id));
        let dst = dir.join(format!("{}.bin", meta.file_id));
        std::fs::write(&tmp, &bytes)
            .and_then(|_| std::fs::rename(&tmp, &dst))
            .map_err(|e| {
                ApiError::new("internal", "Écriture pièce jointe échouée")
                    .with_details(json!({"cause": e.to_string()}))
            })?;
        let view = serde_json::to_value(&meta).unwrap_or(Value::Null);
        {
            let mut chat = self.chat.write().unwrap();
            chat.attachments.insert(meta.file_id.clone(), meta);
            self.persist_chat_inner(&chat).map_err(|e| {
                ApiError::new("internal", "Persistance du chat échouée")
                    .with_details(json!({"cause": e}))
            })?;
        }
        Ok(json!({"ok": true, "attachment": view, "shadow": true}))
    }
    pub fn chat_attachment(
        &self,
        file_id: &str,
    ) -> Result<(crate::chat::AttachmentMeta, Vec<u8>), ApiError> {
        if !crate::chat::valid_id(file_id) {
            return Err(ApiError::new("not_found", "Pièce jointe inconnue"));
        }
        let meta = self
            .chat
            .read()
            .unwrap()
            .attachments
            .get(file_id)
            .cloned()
            .ok_or_else(|| ApiError::new("not_found", "Pièce jointe inconnue"))?;
        let path = self
            .cfg
            .data_dir
            .join("chat-attachments")
            .join(format!("{file_id}.bin"));
        let bytes = std::fs::read(&path).map_err(|e| {
            ApiError::new("internal", "Pièce jointe illisible")
                .with_details(json!({"cause": e.to_string()}))
        })?;
        if crate::chat::sha256_hex(&bytes) != meta.sha256 {
            return Err(ApiError::new(
                "internal",
                "Hash pièce jointe divergent (stockage shadow corrompu)",
            ));
        }
        Ok((meta, bytes))
    }
    /// Réconciliation double écriture : si le fichier v5 chat a changé
    /// (taille/mtime), ré-import idempotent lecture seule ; les nouveaux
    /// messages sont poussés en delta journalisé, aucun doublon possible
    /// (déduplication par id dans le domaine).
    pub fn reconcile_chat_v5(&self, publish: bool) {
        let meta = std::fs::metadata(&self.v5_paths.chat).ok();
        let current = meta.and_then(|m| m.modified().ok().map(|t| (m.len(), t)));
        {
            let cache = self.chat_v5_meta.lock().unwrap();
            if *cache == current {
                return;
            }
        }
        let added = {
            let mut chat = self.chat.write().unwrap();
            let before = chat.messages.len();
            import_chat_v5(&mut chat, &self.v5_paths.chat);
            if chat.messages.len() != before {
                if let Err(e) = self.persist_chat_inner(&chat) {
                    log(&format!("persist_chat réconciliation échoué : {e}"));
                }
            }
            chat.messages.len() - before
        };
        *self.chat_v5_meta.lock().unwrap() = current;
        if publish && added > 0 {
            // Delta borné : snapshot si rafale, sinon messages récents.
            let snap = self
                .chat
                .read()
                .unwrap()
                .snapshot(crate::chat::DEFAULT_CHANNEL, added.min(100));
            if added > 100 {
                self.publish_chat_event("chat.snapshot", snap);
            } else if let Some(msgs) = snap["messages"].as_array() {
                for message in msgs.iter().rev().take(added).rev() {
                    self.publish_chat_event(
                        "chat.message_posted",
                        json!({"channel": crate::chat::DEFAULT_CHANNEL,
                               "message": message, "shadow": true,
                               "reconciled_from_v5": true}),
                    );
                }
            }
        }
    }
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
    fn snapshot_value(&self) -> Result<Value, ApiError> {
        let cache = self.shadow.read().unwrap();
        match cache.as_ref() {
            Some(snap) => Ok(serde_json::to_value(snap).unwrap_or(Value::Null)),
            None => Err(ApiError::new("internal", "Snapshot shadow indisponible")
                .with_details(json!({ "cause": self.shadow_error.read().unwrap().clone() }))),
        }
    }
    fn health_value(&self) -> Value {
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

/// Import historique chat v5 lecture seule (étape 5) : source actuelle
/// d'abord ; l'ancien `C:\Users\Public\eve-chat\chat.jsonl` seulement en
/// contrôle de déduplication quand la source est le chemin prod réel
/// ProgramData (jamais en test/fixture). Compteurs journalisés, aucun
/// contenu de message dans les logs. Retourne les métadonnées source.
fn import_chat_v5(
    chat: &mut Chat,
    primary: &std::path::Path,
) -> Option<(u64, std::time::SystemTime)> {
    let mut sources = vec![primary.to_path_buf()];
    let primary_norm = primary.to_string_lossy().replace('/', "\\").to_lowercase();
    if primary_norm == r"c:\programdata\eve\data\chat.jsonl" {
        sources.push(std::path::PathBuf::from(
            r"C:\Users\Public\eve-chat\chat.jsonl",
        ));
    }
    for source in &sources {
        match std::fs::read_to_string(source) {
            Ok(text) => {
                let (report, _) = chat.import_v5_text(&source.display().to_string(), &text);
                log(&format!(
                    "chat import v5 {} : lignes={} ajoutés={} doublons={} divergences={} invalides={} total_core={}",
                    source.display(),
                    report["total_lines"], report["added"], report["duplicates"],
                    report["divergences"], report["invalid"], chat.messages.len()
                ));
            }
            Err(e) => log(&format!(
                "chat import v5 illisible ({}): {e}",
                source.display()
            )),
        }
    }
    std::fs::metadata(primary)
        .ok()
        .and_then(|m| m.modified().ok().map(|t| (m.len(), t)))
}

/// Point 8.2 : pont session PC frais ? Heartbeat bridge.alive < 3 s
/// (meme regle que le pont lui-meme). Sans pont frais, pty.open
/// target=pc est refuse honnetement, aucun shell fantome.
fn pty_pc_bridge_fresh(data_dir: &std::path::Path) -> bool {
    std::fs::metadata(data_dir.join("run-shadow/bridge.alive"))
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < Duration::from_secs(3))
}

struct PtyPcKnown {
    offset: u64,
    seq: u64,
    opened: bool,
}

/// Client Core du flux PTY PC : commandes broker -> requetes fichiers
/// atomiques pty-pc/requests/, sortie/etape pont -> broker
/// (on_opened/on_output/on_exited, memes evenements que l'agent VM).
/// Poll 20 ms seulement quand une session PC est connue, sinon 500 ms
/// en attente de commande. Aucun reseau, file shadow uniquement.
async fn pty_pc_client_loop(state: Arc<AppState>) {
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

fn log(msg: &str) {
    eprintln!("[eve-core {}] {}", crate::protocol::now_iso(), msg);
}

/// Démarre les listeners (un par bind, même port). Retourne les adresses liées.
pub async fn start(state: Arc<AppState>) -> Result<Vec<SocketAddr>, String> {
    let tls_acceptor = build_tls(&state.cfg)?;
    if state.cfg.tls_cert.is_none() {
        log("ATTENTION shadow sans TLS applicatif (tls=pending_tailscale_dashboard) : loopback+tailnet WireGuard uniquement");
    }
    let mut addrs = Vec::new();
    for ip in &state.cfg.binds {
        let listener = TcpListener::bind((*ip, state.cfg.port))
            .await
            .map_err(|e| format!("bind {ip}:{} impossible: {e}", state.cfg.port))?;
        addrs.push(listener.local_addr().map_err(|e| e.to_string())?);
        let state = state.clone();
        let tls = tls_acceptor.clone();
        tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, peer)) => {
                        let state = state.clone();
                        let tls = tls.clone();
                        tokio::spawn(async move {
                            handle_conn(state, stream, peer, tls).await;
                        });
                    }
                    Err(e) => {
                        log(&format!("accept erreur: {e}"));
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
        });
    }
    // Poller v5 lecture seule -> delta coalescé 150 ms.
    {
        let state = state.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_millis(state.cfg.poll_ms.max(100)));
            loop {
                tick.tick().await;
                let _ = state.refresh_shadow(true);
            }
        });
    }
    crate::hub::spawn_coalescer(state.hub.clone());
    // PTY PC point 8.2 : client flux fichiers vers le pont session.
    {
        let state = state.clone();
        tokio::spawn(async move {
            pty_pc_client_loop(state).await;
        });
    }
    // PTY etape 8 : purge tombstones sessions terminees (1 s).
    {
        let state = state.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                state.pty.lock().unwrap().tick();
            }
        });
    }
    // Eve Run shadow étape 7 : tick planificateur 200 ms (dispatch,
    // sortie, résultats du pont session, reprise sans doublon).
    {
        let state = state.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(200)).await;
                let events = state.run.lock().unwrap().tick();
                state.publish_run_events(events);
            }
        });
    }
    // Monitoring PC point 3.1 : collecte 2 s uniquement si un abonné monitor
    // est présent, push éphémère coalescé 150 ms, jamais journalisé.
    {
        let state = state.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(500)).await;
                if !state.hub.has_channel_subscribers("monitor") {
                    continue;
                }
                {
                    let mut monitor = state.monitor.lock().unwrap();
                    if monitor
                        .last_push
                        .is_some_and(|at| at.elapsed() < Duration::from_secs(2))
                    {
                        continue;
                    }
                    monitor.last_push = Some(Instant::now());
                }
                match monitor_snapshot(&state).await {
                    Ok(snap) => state.hub.publish_coalesced_ephemeral(state.hub.event(
                        "monitor.pc_snapshot",
                        "monitor",
                        snap,
                    )),
                    Err(e) => log(&format!("monitoring PC périodique échoué : {e}")),
                }
            }
        });
    }
    Ok(addrs)
}

#[allow(deprecated)] // provider ring explicite (pas d'aws-lc en shadow)
fn build_tls(cfg: &Config) -> Result<Option<tokio_rustls::TlsAcceptor>, String> {
    let (Some(cert_path), Some(key_path)) = (&cfg.tls_cert, &cfg.tls_key) else {
        return Ok(None);
    };
    let cert_file =
        std::fs::File::open(cert_path).map_err(|e| format!("cert TLS illisible: {e}"))?;
    let certs: Vec<_> = rustls_pemfile::certs(&mut std::io::BufReader::new(cert_file))
        .collect::<Result<_, _>>()
        .map_err(|e| format!("cert TLS invalide: {e}"))?;
    if certs.is_empty() {
        return Err("cert TLS vide".into());
    }
    let key_file = std::fs::File::open(key_path).map_err(|e| format!("clé TLS illisible: {e}"))?;
    let key = rustls_pemfile::private_key(&mut std::io::BufReader::new(key_file))
        .map_err(|e| format!("clé TLS invalide: {e}"))?
        .ok_or("clé TLS absente du fichier")?;
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| format!("TLS versions: {e}"))?
    .with_no_client_auth()
    .with_single_cert(certs, key)
    .map_err(|e| format!("config TLS invalide: {e}"))?;
    Ok(Some(tokio_rustls::TlsAcceptor::from(Arc::new(config))))
}

/// Flux préfixé par les octets déjà lus (en-tête HTTP) pour le handshake WS.
struct Prefixed<S> {
    prefix: Cursor<Vec<u8>>,
    inner: S,
}
impl<S: AsyncRead + Unpin> AsyncRead for Prefixed<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.prefix.position() < self.prefix.get_ref().len() as u64 {
            let pos = self.prefix.position() as usize;
            let data = &self.prefix.get_ref()[pos..];
            let n = data.len().min(buf.remaining());
            buf.put_slice(&data[..n]);
            self.prefix.set_position((pos + n) as u64);
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}
impl<S: AsyncWrite + Unpin> AsyncWrite for Prefixed<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

struct RequestHead {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    raw: Vec<u8>,
    body: Vec<u8>,
}

async fn read_head<S: AsyncRead + Unpin>(stream: &mut S) -> Option<RequestHead> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 1024];
    let deadline = tokio::time::sleep(Duration::from_secs(10));
    tokio::pin!(deadline);
    loop {
        if let Some(head_end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            // Corps borné (commandes registre) : attendre content-length complet.
            let head_text = String::from_utf8_lossy(&buf[..head_end]).to_lowercase();
            let content_length: usize = head_text
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(0);
            if content_length > 8 * 1024 * 1024 {
                return None;
            }
            if buf.len() >= head_end + 4 + content_length {
                break;
            }
        }
        if buf.len() > 8 * 1024 * 1024 + 16 * 1024 {
            break;
        }
        tokio::select! {
            _ = &mut deadline => return None,
            n = stream.read(&mut chunk) => {
                match n {
                    Ok(0) => break,
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    Err(_) => return None,
                }
            }
        }
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    let mut lines = text.lines();
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_lowercase(), v.trim().to_string());
        }
    }
    let body = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|pos| buf[pos + 4..].to_vec())
        .unwrap_or_default();
    Some(RequestHead {
        method,
        path,
        headers,
        raw: buf,
        body,
    })
}

fn is_cors_path(path: &str) -> bool {
    path.starts_with("/api/v1/plans/source-files")
        || path.starts_with("/api/v1/chat/")
        || path.starts_with("/api/v1/panel/")
        || path.starts_with("/api/v1/run")
        || path.starts_with("/api/v1/pty")
        || path == "/api/v1/files"
}

/// En-têtes CORS de l'API chat (étape 5) et panneau (étape 6) : la WebView dashboard
/// (http://tauri.localhost) fetch pagination/pièces jointes avec Bearer,
/// ce qui déclenche un preflight. Écho de l'origine seulement si elle est
/// dans l'allowlist cfg.origins (déjà exigée par origin_allowed) ; aucune
/// ouverture aux autres origines, auth et scopes inchangés.
fn cors_headers(origin: Option<&str>, allowed: &[String]) -> String {
    match origin {
        Some(o) if allowed.iter().any(|a| a == o) => {
            format!("access-control-allow-origin: {o}\r\nvary: Origin\r\n")
        }
        _ => String::new(),
    }
}

async fn write_json<S: AsyncWrite + Unpin>(stream: &mut S, status: u16, body: &Value) {
    write_json_h(stream, status, body, "").await;
}

async fn write_json_h<S: AsyncWrite + Unpin>(
    stream: &mut S,
    status: u16,
    body: &Value,
    extra_headers: &str,
) {
    let text = body.to_string();
    let reason = match status {
        200 => "OK",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        413 => "Payload Too Large",
        426 => "Upgrade Required",
        409 => "Conflict",
        429 => "Too Many Requests",
        501 => "Not Implemented",
        422 => "Unprocessable Entity",
        _ => "Internal Server Error",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncache-control: no-store\r\ncontent-length: {}\r\n{extra_headers}connection: close\r\n\r\n{text}",
        text.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.flush().await;
}

async fn write_error<S: AsyncWrite + Unpin>(stream: &mut S, err: &ApiError) {
    write_error_h(stream, err, "").await;
}

async fn write_error_h<S: AsyncWrite + Unpin>(stream: &mut S, err: &ApiError, extra_headers: &str) {
    write_json_h(
        stream,
        err.http_status(),
        &serde_json::to_value(err).unwrap_or(Value::Null),
        extra_headers,
    )
    .await;
}

/// Preflight CORS de l'API chat : sans auth (le navigateur n'envoie pas le
/// Bearer en preflight), la requête réelle reste authentifiée et scopée.
async fn write_cors_preflight<S: AsyncWrite + Unpin>(stream: &mut S, cors: &str) {
    let resp = format!(
        "HTTP/1.1 204 No Content\r\n{cors}access-control-allow-methods: GET, POST, PUT, OPTIONS\r\naccess-control-allow-headers: authorization, content-type, if-match\r\naccess-control-max-age: 600\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.flush().await;
}

async fn write_text<S: AsyncWrite + Unpin>(
    stream: &mut S,
    status: u16,
    content_type: &str,
    text: &str,
) {
    write_text_h(stream, status, content_type, text, "").await;
}

async fn write_text_h<S: AsyncWrite + Unpin>(
    stream: &mut S,
    status: u16,
    content_type: &str,
    text: &str,
    extra_headers: &str,
) {
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: {content_type}\r\ncache-control: no-store\r\ncontent-length: {}\r\n{extra_headers}connection: close\r\n\r\n{text}",
        text.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.flush().await;
}

async fn write_bytes_h<S: AsyncWrite + Unpin>(
    stream: &mut S,
    content_type: &str,
    filename: &str,
    bytes: &[u8],
    extra_headers: &str,
) {
    let safe_name: String = filename
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    let resp = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncache-control: no-store\r\ncontent-length: {}\r\ncontent-disposition: attachment; filename=\"{safe_name}\"\r\n{extra_headers}connection: close\r\n\r\n",
        bytes.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.write_all(bytes).await;
    let _ = stream.flush().await;
}

async fn write_asset<S: AsyncWrite + Unpin>(
    stream: &mut S,
    content_type: &str,
    bytes: &[u8],
    extra_headers: &str,
) {
    let resp = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\n{extra_headers}connection: close\r\n\r\n",
        bytes.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.write_all(bytes).await;
    let _ = stream.flush().await;
}

fn bearer(head: &RequestHead) -> Option<String> {
    head.headers
        .get("authorization")
        .and_then(|v| v.strip_prefix("Bearer ").map(|s| s.trim().to_string()))
}

async fn handle_conn(
    state: Arc<AppState>,
    stream: TcpStream,
    peer: SocketAddr,
    tls: Option<tokio_rustls::TlsAcceptor>,
) {
    match tls {
        Some(acceptor) => match acceptor.accept(stream).await {
            Ok(tls_stream) => handle_stream(state, tls_stream, peer).await,
            Err(e) => log(&format!("TLS handshake refusé depuis {}: {e}", peer.ip())),
        },
        None => handle_stream(state, stream, peer).await,
    }
}

async fn handle_stream<S>(state: Arc<AppState>, mut stream: S, peer: SocketAddr)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    if !state.cfg.peer_allowed(peer.ip()) {
        log(&format!("refus hors allowlist: {}", peer.ip()));
        write_error(&mut stream, &ApiError::unauthorized()).await;
        return;
    }
    let Some(head) = read_head(&mut stream).await else {
        return;
    };
    if !state.cfg.origin_allowed_for_host(
        head.headers.get("origin").map(|s| s.as_str()),
        head.headers.get("host").map(|s| s.as_str()),
    ) {
        log(&format!("refus origine non autorisée depuis {}", peer.ip()));
        write_error(
            &mut stream,
            &ApiError::new("forbidden_scope", "Origine non autorisée"),
        )
        .await;
        return;
    }
    let path_only = head.path.split('?').next().unwrap_or("").to_string();
    if head.method == "OPTIONS" && is_cors_path(&path_only) {
        let cors = cors_headers(
            head.headers.get("origin").map(|s| s.as_str()),
            &state.cfg.origins,
        );
        write_cors_preflight(&mut stream, &cors).await;
        return;
    }
    // Dashboard mobile iPhone (point 5.3 corrige) : vrai Eve Dashboard
    // embarque, aucun secret dans les assets, servi avant auth mais apres
    // allowlist de pairs + origine. Token fragment QR ou colle, localStorage,
    // hello WSS meme origine lecture seule. Assets exact-match uniquement.
    if head.method == "GET"
        && (path_only == "/iphone"
            || path_only == "/iphone/"
            || path_only.starts_with("/assets/")
            || path_only == "/favicon.svg"
            || path_only.starts_with("/theme-init.js"))
    {
        // cache-control: no-store ajoute par write_text_h (Sara) : pas de doublon.
        let headers = format!(
            "referrer-policy: no-referrer\r\nx-content-type-options: nosniff\r\n{}",
            crate::dashboard_web::DASHBOARD_CSP
        );
        match crate::dashboard_web::dashboard_asset(&path_only) {
            Some(asset) => {
                let cache = if asset.immutable {
                    "public, max-age=31536000, immutable"
                } else {
                    "no-store"
                };
                let headers = format!(
                    "cache-control: {cache}\r\nreferrer-policy: no-referrer\r\nx-content-type-options: nosniff\r\n{}",
                    crate::dashboard_web::DASHBOARD_CSP
                );
                write_asset(&mut stream, asset.content_type, asset.bytes, &headers).await;
            }
            None if path_only == "/iphone" || path_only == "/iphone/" => {
                write_text_h(
                    &mut stream,
                    503,
                    "text/html; charset=utf-8",
                    crate::dashboard_web::DASHBOARD_MISSING_HTML,
                    &headers,
                )
                .await;
            }
            None => {
                write_error(
                    &mut stream,
                    &ApiError::new("not_found", "Asset dashboard introuvable"),
                )
                .await;
            }
        }
        return;
    }
    let is_ws = head
        .headers
        .get("upgrade")
        .map(|v| v.eq_ignore_ascii_case("websocket"))
        .unwrap_or(false);
    if is_ws {
        if path_only != "/ws" {
            write_error(
                &mut stream,
                &ApiError::new("not_found", "Route WebSocket inconnue"),
            )
            .await;
            return;
        }
        // Auth par en-tête si présent : invalide = refus avant upgrade.
        let header_principal = match bearer(&head) {
            Some(token) => match state.auth.authenticate_reason(Some(&token), None) {
                Ok(p) => Some(p),
                Err((e, reason)) => {
                    log(&format!(
                        "refus WS auth en-tete depuis {}: {} ({})",
                        peer.ip(),
                        e.code,
                        reason
                    ));
                    write_error(&mut stream, &e).await;
                    return;
                }
            },
            None => None,
        };
        let prefixed = Prefixed {
            prefix: Cursor::new(head.raw.clone()),
            inner: stream,
        };
        let mut config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default();
        // Panneau étape 6 : contenu 512 Kio échappé JSON jusqu'à ~3 Mio ;
        // borne transport 4 Mio, borne applicative 64 Kio hors panel.*
        // appliquée dans ws_session avant désérialisation métier.
        config.max_message_size = Some(crate::panel::MAX_PANEL_FRAME_BYTES);
        config.max_frame_size = Some(crate::panel::MAX_PANEL_FRAME_BYTES);
        match tokio_tungstenite::accept_async_with_config(prefixed, Some(config)).await {
            Ok(ws) => ws_session(state, ws, peer, header_principal).await,
            Err(e) => log(&format!("WS handshake échoué depuis {}: {e}", peer.ip())),
        }
        return;
    }
    handle_http(&state, &mut stream, &head, &path_only, peer).await;
}

fn query_param(path: &str, key: &str) -> String {
    path.split('?')
        .nth(1)
        .unwrap_or("")
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.replace("%20", " ").replace('+', " "))
        .unwrap_or_default()
}

async fn handle_http<S: AsyncWrite + Unpin>(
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

async fn ws_session<S>(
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

async fn send_env<S>(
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

async fn send_error<S>(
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{AuthStore, Principal};
    use crate::hub::Hub;
    use crate::protocol::Envelope;
    use crate::store::{MemoryStore, Store};

    struct FailingProjectionStore;
    impl Store for FailingProjectionStore {
        fn append(&self, env: &mut Envelope) -> Result<u64, String> {
            env.seq = Some(1);
            Ok(1)
        }
        fn head_seq(&self) -> u64 {
            0
        }
        fn replay(&self, _since: u64, _limit: usize) -> Vec<Envelope> {
            vec![]
        }
        fn oldest_seq(&self) -> u64 {
            1
        }
        fn save_projection(&self, _name: &str, _value: &Value) -> Result<(), String> {
            Err("disque plein (test)".into())
        }
        fn load_projection(&self, _name: &str) -> Option<Value> {
            None
        }
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        static FIXTURE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "eve-core-{tag}-{}-{}-{}",
            std::process::id(),
            FIXTURE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn state_with(
        dir: &std::path::Path,
        export: std::path::PathBuf,
        store: Arc<dyn Store>,
    ) -> Arc<AppState> {
        let cfg = Config {
            port: 0,
            binds: vec!["127.0.0.1".parse().unwrap()],
            data_dir: dir.to_path_buf(),
            clients_file: dir.join("clients.json"),
            allow: vec![],
            origins: vec![],
            tls_cert: None,
            tls_key: None,
            heartbeat_ms: 200,
            v5_status: None,
            v5_chat: None,
            v5_commands: None,
            poll_ms: 100,
            registry_seed: None,
            v5_export_shadow: export,
            plans_snapshot: None,
            plans_files: vec![],
        };
        AppState::new(cfg, AuthStore::default(), Hub::new(store))
    }

    fn create_bob(state: &AppState) -> Result<Value, ApiError> {
        let principal = Principal {
            client_id: "agent-vm".into(),
            kind: "agent-vm".into(),
            scopes: vec!["admin".into()],
        };
        let peer: SocketAddr = "127.0.0.1:40000".parse().unwrap();
        state.apply_agent_command(
            &principal,
            peer,
            "agents.create",
            &json!({"agent_id": 1, "name": "Bob", "role": "coordinateur"}),
            "cmd-persist-1",
        )
    }

    #[test]
    fn cors_chat_echo_origine_allowlistee_seulement() {
        let allowed = vec!["http://tauri.localhost".to_string()];
        let cors = cors_headers(Some("http://tauri.localhost"), &allowed);
        assert!(cors.contains("access-control-allow-origin: http://tauri.localhost"));
        assert_eq!(cors_headers(Some("https://evil.example"), &allowed), "");
        assert_eq!(cors_headers(None, &allowed), "");
    }

    #[test]
    fn commande_ne_repond_pas_ok_si_export_echoue() {
        let dir = temp_dir("persist-export");
        // Parent de l'export = un fichier : écriture impossible.
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, "x").unwrap();
        let state = state_with(
            &dir,
            blocker.join("shadow.json"),
            Arc::new(MemoryStore::default()),
        );
        assert!(state.persist_registry().is_err());
        assert_eq!(create_bob(&state).unwrap_err().code, "internal");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn commande_ne_repond_pas_ok_si_projection_echoue() {
        let dir = temp_dir("persist-projection");
        let state = state_with(
            &dir,
            dir.join("status-source.core-shadow.json"),
            Arc::new(FailingProjectionStore),
        );
        let e = state.persist_registry().unwrap_err();
        assert!(e.contains("projection registry"), "{e}");
        assert_eq!(create_bob(&state).unwrap_err().code, "internal");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
