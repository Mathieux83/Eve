//! Cartes agents et snapshot du registre pour les surfaces.

use super::*;

impl Registry {
    /// Carte complète §6.3 (jamais un diff partiel).
    pub fn card(&self, id: i64) -> Option<Value> {
        let ident = self.identity(id)?;
        let active = self.active(id);
        // Identité sans affectation active : pas de progression affichée,
        // même si des sous-workers la désignent comme parent (Eve ID 0).
        let (official, proven_w, total_w) = if active.is_some() {
            self.aggregate(id)
        } else {
            (None, 0, 0)
        };
        let parent = active.and_then(|a| a.parent_agent_id).and_then(|pid| {
            self.identity(pid)
                .map(|p| json!({"agent_id": p.agent_id, "name": p.name, "kind": p.category}))
        });
        let sub_workers: Vec<Value> = self
            .children(id)
            .iter()
            .filter_map(|cid| {
                let c = self.identity(*cid)?;
                let st = self
                    .active(*cid)
                    .map(|a| a.status.clone())
                    .unwrap_or_else(|| "idle".into());
                Some(json!({"agent_id": c.agent_id, "name": c.name, "status": st}))
            })
            .collect();
        Some(json!({
            "agent_id": ident.agent_id,
            "name": ident.name,
            "role": ident.role,
            "category": ident.category,
            "directory": ident.directory,
            "family": ident.family,
            "subcategory": ident.subcategory,
            "specialty": ident.specialty,
            "tags": ident.tags,
            "skills": ident.skills,
            "archived": ident.archived,
            "free": active.is_none() && !ident.archived,
            "identity_loaded": active.map(|a| a.spawn.is_some()).unwrap_or(false),
            "injected_skills": active.map(|a| a.injected_skills.clone()).unwrap_or_default(),
            "spawn": active.and_then(|a| a.spawn.clone()),
            "stage": active.map(|a| a.stage.clone()),
            "parent": parent,
            "job": active.map(|a| a.job.clone()),
            "task": active.map(|a| if a.task.is_empty() { a.job.clone() } else { a.task.clone() }),
            "task_id": active.map(|a| a.task_id.clone()),
            "assignment_id": active.map(|a| a.assignment_id.clone()),
            "status": active.map(|a| a.status.clone()).unwrap_or_else(|| "idle".into()),
            "status_reason": active.map(|a| a.status_reason.clone()).unwrap_or_default(),
            "progress_official_pct": official,
            "progress_own_pct": active.and_then(Self::own_official),
            "progress_estimate_pct": active.and_then(|a| a.estimate_pct),
            "progress_estimate_label": active.map(|a| if a.estimate_label.is_empty() { "estimation déclarée".to_string() } else { a.estimate_label.clone() }),
            "points_proven_weight": proven_w,
            "points_total_weight": total_w,
            "points": active.map(|a| serde_json::to_value(&a.points).unwrap_or(Value::Null)).unwrap_or(json!([])),
            "validated": active.map(|a| a.validated).unwrap_or(false),
            "frozen": active.map(|a| a.status == "blocked" || a.status == "failed").unwrap_or(false),
            "started_at": active.map(|a| a.started_at.clone()),
            "project_id": active.map(|a| a.project_id.clone()),
            "repo_id": active.map(|a| a.repo_id.clone()),
            "sub_workers": sub_workers,
            "sub_worker_count": sub_workers.len(),
            "coalesce_key": format!("agent-{id}"),
        }))
    }
    pub fn cards(&self) -> Vec<Value> {
        let mut ids: Vec<i64> = self.identities.iter().map(|i| i.agent_id).collect();
        ids.sort();
        ids.iter().filter_map(|id| self.card(*id)).collect()
    }
    /// Dernière affectation d'un agent (active ou clôturée), pour les
    /// événements delta : compteurs du jour et journal sans re-snapshot.
    pub fn latest_assignment(&self, id: i64) -> Value {
        self.assignments
            .iter()
            .rev()
            .find(|a| a.agent_id == id)
            .map(|a| serde_json::to_value(a).unwrap_or(Value::Null))
            .unwrap_or(Value::Null)
    }
    /// Entrées mémoire bornées d'un agent (journal réel, point 15).
    pub fn memory_entries(&self, id: i64) -> Value {
        let entries = self
            .memory
            .get(&id.to_string())
            .cloned()
            .unwrap_or_default();
        let start = entries.len().saturating_sub(50);
        serde_json::to_value(&entries[start..]).unwrap_or(json!([]))
    }
    pub fn snapshot(&self) -> Value {
        // Historique borné : compteurs Europe/Paris du jour et journal
        // agents lisent la même source que les cartes (spec R2/R5).
        let start = self.assignments.len().saturating_sub(500);
        let assignments: Vec<Value> = self.assignments[start..]
            .iter()
            .map(|a| serde_json::to_value(a).unwrap_or(Value::Null))
            .collect();
        let mut memory = serde_json::Map::new();
        for ident in &self.identities {
            let entries = self.memory_entries(ident.agent_id);
            if entries.as_array().map(|a| !a.is_empty()).unwrap_or(false) {
                memory.insert(ident.agent_id.to_string(), entries);
            }
        }
        json!({
            "source": "eve-core-registry",
            "agents": self.cards(),
            "assignments": assignments,
            "memory": Value::Object(memory),
            "identities_total": self.identities.len(),
            "divergences": self.divergences,
        })
    }
}
