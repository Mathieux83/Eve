//! Plans live (étape 4, plan §5.3/§8) : modèle plan/étape/point,
//! dépendances, liens agent/tâche, progression officielle calculée depuis
//! les points prouvés uniquement, import instantané + fichiers markdown en
//! double lecture (jamais de perte d'état live, écarts expliqués), export
//! markdown, rétention 30 jours des plans finis. Journal + projection via
//! le seam `Store` (transport) : ce module est le domaine pur.
use crate::protocol::{now_iso, ApiError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};

pub const CHANNEL: &str = "plans";
pub const RETENTION_DAYS: i64 = 30;
const STATUSES: &[&str] = &[
    "a_faire",
    "en_cours",
    "actif",
    "bloque",
    "parque",
    "termine",
    "a_trancher",
    "en_attente_decision",
    "failed",
];
const KINDS: &[&str] = &["plan", "etape", "point"];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PlanNode {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub kind: String, // plan | etape | point
    pub title: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    /// Dépendance en texte libre (instantané historique), conservée telle quelle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dependency: Option<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default = "default_weight")]
    pub weight: u32,
    /// Preuve vérifiable d'un point terminé ; sans elle, il ne compte pas
    /// dans la progression officielle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<String>,
    /// Estimation déclarée 0-99, jamais agrégée dans l'officielle (§10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_progress_pct: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_updated_at: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    #[serde(default)]
    pub position: i64,
}
fn default_weight() -> u32 {
    1
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Plans {
    pub nodes: BTreeMap<String, PlanNode>,
    #[serde(default)]
    pub processed: HashMap<String, Value>,
    #[serde(default)]
    pub processed_order: Vec<String>,
    /// Clés d'import (source + hash du contenu) déjà appliquées : idempotence.
    #[serde(default)]
    pub imports: HashSet<String>,
}

fn bad(msg: &str) -> ApiError {
    ApiError::new("validation_failed", msg)
}
fn opt_str(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(|x| x.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 160
        && id.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}
pub fn slugify(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let c = match c {
            'à' | 'á' | 'â' | 'ä' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ÿ' => 'y',
            'À' | 'Á' | 'Â' | 'Ä' => 'a',
            'È' | 'É' | 'Ê' | 'Ë' => 'e',
            'Î' | 'Ï' => 'i',
            'Ô' | 'Ö' => 'o',
            'Ù' | 'Û' | 'Ü' => 'u',
            'Ç' => 'c',
            other => other.to_ascii_lowercase(),
        };
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 80 {
            break;
        }
    }
    out.trim_matches('-').to_string()
}
fn normalize_kind(raw: &str) -> Option<&'static str> {
    match raw.trim().to_lowercase().as_str() {
        "plan" => Some("plan"),
        "etape" | "étape" | "stage" | "step" => Some("etape"),
        "point" | "task" | "tache" | "tâche" => Some("point"),
        _ => None,
    }
}

impl Plans {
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

