//! Publication status-source.json -> Eve Core (point 1.1, review Dashboard).
//! Logique pure testable : mapping identité registre 61, sélection par
//! identité, diff -> commandes agents.*. Les entrées SSH ou sans identité
//! ne créent jamais d'affectation fantôme.
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub const PROJECT_ID: &str = "status-source";

#[derive(Debug, Clone, PartialEq)]
pub struct Desired {
    pub identity_id: i64,
    pub task: String,
    pub status: String,
    pub progress: String,
    pub parent_id: Option<i64>,
    pub started_at: String,
}

pub fn parse_identity_id(name: &str, field: Option<i64>) -> Option<i64> {
    if let Some(id) = field {
        return (0..=60).contains(&id).then_some(id);
    }
    // "Nom (ID n)" éventuellement suivi d'un suffixe libre.
    let start = name.find("(ID ")? + 4;
    let digits: String = name[start..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if digits.is_empty() || !name[start + digits.len()..].starts_with(')') {
        return None;
    }
    let id: i64 = digits.parse().ok()?;
    (0..=60).contains(&id).then_some(id)
}

fn str_field(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string()
}

pub fn desired_from_status_source(v: &Value) -> BTreeMap<i64, Desired> {
    let mut best: BTreeMap<i64, (u8, String, Desired)> = BTreeMap::new();
    let Some(agents) = v.get("agents").and_then(|a| a.as_array()) else {
        return BTreeMap::new();
    };
    for entry in agents {
        if str_field(entry, "kind") == "ssh" {
            continue;
        }
        let name = str_field(entry, "name");
        let field = entry
            .get("identity_id")
            .or_else(|| entry.get("agent_id"))
            .and_then(|x| x.as_i64());
        let Some(identity_id) = parse_identity_id(&name, field) else {
            continue;
        };
        let status = str_field(entry, "status");
        let rank = match status.as_str() {
            "running" => 0,
            "blocked" => 1,
            "done" | "failed" => 2,
            _ => continue,
        };
        let task = str_field(entry, "task");
        if task.is_empty() {
            continue;
        }
        let parent_name = str_field(entry, "parent");
        let parent_field = entry.get("parent_identity_id").and_then(|x| x.as_i64());
        let parent_id = parse_identity_id(&parent_name, parent_field).filter(|p| *p != identity_id);
        let desired = Desired {
            identity_id,
            task,
            status,
            progress: str_field(entry, "progress"),
            parent_id,
            started_at: str_field(entry, "started_at"),
        };
        let key = (rank, desired.started_at.clone());
        match best.get(&identity_id) {
            Some((r, started, _))
                if (*r, started.clone()) <= (key.0, key.1.clone())
                    && !(*r == key.0 && *started < key.1) => {}
            _ => {
                // Priorité statut, puis started_at le plus récent à rang égal.
                let replace = match best.get(&identity_id) {
                    None => true,
                    Some((r, started, _)) => key.0 < *r || (key.0 == *r && key.1 > *started),
                };
                if replace {
                    best.insert(identity_id, (key.0, key.1, desired));
                }
            }
        }
    }
    best.into_iter().map(|(id, (_, _, d))| (id, d)).collect()
}

fn fingerprint(d: &Desired) -> String {
    format!("{}|{}", d.task, d.started_at)
}

fn numeric_progress(progress: &str) -> Option<u64> {
    let t = progress.trim().trim_end_matches('%').trim();
    t.parse::<u64>()
        .ok()
        .filter(|n| *n <= 100)
        .map(|n| n.min(99))
}

fn assign_cmd(d: &Desired) -> (String, Value) {
    let mut payload = json!({
        "agent_id": d.identity_id,
        "job": d.task,
        "task": d.task,
        "project_id": PROJECT_ID,
        "repo_id": "eve-dashboard",
        "started_at": d.started_at,
    });
    if let Some(parent) = d.parent_id {
        payload["parent_agent_id"] = json!(parent);
    }
    ("agents.assign".into(), payload)
}

fn progress_cmds(d: &Desired, force_reason: bool) -> Vec<(String, Value)> {
    if let Some(pct) = numeric_progress(&d.progress) {
        if d.status == "running" {
            return vec![(
                "agents.declare_estimate".into(),
                json!({"agent_id": d.identity_id, "estimate_pct": pct,
                       "label": "progression déclarée status-source"}),
            )];
        }
        return Vec::new();
    }
    if force_reason || !d.progress.is_empty() {
        return vec![(
            "agents.set_status".into(),
            json!({"agent_id": d.identity_id, "status": d.status,
                   "reason": d.progress}),
        )];
    }
    Vec::new()
}

fn terminal_cmds(d: &Desired) -> Vec<(String, Value)> {
    vec![
        (
            "agents.set_status".into(),
            json!({"agent_id": d.identity_id, "status": d.status, "reason": d.progress}),
        ),
        (
            "agents.unassign".into(),
            json!({"agent_id": d.identity_id, "outcome": d.status, "summary": d.progress}),
        ),
    ]
}

fn started_epoch(iso: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(iso)
        .ok()
        .map(|d| d.timestamp())
}

#[derive(Debug, Default)]
pub struct Publisher {
    published: BTreeMap<i64, Desired>,
    terminal: BTreeMap<i64, String>,
}

impl Publisher {
    pub fn seed_from_snapshot(&mut self, assignments: &Value) {
        let Some(list) = assignments.as_array() else {
            return;
        };
        for a in list {
            if str_field(a, "project_id") != PROJECT_ID {
                continue;
            }
            let Some(id) = a.get("agent_id").and_then(|x| x.as_i64()) else {
                continue;
            };
            let desired = Desired {
                identity_id: id,
                task: str_field(a, "job"),
                status: str_field(a, "status"),
                progress: str_field(a, "status_reason"),
                parent_id: a.get("parent_agent_id").and_then(|x| x.as_i64()),
                started_at: str_field(a, "started_at"),
            };
            if a.get("ended_at").map(|e| e.is_null()).unwrap_or(true) {
                self.published.insert(id, desired);
            } else if matches!(str_field(a, "outcome").as_str(), "done" | "failed") {
                self.terminal.insert(id, fingerprint(&desired));
            }
        }
    }

    pub fn diff(
        &mut self,
        desired: &BTreeMap<i64, Desired>,
        now_epoch: i64,
    ) -> Vec<(String, Value)> {
        let mut unassigns: Vec<(String, Value)> = Vec::new();
        let mut assigns: Vec<(i64, Vec<(String, Value)>)> = Vec::new();
        let mut updates: Vec<(String, Value)> = Vec::new();

        // Disparitions : libérer la carte, historique "cancelled" honnête.
        let gone: Vec<i64> = self
            .published
            .keys()
            .filter(|id| !desired.contains_key(id))
            .copied()
            .collect();
        for id in gone {
            self.published.remove(&id);
            unassigns.push((
                "agents.unassign".into(),
                json!({
                "agent_id": id, "outcome": "cancelled",
                "summary": "entrée status-source disparue"}),
            ));
        }

        for d in desired.values() {
            let terminal_status = matches!(d.status.as_str(), "done" | "failed");
            match self.published.get(&d.identity_id).cloned() {
                None => {
                    if terminal_status {
                        // Déjà historisé, ou trop ancien pour le compteur du
                        // jour : ne pas fabriquer un done d'aujourd'hui.
                        let recent = started_epoch(&d.started_at)
                            .map(|t| now_epoch - t <= 48 * 3600)
                            .unwrap_or(false);
                        if self.terminal.get(&d.identity_id) == Some(&fingerprint(d)) || !recent {
                            self.terminal.insert(d.identity_id, fingerprint(d));
                            continue;
                        }
                        let mut cmds = vec![assign_cmd(d)];
                        cmds.extend(terminal_cmds(d));
                        assigns.push((d.identity_id, cmds));
                        self.terminal.insert(d.identity_id, fingerprint(d));
                    } else {
                        let mut cmds = vec![assign_cmd(d)];
                        cmds.extend(progress_cmds(d, d.status == "blocked"));
                        assigns.push((d.identity_id, cmds));
                        self.published.insert(d.identity_id, d.clone());
                    }
                }
                Some(prev)
                    if prev.task != d.task
                        || prev.started_at != d.started_at
                        || prev.parent_id != d.parent_id =>
                {
                    // Nouvelle affectation pour la même identité : clôturer
                    // l'ancienne puis assigner (parent immuable en cours).
                    unassigns.push((
                        "agents.unassign".into(),
                        json!({
                        "agent_id": d.identity_id, "outcome": "cancelled",
                        "summary": "remplacée par une nouvelle entrée status-source"}),
                    ));
                    self.published.remove(&d.identity_id);
                    if terminal_status {
                        let mut cmds = vec![assign_cmd(d)];
                        cmds.extend(terminal_cmds(d));
                        assigns.push((d.identity_id, cmds));
                        self.terminal.insert(d.identity_id, fingerprint(d));
                    } else {
                        let mut cmds = vec![assign_cmd(d)];
                        cmds.extend(progress_cmds(d, d.status == "blocked"));
                        assigns.push((d.identity_id, cmds));
                        self.published.insert(d.identity_id, d.clone());
                    }
                }
                Some(prev) => {
                    if terminal_status {
                        updates.extend(terminal_cmds(d));
                        self.published.remove(&d.identity_id);
                        self.terminal.insert(d.identity_id, fingerprint(d));
                    } else if prev.status != d.status || prev.progress != d.progress {
                        updates.extend(progress_cmds(d, true));
                        self.published.insert(d.identity_id, d.clone());
                    }
                }
            }
        }

        // Parents avant enfants pour les assignations du même diff.
        let mut ordered: Vec<(String, Value)> = unassigns;
        let mut remaining = assigns;
        let mut emitted: Vec<i64> = Vec::new();
        while !remaining.is_empty() {
            let pos = remaining
                .iter()
                .position(|(id, _)| match desired.get(id).and_then(|d| d.parent_id) {
                    Some(parent) => {
                        !remaining.iter().any(|(other, _)| *other == parent)
                            || emitted.contains(&parent)
                    }
                    None => true,
                })
                .unwrap_or(0);
            let (id, cmds) = remaining.remove(pos);
            emitted.push(id);
            ordered.extend(cmds);
        }
        ordered.extend(updates);
        ordered
    }
}

/// Coalescing du watch fichier : publier seulement après stabilisation.
#[derive(Debug, Default)]
pub struct Coalescer {
    published_hash: u64,
    pending_hash: Option<u64>,
    pending_since_ms: i64,
}

impl Coalescer {
    pub fn observe(&mut self, hash: u64, now_ms: i64) -> bool {
        if hash == self.published_hash {
            self.pending_hash = None;
            return false;
        }
        match self.pending_hash {
            Some(h) if h == hash => now_ms - self.pending_since_ms >= 1_000,
            _ => {
                self.pending_hash = Some(hash);
                self.pending_since_ms = now_ms;
                false
            }
        }
    }
    pub fn mark_published(&mut self, hash: u64) {
        self.published_hash = hash;
        self.pending_hash = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src() -> Value {
        json!({"agents": [
            {"name": "Kevin (ID 2)", "status": "running", "task": "Étape 1", "progress": "1.1 publication", "parent": "Adam (ID 11)", "started_at": "2026-12-25T10:11:50+00:00"},
            {"name": "Adam (ID 11)", "status": "running", "task": "Coordination", "progress": "Étape 1 lancée", "started_at": "2026-12-25T10:01:00+00:00"},
            {"name": "Adam (ID 11) diffs anciens", "status": "blocked", "task": "vieux blocage", "progress": "go requis", "started_at": "2026-12-25T00:35:57+01:00"},
            {"name": "SSH — hostname", "kind": "ssh", "status": "running", "task": "ssh", "started_at": "2026-12-25T10:00:00+00:00"},
            {"name": "Worker sans identité", "status": "blocked", "task": "fantôme", "started_at": "2026-12-25T10:00:00+00:00"},
            {"name": "Lola", "identity_id": 29, "status": "running", "task": "1.1", "progress": "40", "parent": "Kevin (ID 2)", "started_at": "2026-12-25T10:20:00+00:00"}
        ]})
    }

    #[test]
    fn mapping_identite_champ_ou_nom() {
        assert_eq!(parse_identity_id("Kevin (ID 2)", None), Some(2));
        assert_eq!(parse_identity_id("Adam (ID 11) diffs", None), Some(11));
        assert_eq!(parse_identity_id("Lola", Some(29)), Some(29));
        assert_eq!(parse_identity_id("Lola", Some(99)), None);
        assert_eq!(parse_identity_id("Worker X", None), None);
        assert_eq!(parse_identity_id("Eve", Some(0)), Some(0));
    }

    #[test]
    fn selection_par_identite_sans_fantome() {
        let d = desired_from_status_source(&src());
        assert_eq!(d.len(), 3, "Kevin, Adam, Lola seulement: {d:?}");
        assert_eq!(
            d[&11].status, "running",
            "le running gagne sur le blocked ancien"
        );
        assert_eq!(d[&2].parent_id, Some(11));
        assert_eq!(d[&29].parent_id, Some(2));
    }

    #[test]
    fn diff_assign_parent_avant_enfant_puis_idempotent() {
        let mut p = Publisher::default();
        let d = desired_from_status_source(&src());
        let cmds = p.diff(&d, 1_767_000_000);
        let assigns: Vec<i64> = cmds
            .iter()
            .filter(|(t, _)| t == "agents.assign")
            .map(|(_, v)| v["agent_id"].as_i64().unwrap())
            .collect();
        assert_eq!(assigns, vec![11, 2, 29], "parents avant enfants: {cmds:?}");
        assert!(cmds.iter().any(|(t, v)| t == "agents.declare_estimate"
            && v["agent_id"] == 29
            && v["estimate_pct"] == 40));
        assert!(
            p.diff(&d, 1_767_000_000).is_empty(),
            "second diff vide (coalescing/idempotence)"
        );
    }

    #[test]
    fn diff_done_historique_puis_disparition() {
        let mut p = Publisher::default();
        let mut d = desired_from_status_source(&src());
        p.diff(&d, 1_767_000_000);
        d.get_mut(&29).unwrap().status = "done".into();
        d.get_mut(&29).unwrap().progress = "terminé preuve".into();
        let cmds = p.diff(&d, 1_767_000_100);
        let types: Vec<&str> = cmds.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(types, vec!["agents.set_status", "agents.unassign"]);
        assert_eq!(cmds[1].1["outcome"], "done");
        assert!(p.diff(&d, 1_767_000_200).is_empty());
        d.remove(&2);
        let cmds = p.diff(&d, 1_767_000_300);
        assert!(
            cmds.iter().any(|(t, v)| t == "agents.unassign"
                && v["agent_id"] == 2
                && v["outcome"] == "cancelled"),
            "{cmds:?}"
        );
    }

    #[test]
    fn seed_snapshot_evite_reassign_et_reenregistrement() {
        let mut p = Publisher::default();
        p.seed_from_snapshot(&json!([
            {"agent_id": 2, "job": "Étape 1", "status": "running", "status_reason": "1.1 publication",
             "parent_agent_id": 11, "project_id": "status-source",
             "started_at": "2026-12-25T10:11:50+00:00", "ended_at": null},
            {"agent_id": 18, "job": "0.3 extraction", "status": "done", "outcome": "done",
             "project_id": "status-source",
             "started_at": "2026-12-25T10:05:48+00:00", "ended_at": "2026-12-25T10:10:00+00:00"}
        ]));
        let mut d = desired_from_status_source(&src());
        d.insert(
            18,
            Desired {
                identity_id: 18,
                task: "0.3 extraction".into(),
                status: "done".into(),
                progress: "100".into(),
                parent_id: None,
                started_at: "2026-12-25T10:05:48+00:00".into(),
            },
        );
        let cmds = p.diff(&d, 1_767_000_000);
        assert!(
            !cmds
                .iter()
                .any(|(t, v)| v["agent_id"] == 2 && t == "agents.assign"),
            "Kevin déjà assigné par le snapshot: {cmds:?}"
        );
        assert!(
            !cmds.iter().any(|(_, v)| v["agent_id"] == 18),
            "done déjà historisé: {cmds:?}"
        );
    }

    #[test]
    fn coalescing_rafale_un_seul_publish_stable() {
        let mut c = Coalescer::default();
        assert!(!c.observe(10, 0));
        assert!(!c.observe(11, 200), "rafale: le hash change, on attend");
        assert!(!c.observe(11, 600));
        assert!(c.observe(11, 1_300), "stable >= 1 s: publish");
        c.mark_published(11);
        assert!(!c.observe(11, 5_000), "inchangé: rien");
    }
}
