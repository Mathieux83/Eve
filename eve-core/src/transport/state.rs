//! Construction de l'etat applicatif (AppState::new).
use super::*;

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
        let mut run = RunExecutor::new(
            cfg.data_dir.join("run-shadow"),
            crate::run_executor::lanes_from_env(),
            hub.store().clone(),
        );
        // Pont lecture seule file Eve Run v5 : commandes agents en
        // direct sur le canal run (push), executor v5 inchange.
        run.set_v5_commands_path(v5_paths.commands.clone());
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
}