    fn children_of(&self, id: &str) -> Vec<&PlanNode> {
        let mut kids: Vec<&PlanNode> = self
            .nodes
            .values()
            .filter(|n| n.parent_id.as_deref() == Some(id))
            .collect();
        kids.sort_by(|a, b| a.position.cmp(&b.position).then(a.id.cmp(&b.id)));
        kids
    }
    fn roots(&self) -> Vec<&PlanNode> {
        let mut roots: Vec<&PlanNode> = self
            .nodes
            .values()
            .filter(|n| n.parent_id.is_none())
            .collect();
        roots.sort_by(|a, b| a.position.cmp(&b.position).then(a.id.cmp(&b.id)));
        roots
    }
    fn root_of(&self, id: &str) -> Option<String> {
        let mut cur = self.nodes.get(id)?;
        for _ in 0..64 {
            match &cur.parent_id {
                None => return Some(cur.id.clone()),
                Some(p) => cur = self.nodes.get(p)?,
            }
        }
        None
    }
    /// (prouvés, terminés non prouvés, totaux) pondérés des descendants
    /// points ; un point se compte lui-même. Prouvé = terminé + preuve.
    /// Terminé importé sans preuve (R4) : compté à part, jamais dans
    /// l'officielle, affiché « Terminé (non prouvé) ».
    fn progress_counts(&self, node: &PlanNode) -> (u64, u64, u64) {
        if node.kind == "point" {
            let kids = self.children_of(&node.id);
            if kids.is_empty() {
                let w = node.weight as u64;
                let has_proof = node.proof.as_deref().is_some_and(|p| !p.trim().is_empty());
                return match (node.status.as_str(), has_proof) {
                    ("termine", true) => (w, 0, w),
                    ("termine", false) => (0, w, w),
                    _ => (0, 0, w),
                };
            }
            // Point parent de sous-points : seuls les sous-points comptent.
            return kids.iter().fold((0, 0, 0), |(p, u, t), k| {
                let (kp, ku, kt) = self.progress_counts(k);
                (p + kp, u + ku, t + kt)
            });
        }
        self.children_of(&node.id)
            .iter()
            .fold((0, 0, 0), |(p, u, t), k| {
                let (kp, ku, kt) = self.progress_counts(k);
                (p + kp, u + ku, t + kt)
            })
    }
    /// Nœud « terminé » sans preuve propre et sans points tous prouvés :
    /// distinct visuellement, jamais pastille verte (R4).
    fn done_unproven(&self, node: &PlanNode) -> bool {
        if node.status != "termine" || node.proof.as_deref().is_some_and(|p| !p.trim().is_empty()) {
            return false;
        }
        let (proven, _, total) = self.progress_counts(node);
        !(total > 0 && proven >= total)
    }
    /// Statut effectif affiche, derive des points prouves : parent
    /// a_faire/en_cours/actif tous points prouves => termine ; a_faire
    /// partiellement prouve => en_cours. Les statuts explicites (bloque,
    /// parque, a_trancher, failed, en_attente_decision, termine) sont
    /// preserves. Le statut stocke n'est jamais modifie : seule la vue
    /// (et le filtre list, aligne dessus) derive.
    fn effective_status(status: &str, proven: u64, total: u64) -> &str {
        match status {
            "a_faire" | "en_cours" | "actif" if total > 0 && proven >= total => "termine",
            "a_faire" if proven > 0 => "en_cours",
            other => other,
        }
    }
    fn node_view(&self, node: &PlanNode, tree: bool) -> Value {
        let (proven, unproven, total) = self.progress_counts(node);
        let pct = if total == 0 {
            Value::Null
        } else if proven >= total {
            json!(100)
        } else {
            json!(((100 * proven) / total).min(99))
        };
        let mut view = serde_json::to_value(node).unwrap_or(Value::Null);
        if let Some(obj) = view.as_object_mut() {
            obj.insert(
                "status".into(),
                json!(Self::effective_status(&node.status, proven, total)),
            );
            obj.insert("progress_official_pct".into(), pct);
            obj.insert("proven_points".into(), json!(proven));
            obj.insert("unproven_points".into(), json!(unproven));
            obj.insert("done_unproven".into(), json!(self.done_unproven(node)));
            obj.insert("total_points".into(), json!(total));
            obj.insert("root_id".into(), json!(self.root_of(&node.id)));
            if tree {
                let kids: Vec<Value> = self
                    .children_of(&node.id)
                    .iter()
                    .map(|k| self.node_view(k, true))
                    .collect();
                obj.insert("children".into(), json!(kids));
            }
        }
        view
    }
    pub fn snapshot(&self) -> Value {
        json!({
            "source": "eve-core-plans",
            "generated_at": now_iso(),
            "retention_days": RETENTION_DAYS,
            "plans": self.roots().iter().map(|r| self.node_view(r, true)).collect::<Vec<_>>(),
            "nodes": self.nodes.values().map(|n| self.node_view(n, false)).collect::<Vec<_>>(),
            "counts": {
                "plans": self.roots().len(),
                "nodes": self.nodes.len(),
                "etapes": self.nodes.values().filter(|n| n.kind == "etape").count(),
                "points": self.nodes.values().filter(|n| n.kind == "point").count(),
            },
        })
    }
    pub fn list(&self, project: &str, status: &str, q: &str, cursor: &str, limit: usize) -> Value {
        let q = q.to_lowercase();
        let mut nodes: Vec<Value> = self
            .nodes
            .values()
            .filter(|n| cursor.is_empty() || n.id.as_str() > cursor)
            .filter(|n| project.is_empty() || n.project_id.as_deref() == Some(project))
            .filter(|n| {
                if status.is_empty() {
                    return true;
                }
                let (proven, _, total) = self.progress_counts(n);
                Self::effective_status(&n.status, proven, total) == status
            })
            .filter(|n| {
                q.is_empty()
                    || n.title.to_lowercase().contains(&q)
                    || n.id.contains(&q)
                    || n.description
                        .as_deref()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&q)
            })
            .map(|n| self.node_view(n, false))
            .collect();
        let next_cursor = if nodes.len() > limit {
            nodes.truncate(limit);
            nodes
                .last()
                .and_then(|n| n["id"].as_str().map(|s| s.to_string()))
        } else {
            None
        };
        let mut snap = self.snapshot();
        snap["nodes"] = json!(nodes);
        snap["next_cursor"] = json!(next_cursor);
        snap
    }
    pub fn tree(&self, id: &str) -> Option<Value> {
        self.nodes.get(id).map(|n| self.node_view(n, true))
    }
    pub fn project_plans(&self, project: &str) -> Value {
        let plans: Vec<Value> = self
            .roots()
            .iter()
            .filter(|r| r.project_id.as_deref() == Some(project))
            .map(|r| self.node_view(r, true))
            .collect();
        json!({ "source": "eve-core-plans", "project_id": project, "plans": plans,
                "generated_at": now_iso() })
    }

    fn validate_graph(&self) -> Result<(), ApiError> {
        for node in self.nodes.values() {
            if let Some(parent) = &node.parent_id {
                if parent == &node.id || !self.nodes.contains_key(parent) {
                    return Err(bad("parent_id inconnu ou auto-référent")
                        .with_details(json!({"id": node.id, "parent_id": parent})));
                }
            }
            for dep in &node.depends_on {
                if dep == &node.id || !self.nodes.contains_key(dep) {
                    return Err(bad("depends_on inconnu ou auto-référent")
                        .with_details(json!({"id": node.id, "depends_on": dep})));
                }
            }
            // Cycle parent ou dépendances (DFS borné).
            let mut seen = HashSet::new();
            let mut cur = node;
            loop {
                if !seen.insert(cur.id.clone()) {
                    return Err(
                        bad("cycle dans l'arbre des plans").with_details(json!({"id": node.id}))
                    );
                }
                match &cur.parent_id {
                    Some(p) => cur = &self.nodes[p],
                    None => break,
                }
            }
        }
        // Cycle de dépendances.
        fn visit(
            id: &str,
            nodes: &BTreeMap<String, PlanNode>,
            state: &mut HashMap<String, u8>,
        ) -> Result<(), ApiError> {
            match state.get(id).copied().unwrap_or(0) {
                1 => return Err(bad("cycle de dépendances").with_details(json!({"id": id}))),
                2 => return Ok(()),
                _ => {}
            }
            state.insert(id.to_string(), 1);
            if let Some(node) = nodes.get(id) {
                for dep in &node.depends_on {
                    visit(dep, nodes, state)?;
                }
            }
            state.insert(id.to_string(), 2);
            Ok(())
        }
        let mut state = HashMap::new();
        for id in self.nodes.keys() {
            visit(id, &self.nodes, &mut state)?;
        }
        Ok(())
    }

    fn node_from_payload(
        &self,
        payload: &Value,
        existing: Option<&PlanNode>,
        require_proof: bool,
    ) -> Result<PlanNode, ApiError> {
        let id = opt_str(payload, "id").ok_or_else(|| bad("id requis"))?;
        if !valid_id(&id) {
            return Err(bad("id invalide (slug [a-z0-9._-])"));
        }
        let title = opt_str(payload, "title")
            .or_else(|| existing.map(|e| e.title.clone()))
            .ok_or_else(|| bad("title requis"))?;
        if title.chars().count() > 300 {
            return Err(bad("title trop long"));
        }
        let kind_raw = opt_str(payload, "kind")
            .or_else(|| existing.map(|e| e.kind.clone()))
            .unwrap_or_else(|| "point".into());
        let kind =
            normalize_kind(&kind_raw).ok_or_else(|| bad("kind inconnu (plan|etape|point)"))?;
        let status = opt_str(payload, "status")
            .or_else(|| existing.map(|e| e.status.clone()))
            .unwrap_or_else(|| "a_faire".into());
        if !STATUSES.contains(&status.as_str()) {
            return Err(
                bad("status inconnu").with_details(json!({"status": status, "allowed": STATUSES}))
            );
        }
        let proof = opt_str(payload, "proof").or_else(|| existing.and_then(|e| e.proof.clone()));
        if require_proof && status == "termine" && proof.is_none() {
            return Err(ApiError::new(
                "proof_missing",
                "Un nœud terminé exige une preuve vérifiable (proof)",
            ));
        }
        let weight = payload
            .get("weight")
            .and_then(|v| v.as_u64())
            .map(|w| w as u32)
            .or_else(|| existing.map(|e| e.weight))
            .unwrap_or(1);
        if !(1..=100).contains(&weight) {
            return Err(bad("weight hors 1..100"));
        }
        let declared = payload
            .get("declared_progress_pct")
            .and_then(|v| v.as_u64())
            .map(|w| w as u32)
            .or_else(|| existing.and_then(|e| e.declared_progress_pct));
        if declared.is_some_and(|d| d > 99) {
            return Err(bad("declared_progress_pct hors 0..99"));
        }
        let agent_id = payload
            .get("agent_id")
            .and_then(|v| v.as_i64())
            .or_else(|| existing.and_then(|e| e.agent_id));
        if agent_id.is_some_and(|a| !(0..=60).contains(&a)) {
            return Err(ApiError::new(
                "id_out_of_range",
                "agent_id hors registre 0..60",
            ));
        }
        let depends_on: Vec<String> = match payload.get("depends_on") {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect(),
            _ => existing.map(|e| e.depends_on.clone()).unwrap_or_default(),
        };
        let now = now_iso();
        let finished_at = if status == "termine" {
            opt_str(payload, "finished_at")
                .or_else(|| existing.and_then(|e| e.finished_at.clone()))
                .or_else(|| Some(now.clone()))
        } else {
            None
        };
        Ok(PlanNode {
            id,
            title,
            kind: kind.to_string(),
            status,
            parent_id: opt_str(payload, "parent_id")
                .or_else(|| existing.and_then(|e| e.parent_id.clone())),
            project_id: opt_str(payload, "project_id")
                .or_else(|| existing.and_then(|e| e.project_id.clone())),
            description: opt_str(payload, "description")
                .or_else(|| existing.and_then(|e| e.description.clone())),
            priority: opt_str(payload, "priority")
                .or_else(|| existing.and_then(|e| e.priority.clone())),
            dependency: opt_str(payload, "dependency")
                .or_else(|| existing.and_then(|e| e.dependency.clone())),
            depends_on,
            agent_id,
            task_id: opt_str(payload, "task_id")
                .or_else(|| existing.and_then(|e| e.task_id.clone())),
            weight,
            proof,
            declared_progress_pct: declared,
            progress_note: opt_str(payload, "progress_note")
                .or_else(|| opt_str(payload, "progress"))
                .or_else(|| existing.and_then(|e| e.progress_note.clone())),
            source: opt_str(payload, "source").or_else(|| existing.and_then(|e| e.source.clone())),
            source_updated_at: opt_str(payload, "source_updated_at")
                .or_else(|| opt_str(payload, "updated"))
                .or_else(|| existing.and_then(|e| e.source_updated_at.clone())),
            created_at: existing
                .map(|e| e.created_at.clone())
                .unwrap_or_else(|| now.clone()),
            updated_at: now,
            finished_at,
            position: payload
                .get("position")
                .and_then(|v| v.as_i64())
                .or_else(|| existing.map(|e| e.position))
                .unwrap_or(0),
        })
    }

    /// Commande domaine. Retourne (id du nœud touché, type d'événement).
    pub fn apply(
        &mut self,
        typ: &str,
        payload: &Value,
    ) -> Result<(String, &'static str), ApiError> {
        match typ {
            "plans.upsert_node" => {
                let id = opt_str(payload, "id").ok_or_else(|| bad("id requis"))?;
                let mut next = self.clone();
                let node = next.node_from_payload(payload, next.nodes.get(&id), true)?;
                next.nodes.insert(id.clone(), node);
                next.validate_graph()?;
                *self = next;
                Ok((id, "plans.node_changed"))
            }
            "plans.set_status" => {
                let id = opt_str(payload, "id").ok_or_else(|| bad("id requis"))?;
                let existing = self.nodes.get(&id)
                    .ok_or_else(|| ApiError::new("not_found", "Nœud de plan inconnu"))?.clone();
                let mut merged = serde_json::to_value(&existing).unwrap_or(json!({}));
                if let Some(obj) = merged.as_object_mut() {
                    for key in ["status", "proof", "declared_progress_pct"] {
                        if let Some(v) = payload.get(key) { obj.insert(key.into(), v.clone()); }
                    }
                }
                let mut next = self.clone();
                let node = next.node_from_payload(&merged, Some(&existing), true)?;
                next.nodes.insert(id.clone(), node);
                next.validate_graph()?;
                *self = next;
                Ok((id, "plans.node_changed"))
            }
            "plans.link" => {
                let id = opt_str(payload, "id").ok_or_else(|| bad("id requis"))?;
                let existing = self.nodes.get(&id)
                    .ok_or_else(|| ApiError::new("not_found", "Nœud de plan inconnu"))?.clone();
                let mut merged = serde_json::to_value(&existing).unwrap_or(json!({}));
                if let Some(obj) = merged.as_object_mut() {
                    for key in ["depends_on", "agent_id", "task_id", "parent_id"] {
                        if let Some(v) = payload.get(key) { obj.insert(key.into(), v.clone()); }
                    }
                }
                let mut next = self.clone();
                let node = next.node_from_payload(&merged, Some(&existing), false)?;
                next.nodes.insert(id.clone(), node);
                next.validate_graph()?;
                *self = next;
                Ok((id, "plans.node_changed"))
            }
            _ => Err(bad("Type de commande plans inconnu")
                .with_details(json!({"type": typ, "allowed": ["plans.upsert_node", "plans.set_status", "plans.link", "plans.import"]}))),
        }
    }

    fn flatten(
        &self,
        items: &[Value],
        parent: Option<&str>,
        depth: usize,
        source: &str,
        project: Option<&str>,
        out: &mut Vec<Value>,
    ) -> Result<(), ApiError> {
        for (i, item) in items.iter().enumerate() {
            let mut node = item.clone();
            let obj = node
                .as_object_mut()
                .ok_or_else(|| bad("nœud importé illisible"))?;
            let children = obj.remove("children");
            if !obj.contains_key("kind") {
                obj.insert("kind".into(), json!(KINDS[depth.min(2)]));
            }
            if let Some(p) = parent {
                obj.entry("parent_id").or_insert(json!(p));
            }
            obj.entry("source").or_insert(json!(source));
            if let Some(p) = project {
                obj.entry("project_id").or_insert(json!(p));
            }
            obj.entry("position").or_insert(json!(i as i64));
            let id = opt_str(&node, "id").ok_or_else(|| bad("id requis à l'import"))?;
            let child_project = opt_str(&node, "project_id");
            out.push(node);
            if let Some(Value::Array(kids)) = children {
                self.flatten(
                    &kids,
                    Some(&id),
                    depth + 1,
                    source,
                    child_project.as_deref().or(project),
                    out,
                )?;
            }
        }
        Ok(())
    }

    /// Import double lecture : ajoute les absents, complète les champs vides,
    /// ne remplace jamais statut/titre/parent live (écarts rapportés).
    pub fn import_nodes(
        &mut self,
        source: &str,
        items: &[Value],
        project: Option<&str>,
    ) -> Result<Value, ApiError> {
        let mut flat = Vec::new();
        self.flatten(items, None, 0, source, project, &mut flat)?;
        let canonical = serde_json::to_string(&flat).unwrap_or_default();
        let key = format!(
            "v2:{}:{}:{:x}",
            source,
            project.unwrap_or(""),
            Sha256::digest(canonical.as_bytes())
        );
        if self.imports.contains(&key) {
            return Ok(json!({"ok": true, "source": source, "replayed": true,
                             "added": 0, "updated": 0, "divergences": []}));
        }
        let mut ids = HashSet::new();
        for item in &flat {
            let id = opt_str(item, "id").unwrap_or_default();
            if !ids.insert(id.clone()) {
                return Err(bad("id dupliqué dans l'import").with_details(json!({"id": id})));
            }
        }
        let mut next = self.clone();
        let (mut added, mut updated) = (0usize, 0usize);
        let mut divergences = Vec::new();
        for item in &flat {
            let id = opt_str(item, "id").unwrap_or_default();
            match next.nodes.get(&id).cloned() {
                None => {
                    // Import historique : terminé sans preuve accepté, non prouvé.
                    let node = next.node_from_payload(item, None, false)?;
                    next.nodes.insert(id, node);
                    added += 1;
                }
                Some(existing) => {
                    for field in ["status", "title"] {
                        let imported = item.get(field).and_then(|v| v.as_str());
                        let live = match field {
                            "status" => Some(existing.status.as_str()),
                            "title" => Some(existing.title.as_str()),
                            "kind" => Some(existing.kind.as_str()),
                            _ => existing.parent_id.as_deref(),
                        };
                        if let (Some(i), Some(l)) = (imported, live) {
                            if i != l {
                                divergences.push(json!({"id": id, "field": field,
                                    "live": l, "imported": i, "kept": "live"}));
                            }
                        }
                    }
                    // Structure source (kind + parent) corrigible a l'import,
                    // rapportee ; statut/titre live jamais ecrases.
                    if let Some(imported_parent) = item.get("parent_id").and_then(|v| v.as_str()) {
                        if existing.parent_id.as_deref() != Some(imported_parent) {
                            divergences.push(json!({"id": id, "field": "parent_id",
                                "live": existing.parent_id, "imported": imported_parent,
                                "kept": "imported"}));
                        }
                    }
                    if let Some(imported_kind) = item.get("kind").and_then(|v| v.as_str()) {
                        if imported_kind != existing.kind {
                            divergences.push(json!({"id": id, "field": "kind",
                                "live": existing.kind, "imported": imported_kind, "kept": "imported"}));
                        }
                    }
                    let mut merged = serde_json::to_value(&existing).unwrap_or(json!({}));
                    let mut changed = item
                        .get("kind")
                        .and_then(|v| v.as_str())
                        .is_some_and(|k| k != existing.kind)
                        || item
                            .get("parent_id")
                            .and_then(|v| v.as_str())
                            .is_some_and(|par| existing.parent_id.as_deref() != Some(par));
                    if changed {
                        if let Some(obj) = merged.as_object_mut() {
                            if item.get("kind").is_some() {
                                obj.insert("kind".into(), item["kind"].clone());
                            }
                            if item.get("parent_id").is_some() {
                                obj.insert("parent_id".into(), item["parent_id"].clone());
                            }
                        }
                    }
                    if let Some(obj) = merged.as_object_mut() {
                        for field in [
                            "description",
                            "priority",
                            "dependency",
                            "proof",
                            "progress_note",
                            "source",
                            "source_updated_at",
                            "project_id",
                            "task_id",
                        ] {
                            let empty = obj.get(field).is_none_or(|v| v.is_null());
                            if empty {
                                if let Some(v) = item.get(field).filter(|v| !v.is_null()) {
                                    obj.insert(field.into(), v.clone());
                                    changed = true;
                                }
                            }
                        }
                        if obj.get("agent_id").is_none_or(|v| v.is_null()) {
                            if let Some(v) = item.get("agent_id").filter(|v| !v.is_null()) {
                                obj.insert("agent_id".into(), v.clone());
                                changed = true;
                            }
                        }
                        if let Some(Value::Array(deps)) = item.get("depends_on") {
                            let mut cur: Vec<String> = obj
                                .get("depends_on")
                                .and_then(|v| v.as_array())
                                .map(|a| {
                                    a.iter()
                                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                                        .collect()
                                })
                                .unwrap_or_default();
                            for d in deps.iter().filter_map(|x| x.as_str()) {
                                if !cur.iter().any(|c| c == d) {
                                    cur.push(d.to_string());
                                    changed = true;
                                }
                            }
                            obj.insert("depends_on".into(), json!(cur));
                        }
                    }
                    if changed {
                        let node = next.node_from_payload(&merged, Some(&existing), false)?;
                        next.nodes.insert(id, node);
                        updated += 1;
                    }
                }
            }
        }
        next.validate_graph()?;
        next.imports.insert(key);
        *self = next;
        Ok(json!({"ok": true, "source": source, "replayed": false,
                  "added": added, "updated": updated, "divergences": divergences,
                  "nodes_total": self.nodes.len()}))
    }

    pub fn import_markdown(
        &mut self,
        source: &str,
        content: &str,
        project: Option<&str>,
    ) -> Result<Value, ApiError> {
        let nodes = parse_markdown(source, content, project);
        if nodes.is_empty() {
            return Err(bad("Aucun nœud lisible dans le markdown"));
        }
        self.import_nodes(source, &nodes, project)
    }

    pub fn export_markdown(&self, id: &str) -> Option<String> {
        let root = self.nodes.get(id)?;
        let mut out = String::new();
        self.export_node(root, 1, &mut out);
        Some(out)
    }
    fn export_node(&self, node: &PlanNode, depth: usize, out: &mut String) {
        let (proven, _unproven, total) = self.progress_counts(node);
        let pct = if total == 0 {
            "—".to_string()
        } else if proven >= total {
            "100".into()
        } else {
            format!("{}", ((100 * proven) / total).min(99))
        };
        out.push_str(&format!(
            "{} {} — {} ({} %, {}/{} points prouvés)\n\n",
            "#".repeat(depth.min(6)),
            node.title,
            node.status,
            pct,
            proven,
            total
        ));
        out.push_str(&format!(
            "- id : `{}` · kind : {} · statut : {}\n",
            node.id, node.kind, node.status
        ));
        if let Some(p) = &node.project_id {
            out.push_str(&format!("- projet : {p}\n"));
        }
        if let Some(a) = node.agent_id {
            out.push_str(&format!("- agent : {a}\n"));
        }
        if let Some(t) = &node.task_id {
            out.push_str(&format!("- tâche : {t}\n"));
        }
        if !node.depends_on.is_empty() {
            out.push_str(&format!("- dépend de : {}\n", node.depends_on.join(", ")));
        }
        if let Some(d) = &node.dependency {
            out.push_str(&format!("- dépendance : {d}\n"));
        }
        if let Some(p) = &node.proof {
            out.push_str(&format!("- preuve : {p}\n"));
        }
        if let Some(s) = &node.source {
            out.push_str(&format!("- source : {s}\n"));
        }
        if let Some(d) = &node.description {
            out.push_str(&format!("\n{d}\n"));
        }
        out.push('\n');
        for kid in self.children_of(&node.id) {
            self.export_node(kid, depth + 1, out);
        }
    }

    /// Rétention : plans racines terminés depuis plus de 30 jours purgés
    /// (avec leurs descendants). Retourne les ids racines purgés.
    pub fn purge_finished(&mut self, now: &str) -> Vec<String> {
        let Some(now_dt) = parse_dt(now) else {
            return Vec::new();
        };
        let cutoff = now_dt - chrono::Duration::days(RETENTION_DAYS);
        let doomed_roots: Vec<String> = self
            .roots()
            .iter()
            .filter(|r| r.status == "termine")
            .filter(|r| {
                r.finished_at
                    .as_deref()
                    .and_then(parse_dt)
                    .is_some_and(|f| f < cutoff)
            })
            .map(|r| r.id.clone())
            .collect();
        if doomed_roots.is_empty() {
            return Vec::new();
        }
        let doomed: HashSet<String> = self
            .nodes
            .keys()
            .filter(|id| self.root_of(id).is_some_and(|r| doomed_roots.contains(&r)))
            .cloned()
            .collect();
        self.nodes.retain(|id, _| !doomed.contains(id));
        doomed_roots
    }
}

