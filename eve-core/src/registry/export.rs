//! Historique, memoire par projet/repo et export v5.

use super::*;

impl Registry {
    pub fn history(&self, id: i64, project: &str, repo: &str) -> Value {
        let items: Vec<Value> = self
            .assignments
            .iter()
            .filter(|a| a.agent_id == id)
            .filter(|a| project.is_empty() || a.project_id == project)
            .filter(|a| repo.is_empty() || a.repo_id == repo)
            .map(|a| serde_json::to_value(a).unwrap_or(Value::Null))
            .collect();
        json!({"agent_id": id, "history": items})
    }
    pub fn project_agents(&self, project: &str) -> Value {
        let mut by_repo: HashMap<String, Vec<Value>> = HashMap::new();
        for a in self.assignments.iter().filter(|a| a.project_id == project) {
            let name = self
                .identity(a.agent_id)
                .map(|i| i.name.clone())
                .unwrap_or_default();
            by_repo.entry(a.repo_id.clone()).or_default().push(json!({
                "agent_id": a.agent_id, "name": name, "job": a.job, "status": a.status,
                "started_at": a.started_at, "ended_at": a.ended_at, "outcome": a.outcome,
            }));
        }
        json!({"project_id": project, "repos": by_repo})
    }
    pub fn memory_value(&self, id: i64) -> Option<Value> {
        let ident = self.identity(id)?;
        Some(json!({
            "agent_id": id, "name": ident.name, "role": ident.role, "directory": ident.directory,
            "entries": self.memory.get(&id.to_string()).cloned().unwrap_or_default(),
            "history": self.history(id, "", "")["history"],
        }))
    }
    /// Export compatible dossiers VM (PROFILE.md + HISTORY.md), historique
    /// séparé par projet/repo. Généré, jamais une source concurrente (D5/D7).
    pub fn memory_export(&self, id: i64) -> Option<Value> {
        let ident = self.identity(id)?;
        let entries = self
            .memory
            .get(&id.to_string())
            .cloned()
            .unwrap_or_default();
        let active = self.active(id);
        let lessons: Vec<&MemoryEntry> = entries.iter().filter(|e| e.kind == "lesson").collect();
        let mut profile = format!(
            "# Profil — ID {} — {} — {}\n\n- **ID** : {}\n- **Nom** : {}\n- **Rôle** : {}\n- **Dernière mise à jour** : {}\n\n## Spécialités émergentes\n\n{}\n\n## Habitudes et leçons\n\n{}\n\n## Affectation active\n\n{}\n",
            id, ident.name, ident.role, id, ident.name, ident.role, now_iso(),
            if lessons.is_empty() { "Aucune au départ.".into() } else { lessons.iter().map(|e| format!("- {}", e.text)).collect::<Vec<_>>().join("\n") },
            if lessons.is_empty() { "Aucune au départ.".into() } else { lessons.iter().map(|e| format!("- {}", e.text)).collect::<Vec<_>>().join("\n") },
            active.map(|a| format!("{} — {} ({}/{})", a.job, a.status, a.project_id, a.repo_id)).unwrap_or_else(|| "Aucune.".into()),
        );
        profile.push_str(&format!(
            "\nRuns enregistrés : {}\n",
            entries.iter().filter(|e| e.kind == "run").count()
        ));
        let section = |title: &str, kind: &str| -> String {
            let rows: Vec<String> = entries
                .iter()
                .filter(|e| e.kind == kind)
                .map(|e| format!("- [{}] ({}/{}) {}", e.ts, e.project_id, e.repo_id, e.text))
                .collect();
            format!(
                "\n## {title}\n\n{}\n",
                if rows.is_empty() {
                    "Vide pour l'instant.".into()
                } else {
                    rows.join("\n")
                }
            )
        };
        let mut history = format!(
            "# Historique — ID {} — {} — {}\n",
            id, ident.name, ident.role
        );
        history.push_str(&section("Runs", "run"));
        history.push_str(&section("Tâches faites", "task"));
        history.push_str(&section("Tâches déléguées", "delegation"));
        history.push_str(&section("Leçons", "lesson"));
        history.push_str("\n## Historique par projet/repo\n");
        let mut scopes: Vec<(String, String)> = Vec::new();
        for a in self.assignments.iter().filter(|a| a.agent_id == id) {
            let k = (a.project_id.clone(), a.repo_id.clone());
            if !scopes.contains(&k) {
                scopes.push(k);
            }
        }
        if scopes.is_empty() {
            history.push_str("\nVide pour l'instant : aucun projet ni repo.\n");
        }
        for (project, repo) in scopes {
            history.push_str(&format!("\n### {project} / {repo}\n\n"));
            for a in self
                .assignments
                .iter()
                .filter(|a| a.agent_id == id && a.project_id == project && a.repo_id == repo)
            {
                history.push_str(&format!(
                    "- [{} → {}] {} — {} {}\n",
                    a.started_at,
                    a.ended_at.clone().unwrap_or_else(|| "en cours".into()),
                    a.job,
                    a.outcome.clone().unwrap_or_else(|| a.status.clone()),
                    a.summary
                ));
            }
        }
        Some(json!({
            "agent_id": id, "directory": ident.directory,
            "profile_md": profile, "history_md": history,
        }))
    }
    /// Export compatibilité v5 (rollback §12) : affectations actives, ID
    /// conservés sans réattribution, progression = officielle Core.
    pub fn export_v5(&self) -> Value {
        let agents: Vec<Value> = self
            .assignments
            .iter()
            .filter(|a| a.ended_at.is_none())
            .map(|a| {
                let card = self.card(a.agent_id).unwrap_or(Value::Null);
                json!({
                    "name": self.identity(a.agent_id).map(|i| i.name.clone()).unwrap_or_default(),
                    "agent_id": a.agent_id,
                    "task": a.job,
                    "status": a.status,
                    "progress": card["progress_official_pct"].as_u64().map(|p| format!("{p} %")).unwrap_or_else(|| "—".into()),
                    "parent": a.parent_agent_id.and_then(|p| self.identity(p)).map(|i| i.name.clone()),
                    "kind": "agent",
                    "started_at": a.started_at,
                    "project_id": a.project_id,
                    "repo_id": a.repo_id,
                    // 3bis.6 : surface status-source/v5 synchronisee Core.
                    "identity_id": a.agent_id,
                    "family": card["family"],
                    "subcategory": card["subcategory"],
                    "specialty": card["specialty"],
                    "tags": card["tags"],
                    "skills": card["skills"],
                    "identity_loaded": card["identity_loaded"],
                    "injected_skills": card["injected_skills"],
                    "free": false,
                })
            })
            .collect();
        json!({
            "generated_at": now_iso(),
            "source": "eve-core-registry-export-v5-shadow",
            "agents": agents,
        })
    }
    pub fn remember_command(&mut self, id: &str, response: Value) {
        if id.is_empty() {
            return;
        }
        if !self.processed.contains_key(id) {
            self.processed_order.push(id.to_string());
        }
        self.processed.insert(id.to_string(), response);
        while self.processed_order.len() > 1000 {
            let old = self.processed_order.remove(0);
            self.processed.remove(&old);
        }
    }
}