fn parse_dt(raw: &str) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    chrono::DateTime::parse_from_rfc3339(raw).ok().or_else(|| {
        chrono::NaiveDate::parse_from_str(raw.get(..10)?, "%Y-%m-%d")
            .ok()
            .and_then(|d| d.and_hms_opt(0, 0, 0))
            .map(|dt| {
                chrono::DateTime::from_naive_utc_and_offset(
                    dt,
                    chrono::FixedOffset::east_opt(0).unwrap(),
                )
            })
    })
}

/// Markdown fichier plan : `#` plan, `##` étape, `###`+ point,
/// `- Point X : …` et cases à cocher sous l'étape courante.
pub fn parse_markdown(source: &str, content: &str, project: Option<&str>) -> Vec<Value> {
    let stem = source
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(source)
        .trim_end_matches(".md");
    let root_id = slugify(stem);
    let mut nodes: Vec<Value> = Vec::new();
    let mut used: HashSet<String> = HashSet::new();
    let mut current_etape: Option<String> = None;
    let mut root_seen = false;
    let mut position = 0i64;
    let unique = |base: String, used: &mut HashSet<String>| -> String {
        let mut id = if base.is_empty() {
            "noeud".into()
        } else {
            base
        };
        let mut n = 2;
        while used.contains(&id) {
            id = format!(
                "{}-{n}",
                id.trim_end_matches(|c: char| c.is_ascii_digit() || c == '-')
            );
            n += 1;
        }
        used.insert(id.clone());
        id
    };
    for line in content.lines() {
        let line = line.trim_end();
        let trimmed = line.trim();
        if let Some(title) = trimmed.strip_prefix("# ").filter(|_| !root_seen) {
            root_seen = true;
            let id = unique(root_id.clone(), &mut used);
            nodes.push(json!({"id": id, "kind": "plan", "title": title.trim(),
                "status": "actif", "source": source, "project_id": project, "position": 0}));
            continue;
        }
        if !root_seen {
            continue;
        }
        let heading = |prefix: &str| trimmed.strip_prefix(prefix).map(|t| t.trim().to_string());
        if let Some(title) = heading("## ") {
            let id = unique(format!("{}-{}", root_id, slugify(&title)), &mut used);
            position += 1;
            nodes.push(json!({"id": id.clone(), "kind": "etape", "title": title,
                "status": "a_faire", "parent_id": root_id, "source": source,
                "project_id": project, "position": position}));
            current_etape = Some(id);
            continue;
        }
        // ### Etape X (plan pyramidal) = etape, pas point.
        if let Some(title) =
            heading("### ").filter(|t| t.starts_with("\u{00c9}tape") || t.starts_with("Etape"))
        {
            let id = unique(format!("{}-{}", root_id, slugify(&title)), &mut used);
            position += 1;
            nodes.push(json!({"id": id.clone(), "kind": "etape", "title": title,
                "status": "a_faire", "parent_id": root_id, "source": source,
                "project_id": project, "position": position}));
            current_etape = Some(id);
            continue;
        }
        let point_title = heading("### ").or_else(|| heading("#### ")).or_else(|| {
            let bullet = trimmed
                .strip_prefix("- ")
                .or_else(|| trimmed.strip_prefix("* "))?;
            if bullet.starts_with("Point ")
                || bullet.starts_with("[ ]")
                || bullet.starts_with("[x]")
            {
                Some(bullet.to_string())
            } else {
                None
            }
        });
        if let Some(raw) = point_title {
            let (done, title) = if let Some(t) = raw.strip_prefix("[x] ") {
                (true, t.trim().to_string())
            } else if let Some(t) = raw.strip_prefix("[ ] ") {
                (false, t.trim().to_string())
            } else {
                (false, raw)
            };
            if title.is_empty() {
                continue;
            }
            // Bullet fichier plan parfois tres long : titre borne, texte
            // complet conserve en description (aucune perte).
            let (title, description) = if title.chars().count() > 300 {
                let short: String = title.chars().take(297).collect();
                (format!("{short}..."), Some(title))
            } else {
                (title, None)
            };
            let id = unique(format!("{}-{}", root_id, slugify(&title)), &mut used);
            position += 1;
            let mut node = json!({"id": id, "kind": "point", "title": title,
                "status": if done { "termine" } else { "a_faire" },
                "parent_id": current_etape.clone().unwrap_or_else(|| root_id.clone()),
                "source": source, "project_id": project, "position": position});
            // R4 : une case cochée importée n'est pas une preuve. Le point
            // reste « terminé (non prouvé) », hors progression officielle,
            // jusqu'à preuve vérifiable rattachée par commande.
            if let Some(d) = description {
                node["description"] = json!(d);
            }
            nodes.push(node);
        }
    }
    nodes
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn progression_officielle_points_prouves_seulement() {
        let mut plans = Plans::default();
        plans
            .import_nodes(
                "instantane",
                &[json!({
                "id": "p", "title": "P", "status": "en_cours", "children": [
                    {"id": "e", "title": "E", "status": "en_cours", "children": [
                        {"id": "a", "title": "A", "status": "termine", "proof": "tests verts"},
                        {"id": "b", "title": "B", "status": "termine"},
                        {"id": "c", "title": "C", "status": "en_cours", "declared_progress_pct": 99}
                    ]}]})],
                None,
            )
            .unwrap();
        let tree = plans.tree("p").unwrap();
        assert_eq!(tree["progress_official_pct"], 33);
        assert_eq!(tree["proven_points"], 1);
        assert_eq!(tree["unproven_points"], 1);
        assert_eq!(tree["total_points"], 3);
        let etape = &tree["children"][0];
        assert_eq!(etape["children"][0]["done_unproven"], false);
        assert_eq!(etape["children"][1]["done_unproven"], true);
        assert_eq!(etape["done_unproven"], false);
    }
    #[test]
    fn import_idempotent_et_double_lecture_sans_perte() {
        let mut plans = Plans::default();
        let nodes = vec![json!({"id": "p", "title": "P", "status": "actif"})];
        assert_eq!(plans.import_nodes("src", &nodes, None).unwrap()["added"], 1);
        assert_eq!(
            plans.import_nodes("src", &nodes, None).unwrap()["replayed"],
            true
        );
        plans
            .apply(
                "plans.set_status",
                &json!({"id": "p", "status": "en_cours"}),
            )
            .unwrap();
        let report = plans
            .import_nodes(
                "src",
                &[json!({"id": "p", "title": "P", "status": "parque"})],
                None,
            )
            .unwrap();
        assert_eq!(report["divergences"].as_array().unwrap().len(), 1);
        assert_eq!(plans.tree("p").unwrap()["status"], "en_cours");
    }
    #[test]
    fn markdown_etapes_points_et_export() {
        let mut plans = Plans::default();
        let md =
            "# Plan X\n\n## Étape 1 — Socle\n\n- Point 1.1 : modèle\n- [x] Point 1.2 : tests\n";
        let report = plans
            .import_markdown("plan-x.md", md, Some("eve-core"))
            .unwrap();
        assert_eq!(report["added"], 4);
        let tree = plans.tree("plan-x").unwrap();
        // Case cochée importée != preuve : terminé non prouvé, officielle 0 %.
        assert_eq!(tree["progress_official_pct"], 0);
        assert_eq!(tree["proven_points"], 0);
        assert_eq!(tree["unproven_points"], 1);
        assert_eq!(tree["total_points"], 2);
        let point = &tree["children"][0]["children"][1];
        assert_eq!(point["status"], "termine");
        assert_eq!(point["done_unproven"], true);
        assert!(point.get("proof").is_none());
        // Re-import du même fichier : idempotent, aucun compteur ne bouge.
        let replay = plans
            .import_markdown("plan-x.md", md, Some("eve-core"))
            .unwrap();
        assert_eq!(replay["replayed"], true);
        assert_eq!(replay["added"], 0);
        let tree2 = plans.tree("plan-x").unwrap();
        assert_eq!(tree2["progress_official_pct"], 0);
        assert_eq!(tree2["unproven_points"], 1);
        assert_eq!(plans.snapshot()["counts"]["nodes"], 4);
        assert!(plans
            .export_markdown("plan-x")
            .unwrap()
            .contains("# Plan X"));
    }
    #[test]
    fn markdown_heading_etape_niveau3_est_etape() {
        let md =
            "# Plan Z\n\n## 8. Migration\n\n### \u{00c9}tape 4 \u{2014} Plans live\n\n- Point 4.1 : modele\n";
        let nodes = parse_markdown("plan-z.md", md, None);
        let etape = nodes
            .iter()
            .find(|n| n["title"].as_str().unwrap().contains("\u{00c9}tape 4"))
            .unwrap();
        assert_eq!(etape["kind"], "etape");
        let point = nodes.iter().find(|n| n["kind"] == "point").unwrap();
        assert_eq!(point["parent_id"], etape["id"]);
    }
    #[test]
    fn markdown_bullet_long_titre_borne_description_complete() {
        let long = "x".repeat(400);
        let md = format!("# Plan Y\n\n## Etape 1\n\n- Point 1.1 : {long}\n");
        let nodes = parse_markdown("plan-y.md", &md, None);
        let point = nodes.iter().find(|n| n["kind"] == "point").unwrap();
        assert!(point["title"].as_str().unwrap().chars().count() <= 300);
        assert!(point["description"].as_str().unwrap().contains(&long));
    }
    #[test]
    fn retention_30_jours_plans_finis() {
        let mut plans = Plans::default();
        plans
            .apply(
                "plans.upsert_node",
                &json!({"id": "vieux", "kind": "plan", "title": "Vieux",
            "status": "termine", "proof": "fait", "finished_at": "2026-11-01T00:00:00+01:00"}),
            )
            .unwrap();
        plans
            .apply(
                "plans.upsert_node",
                &json!({"id": "recent", "kind": "plan", "title": "Récent",
            "status": "termine", "proof": "fait", "finished_at": "2026-12-20T00:00:00+01:00"}),
            )
            .unwrap();
        assert_eq!(
            plans.purge_finished("2026-12-25T00:00:00+01:00"),
            vec!["vieux".to_string()]
        );
        assert!(plans.tree("recent").is_some());
    }
    #[test]
    fn statut_effectif_parent_derive_des_points_prouves() {
        // Parent a_faire/en_cours/actif dont tous les points sont prouves :
        // la vue affiche termine, le statut stocke ne bouge pas.
        for raw in ["a_faire", "en_cours", "actif"] {
            let mut plans = Plans::default();
            plans
                .import_nodes(
                    "src",
                    &[json!({
                    "id": "p", "title": "P", "status": raw, "children": [
                        {"id": "e", "title": "E", "status": raw, "children": [
                            {"id": "a", "title": "A", "status": "termine", "proof": "tests"},
                            {"id": "b", "title": "B", "status": "termine", "proof": "tests"}
                        ]}]})],
                    None,
                )
                .unwrap();
            let tree = plans.tree("p").unwrap();
            assert_eq!(tree["status"], "termine", "plan {raw}");
            assert_eq!(tree["children"][0]["status"], "termine", "etape {raw}");
            assert_eq!(plans.nodes["p"].status, raw);
            assert_eq!(plans.nodes["e"].status, raw);
        }
    }
    #[test]
    fn statut_effectif_a_faire_partiel_devient_en_cours() {
        let mut plans = Plans::default();
        plans
            .import_nodes(
                "src",
                &[json!({
                "id": "p", "title": "P", "status": "a_faire", "children": [
                    {"id": "e", "title": "E", "status": "a_faire", "children": [
                        {"id": "a", "title": "A", "status": "termine", "proof": "tests"},
                        {"id": "b", "title": "B", "status": "a_faire"}
                    ]}]})],
                None,
            )
            .unwrap();
        let tree = plans.tree("p").unwrap();
        assert_eq!(tree["status"], "en_cours");
        assert_eq!(tree["children"][0]["status"], "en_cours");
        assert_eq!(tree["children"][0]["children"][1]["status"], "a_faire");
        // Aucun point prouve (termine sans preuve ne compte pas) : a_faire reste.
        let mut plans = Plans::default();
        plans
            .import_nodes(
                "src",
                &[json!({
                "id": "p", "title": "P", "status": "a_faire", "children": [
                    {"id": "e", "title": "E", "status": "a_faire", "children": [
                        {"id": "a", "title": "A", "status": "termine"},
                        {"id": "b", "title": "B", "status": "en_cours"}
                    ]}]})],
                None,
            )
            .unwrap();
        assert_eq!(plans.tree("p").unwrap()["status"], "a_faire");
    }
    #[test]
    fn statut_effectif_preserve_les_statuts_explicites() {
        // bloque/parque/a_trancher/failed (et en_attente_decision) ne sont
        // jamais ecrases par la derivation, meme points tous prouves.
        for raw in [
            "bloque",
            "parque",
            "a_trancher",
            "failed",
            "en_attente_decision",
        ] {
            let mut plans = Plans::default();
            plans
                .import_nodes(
                    "src",
                    &[json!({
                    "id": "p", "title": "P", "status": raw, "children": [
                        {"id": "e", "title": "E", "status": "a_faire", "children": [
                            {"id": "a", "title": "A", "status": "termine", "proof": "tests"}
                        ]}]})],
                    None,
                )
                .unwrap();
            let tree = plans.tree("p").unwrap();
            assert_eq!(tree["status"], raw, "{raw} preserve");
            assert_eq!(tree["children"][0]["status"], "termine", "etape derivee");
        }
        // Parent vide (total 0) : pas de termine derive.
        let mut plans = Plans::default();
        plans
            .import_nodes(
                "src",
                &[json!({"id": "p", "title": "P", "status": "a_faire"})],
                None,
            )
            .unwrap();
        assert_eq!(plans.tree("p").unwrap()["status"], "a_faire");
    }
    #[test]
    fn list_filtre_sur_statut_effectif() {
        let mut plans = Plans::default();
        plans
            .import_nodes(
                "src",
                &[
                    json!({"id": "plein", "title": "Plein", "status": "a_faire", "children": [
                    {"id": "plein-e", "title": "E", "status": "en_cours", "children": [
                        {"id": "plein-a", "title": "A", "status": "termine", "proof": "tests"}
                    ]}]}),
                    json!({"id": "partiel", "title": "Partiel", "status": "a_faire", "children": [
                    {"id": "partiel-e", "title": "E", "status": "a_faire", "children": [
                        {"id": "partiel-a", "title": "A", "status": "termine", "proof": "tests"},
                        {"id": "partiel-b", "title": "B", "status": "a_faire"}
                    ]}]}),
                    json!({"id": "bloque", "title": "Bloque", "status": "bloque", "children": [
                    {"id": "bloque-e", "title": "E", "status": "a_faire", "children": [
                        {"id": "bloque-a", "title": "A", "status": "termine", "proof": "tests"}
                    ]}]}),
                ],
                None,
            )
            .unwrap();
        let ids = |status: &str| -> Vec<String> {
            plans.list("", status, "", "", 100)["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|n| n["id"].as_str().map(str::to_string))
                .collect()
        };
        assert!(
            ids("termine").contains(&"plein".to_string()),
            "termine ids: {:?}",
            ids("termine")
        );
        assert!(!ids("termine").contains(&"partiel".to_string()));
        assert!(!ids("termine").contains(&"bloque".to_string()));
        assert!(ids("en_cours").contains(&"partiel".to_string()));
        assert!(!ids("a_faire").contains(&"plein".to_string()));
        assert!(!ids("a_faire").contains(&"partiel".to_string()));
        assert!(ids("bloque").contains(&"bloque".to_string()));
    }
    #[test]
    fn termine_sans_preuve_refuse_en_commande() {
        let mut plans = Plans::default();
        plans
            .apply(
                "plans.upsert_node",
                &json!({"id": "a", "kind": "point", "title": "A"}),
            )
            .unwrap();
        let err = plans
            .apply("plans.set_status", &json!({"id": "a", "status": "termine"}))
            .unwrap_err();
        assert_eq!(err.code, "proof_missing");
    }
}
