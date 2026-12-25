//! Registre permanent des agents (étape 2, spec D5 + §6.2 + §10).
//! Identités ID/nom/rôle jamais réutilisés, une affectation active par identité,
//! historique séparé projet/repo, progression officielle calculée depuis les
//! points vérifiables pondérés prouvés (plafond 99 avant validation), estimation
//! déclarée séparée (0-99, jamais agrégée), blocked/failed figés.
//! Autorité partagée D5 : les dossiers VM font foi pour l'identité durable,
//! Core pour le runtime ; un écart seed/Core est signalé, jamais corrigé en silence.
use crate::protocol::{now_iso, ApiError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// Poids maximal d'un point vérifiable (revue étapes 0-2, Should 1).
pub const MAX_POINT_WEIGHT: u64 = 1_000_000;

/// Pourcentage exact sans overflow, même pour des poids hérités extrêmes.
fn pct_of(proven: u128, total: u128) -> u64 {
    if total == 0 {
        return 0;
    }
    let pct = (proven / total) * 100 + (proven % total) * 100 / total;
    pct.min(u64::MAX as u128) as u64
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Identity {
    pub agent_id: i64,
    pub name: String,
    pub role: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub directory: String,
    /// Registre final 61 : famille/sous-catégorie/spécialité/tags/skills.
    /// `category`/`directory` restent les alias compat (family/path).
    #[serde(default)]
    pub family: String,
    #[serde(default)]
    pub subcategory: String,
    #[serde(default)]
    pub specialty: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default = "empty_skills")]
    pub skills: Value,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub created_at: String,
}

fn empty_skills() -> Value {
    json!({"model_invoked": [], "manual_named": [], "user_invoked_on_mathieux_demand": []})
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Point {
    pub point_id: String,
    #[serde(default)]
    pub title: String,
    pub weight: u64,
    #[serde(default)]
    pub proven: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proven_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Assignment {
    pub assignment_id: String,
    pub agent_id: i64,
    pub task_id: String,
    #[serde(default)]
    pub job: String,
    #[serde(default)]
    pub task: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_agent_id: Option<i64>,
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub repo_id: String,
    pub status: String, // running | blocked | failed | done
    #[serde(default)]
    pub status_reason: String,
    pub started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub points: Vec<Point>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimate_pct: Option<u64>,
    #[serde(default)]
    pub estimate_label: String,
    #[serde(default)]
    pub validated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_evidence: Option<Value>,
    /// Officielle figée à l'entrée en blocked/failed (§10.4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen_official_pct: Option<u64>,
    /// Preuve spawn 3bis.3 (brief d'identite chargee) de l'affectation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawn: Option<Value>,
    /// Skills injectes au spawn, calcules par Core (3bis.5).
    #[serde(default)]
    pub injected_skills: Vec<String>,
    #[serde(default)]
    pub stage: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryEntry {
    pub kind: String, // run | task | delegation | lesson
    pub text: String,
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub repo_id: String,
    pub ts: String,
}

#[derive(Debug, Clone)]
pub struct RegEvent {
    pub typ: String,
    pub agent_id: i64,
    pub coalesce: bool,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Registry {
    #[serde(default)]
    pub identities: Vec<Identity>,
    #[serde(default)]
    pub assignments: Vec<Assignment>,
    #[serde(default)]
    pub memory: HashMap<String, Vec<MemoryEntry>>,
    #[serde(default)]
    pub divergences: Vec<String>,
    /// Idempotence (§7) : id de commande -> réponse d'origine, borné.
    #[serde(default)]
    pub processed: HashMap<String, Value>,
    #[serde(default)]
    pub processed_order: Vec<String>,
}

/// Plages D5 fixes par rôle : (min, max, catégorie dossier VM).
pub fn role_range(role: &str) -> Option<(i64, i64, &'static str)> {
    match role {
        "coordinatrice générale" | "direction" => Some((0, 0, "direction")),
        "coordinateur" | "coordinatrice" => Some((1, 5, "coordinateurs")),
        "superviseur" | "superviseuse" | "superviseure" => Some((6, 15, "superviseurs")),
        "worker" => Some((16, 40, "workers")),
        "reviewer" => Some((41, 50, "reviewers")),
        "testeur" | "testeuse" => Some((51, 60, "testeurs")),
        _ => None,
    }
}

fn err(code: &str, msg: &str) -> ApiError {
    ApiError::new(code, msg)
}
fn s(payload: &Value, key: &str) -> String {
    payload
        .get(key)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string()
}
fn str_list(payload: &Value, key: &str) -> Vec<String> {
    payload
        .get(key)
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str())
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect()
        })
        .unwrap_or_default()
}
/// Skills 61 : objet conservé tel quel (model_invoked/manual_named/
/// user_invoked_on_mathieux_demand + core_socle/transversal Eve) ;
/// tableau plat accepté en compat (= model_invoked).
fn skills_of(payload: &Value) -> Value {
    match payload.get("skills") {
        Some(Value::Object(o)) if !o.is_empty() => Value::Object(o.clone()),
        Some(Value::Array(_)) => json!({"model_invoked": str_list(payload, "skills")}),
        _ => empty_skills(),
    }
}
fn skills_nonempty(v: &Value) -> bool {
    v.as_object()
        .map(|o| {
            o.values().any(|x| match x {
                Value::Array(a) => !a.is_empty(),
                Value::String(s) => !s.trim().is_empty(),
                _ => false,
            })
        })
        .unwrap_or(false)
}
/// Métadonnées 61 d'un item seed/payload ; family<-category, directory<-path.
struct Meta {
    family: String,
    subcategory: String,
    specialty: String,
    tags: Vec<String>,
    skills: Value,
    directory: String,
}
fn meta_of(item: &Value, default_family: &str) -> Meta {
    let family = {
        let f = s(item, "family");
        let f = if f.is_empty() { s(item, "category") } else { f };
        if f.is_empty() {
            default_family.to_string()
        } else {
            f
        }
    };
    let directory = {
        let d = s(item, "directory");
        if d.is_empty() {
            s(item, "path")
        } else {
            d
        }
    };
    Meta {
        family,
        subcategory: s(item, "subcategory"),
        specialty: s(item, "specialty"),
        tags: str_list(item, "tags"),
        skills: skills_of(item),
        directory,
    }
}
/// Refresh 61 d'un existant même id/nom/rôle : seuls les champs fournis
/// non vides écrasent (un vieux seed 51 ne vide jamais les métadonnées 61).
fn refresh_meta(ident: &mut Identity, meta: Meta) {
    if !meta.family.is_empty() {
        ident.category = meta.family.clone();
        ident.family = meta.family;
    }
    if !meta.subcategory.is_empty() {
        ident.subcategory = meta.subcategory;
    }
    if !meta.specialty.is_empty() {
        ident.specialty = meta.specialty;
    }
    if !meta.tags.is_empty() {
        ident.tags = meta.tags;
    }
    if skills_nonempty(&meta.skills) {
        ident.skills = meta.skills;
    }
    if !meta.directory.is_empty() {
        ident.directory = meta.directory;
    }
}

fn skill_mode(skills: &Value, key: &str) -> Vec<String> {
    str_list(skills, key)
}
fn is_ponytail(skill: &str) -> bool {
    skill == "ponytail" || skill.starts_with("ponytail-")
}
/// Ponytail : implementation/revue/audit seulement, jamais grill ni spec (3bis.5).
fn stage_allows_ponytail(stage: &str) -> bool {
    let st = stage.trim().to_ascii_lowercase();
    ["implement", "review", "revue", "audit"]
        .iter()
        .any(|k| st.contains(k))
}
fn skill_err(skill: &str, id: i64, msg: &str) -> ApiError {
    ApiError::new("skill_not_authorized", msg).with_details(json!({"skill": skill, "agent_id": id}))
}
/// Injection 3bis.5 : socle + model_invoked (ou sous-ensemble demande),
/// manual_named seulement si nomme, user_invoked seulement demande Mathieux.
fn injected_skills(ident: &Identity, payload: &Value) -> Result<Vec<String>, ApiError> {
    let stage = {
        let st = s(payload, "stage");
        if st.is_empty() {
            s(payload, "etape")
        } else {
            st
        }
    };
    let core = skill_mode(&ident.skills, "core_socle");
    let model = skill_mode(&ident.skills, "model_invoked");
    let requested = str_list(payload, "skills");
    let mut out: Vec<String> = Vec::new();
    if requested.is_empty() {
        out.extend(core.iter().cloned());
        out.extend(model.iter().cloned());
    } else {
        for sk in &requested {
            if !core.contains(sk) && !model.contains(sk) {
                return Err(skill_err(
                    sk,
                    ident.agent_id,
                    "Skill demande hors socle/model_invoked de l'identite",
                ));
            }
            out.push(sk.clone());
        }
    }
    if !stage_allows_ponytail(&stage) {
        out.retain(|sk| !is_ponytail(sk));
    }
    let manual_allowed = skill_mode(&ident.skills, "manual_named");
    for sk in str_list(payload, "manual_skills") {
        if !manual_allowed.contains(&sk) || (is_ponytail(&sk) && !stage_allows_ponytail(&stage)) {
            return Err(skill_err(
                &sk,
                ident.agent_id,
                "Skill manuel non autorise pour cette identite ou cette etape",
            ));
        }
        out.push(sk);
    }
    let user = str_list(payload, "user_skills");
    if !user.is_empty() {
        let demand = payload
            .get("mathieux_demand")
            .map(|v| {
                v.as_bool().unwrap_or_else(|| {
                    matches!(
                        v.as_str()
                            .unwrap_or("")
                            .trim()
                            .to_ascii_lowercase()
                            .as_str(),
                        "true" | "oui" | "yes"
                    )
                })
            })
            .unwrap_or(false);
        if !demand {
            return Err(err(
                "user_invoked_requires_mathieux",
                "Skill user_invoked : demande explicite de Mathieux requise",
            ));
        }
        let allowed = skill_mode(&ident.skills, "user_invoked_on_mathieux_demand");
        for sk in user {
            if !allowed.contains(&sk) {
                return Err(skill_err(
                    &sk,
                    ident.agent_id,
                    "Skill user_invoked non autorise pour cette identite",
                ));
            }
            out.push(sk);
        }
    }
    let mut dedup: Vec<String> = Vec::new();
    for x in out {
        if !dedup.contains(&x) {
            dedup.push(x);
        }
    }
    Ok(dedup)
}

/// Preuve spawn 3bis.3 : brief d'identite chargee (AGENTS/PROFILE/HISTORY),
/// coherent avec le registre (id/nom/role/famille/sous-categorie/dossier).
fn validate_spawn(ident: &Identity, spawn: &Value) -> Result<Value, ApiError> {
    let proof = |msg: &str| {
        ApiError::new("proof_missing", msg).with_details(json!({"agent_id": ident.agent_id}))
    };
    if !spawn.is_object() {
        return Err(proof("Brief de spawn absent ou illisible"));
    }
    let files = str_list(spawn, "files_loaded");
    for f in ["AGENTS.md", "PROFILE.md", "HISTORY.md"] {
        if !files.iter().any(|x| x == f) {
            return Err(proof(
                "Spawn non prouve : AGENTS.md, PROFILE.md et HISTORY.md requis",
            ));
        }
    }
    if let Some(id) = spawn
        .get("agent_id")
        .or_else(|| spawn.get("identity_id"))
        .and_then(|v| v.as_i64())
    {
        if id != ident.agent_id {
            return Err(proof("Brief de spawn d'une autre identite"));
        }
    }
    for (key, expected) in [
        ("name", &ident.name),
        ("role", &ident.role),
        ("family", &ident.family),
        ("subcategory", &ident.subcategory),
    ] {
        let got = s(spawn, key);
        if !got.is_empty() && !expected.is_empty() && !got.eq_ignore_ascii_case(expected) {
            return Err(proof("Brief de spawn incoherent avec le registre"));
        }
    }
    let dir = {
        let d = s(spawn, "directory");
        if d.is_empty() {
            s(spawn, "path")
        } else {
            d
        }
    };
    if !dir.is_empty()
        && !ident.directory.is_empty()
        && dir.replace('\\', "/") != ident.directory.replace('\\', "/")
    {
        return Err(proof("Dossier du brief incoherent avec le registre"));
    }
    if let Some(hashes) = spawn.get("files_sha256") {
        for f in ["AGENTS.md", "PROFILE.md", "HISTORY.md"] {
            let h = hashes.get(f).and_then(|v| v.as_str()).unwrap_or("");
            if h.len() != 64 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(proof("Empreinte sha256 du spawn incomplete"));
            }
        }
    }
    let mut n = spawn.clone();
    n["agent_id"] = json!(ident.agent_id);
    n["name"] = json!(ident.name);
    n["role"] = json!(ident.role);
    n["family"] = json!(ident.family);
    n["subcategory"] = json!(ident.subcategory);
    n["directory"] = json!(ident.directory);
    n["files_loaded"] = json!(["AGENTS.md", "PROFILE.md", "HISTORY.md"]);
    Ok(n)
}

fn evidence_ok(v: Option<&Value>) -> bool {
    match v {
        Some(Value::String(t)) => !t.trim().is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        _ => false,
    }
}

impl Registry {
    pub fn identity(&self, id: i64) -> Option<&Identity> {
        self.identities.iter().find(|i| i.agent_id == id)
    }
    fn identity_mut(&mut self, id: i64) -> Option<&mut Identity> {
        self.identities.iter_mut().find(|i| i.agent_id == id)
    }
    pub fn active(&self, id: i64) -> Option<&Assignment> {
        self.assignments
            .iter()
            .find(|a| a.agent_id == id && a.ended_at.is_none())
    }
    fn active_mut(&mut self, id: i64) -> Option<&mut Assignment> {
        self.assignments
            .iter_mut()
            .find(|a| a.agent_id == id && a.ended_at.is_none())
    }
    /// Résout agent_id ou name (adapter CLI compatible status-agent : --name).
    /// Selection libre 3bis.4 : famille/sous-categorie/specialite/tags/role,
    /// non archivee, sans affectation active, plus petit ID libre.
    /// Aucun libre = no_free_agent (escalade coordinateur, pas d'usurpation).
    fn select_free_id(&self, criteria: &Value) -> Result<i64, ApiError> {
        let (family, subcategory, specialty, role) = (
            s(criteria, "family"),
            s(criteria, "subcategory"),
            s(criteria, "specialty"),
            s(criteria, "role"),
        );
        let mut tags = str_list(criteria, "tags");
        let tag = s(criteria, "tag");
        if !tag.is_empty() {
            tags.push(tag);
        }
        let mut candidates: Vec<&Identity> = self
            .identities
            .iter()
            .filter(|i| !i.archived && self.active(i.agent_id).is_none())
            .filter(|i| {
                family.is_empty()
                    || i.family.eq_ignore_ascii_case(&family)
                    || i.category.eq_ignore_ascii_case(&family)
            })
            .filter(|i| {
                subcategory.is_empty()
                    || i.subcategory.eq_ignore_ascii_case(&subcategory)
                    || i.subcategory
                        .to_ascii_lowercase()
                        .starts_with(&format!("{}/", subcategory.to_ascii_lowercase()))
            })
            .filter(|i| {
                specialty.is_empty()
                    || i.specialty
                        .to_ascii_lowercase()
                        .contains(&specialty.to_ascii_lowercase())
            })
            .filter(|i| role.is_empty() || i.role.eq_ignore_ascii_case(&role))
            .filter(|i| {
                tags.iter()
                    .all(|t| i.tags.iter().any(|x| x.eq_ignore_ascii_case(t)))
            })
            .collect();
        candidates.sort_by_key(|i| i.agent_id);
        candidates.first().map(|i| i.agent_id).ok_or_else(|| ApiError::new(
            "no_free_agent",
            "Aucune identite libre pour ces criteres : escalade au coordinateur, jamais d'usurpation d'identite")
            .with_details(json!({"criteria": criteria})))
    }
    /// Carte de l'identite libre retenue par les criteres (3bis.4).
    pub fn select_free(&self, criteria: &Value) -> Result<Value, ApiError> {
        let id = self.select_free_id(criteria)?;
        Ok(self.card(id).unwrap_or(Value::Null))
    }
    fn resolve(&self, payload: &Value) -> Result<i64, ApiError> {
        let by_agent = payload.get("agent_id").and_then(|v| v.as_i64());
        let by_identity = payload.get("identity_id").and_then(|v| v.as_i64());
        if by_agent.is_some() && by_identity.is_some() && by_agent != by_identity {
            return Err(err(
                "validation_failed",
                "agent_id et identity_id differents",
            ));
        }
        if let Some(id) = by_agent.or(by_identity) {
            return if self.identity(id).is_some() {
                Ok(id)
            } else {
                Err(err("not_found", "Agent inconnu du registre"))
            };
        }
        let name = s(payload, "name");
        if !name.is_empty() {
            return self
                .identities
                .iter()
                .find(|i| i.name.eq_ignore_ascii_case(&name))
                .map(|i| i.agent_id)
                .ok_or_else(|| {
                    err(
                        "not_found",
                        "Nom inconnu du registre permanent (aucun agent fantôme créé)",
                    )
                });
        }
        Err(err("validation_failed", "agent_id ou name requis"))
    }
    fn resolve_parent(&self, payload: &Value) -> Result<Option<i64>, ApiError> {
        if let Some(id) = payload.get("parent_agent_id").and_then(|v| v.as_i64()) {
            return if self.identity(id).is_some() {
                Ok(Some(id))
            } else {
                Err(err("not_found", "Parent inconnu du registre"))
            };
        }
        let raw = payload.get("parent").cloned().unwrap_or(Value::Null);
        if let Some(id) = raw.as_i64() {
            return if self.identity(id).is_some() {
                Ok(Some(id))
            } else {
                Err(err("not_found", "Parent inconnu du registre"))
            };
        }
        let name = raw.as_str().unwrap_or("").trim().to_string();
        let name = if name.is_empty() {
            s(payload, "parent_name")
        } else {
            name
        };
        if name.is_empty() {
            return Ok(None);
        }
        self.identities
            .iter()
            .find(|i| i.name.eq_ignore_ascii_case(&name))
            .map(|i| Some(i.agent_id))
            .ok_or_else(|| err("not_found", "Parent inconnu du registre"))
    }

    /// Seed depuis le registre VM (registry.json) : import sans secret.
    /// Retourne le nombre d'identités nouvellement importées. Écart = divergence
    /// signalée dans `divergences`, identité Core conservée (D5).
    pub fn import_seed(&mut self, seed: &Value) -> Result<usize, ApiError> {
        let list = seed
            .get("identities")
            .and_then(|v| v.as_array())
            .ok_or_else(|| err("validation_failed", "Seed sans tableau identities"))?;
        let mut imported = 0;
        for item in list {
            let id = item
                .get("id")
                .or_else(|| item.get("agent_id"))
                .and_then(|v| v.as_i64())
                .ok_or_else(|| err("validation_failed", "Seed : identité sans id"))?;
            let name = s(item, "name");
            let role = s(item, "role");
            let (min, max, category) =
                role_range(&role).ok_or_else(|| err("validation_failed", "Seed : rôle inconnu"))?;
            if id < min || id > max {
                return Err(ApiError::new(
                    "id_out_of_range",
                    "Seed : ID hors de la plage du rôle (D5)",
                )
                .with_details(json!({"agent_id": id, "role": role})));
            }
            if self.identity(id).is_some() {
                let existing = self.identity(id).unwrap();
                if existing.name != name || existing.role != role {
                    let d = format!(
                        "agent {id} : seed VM ({name}/{role}) != Core ({}/{}) — écart signalé, non corrigé",
                        existing.name, existing.role
                    );
                    if !self.divergences.contains(&d) {
                        self.divergences.push(d);
                    }
                } else {
                    // Même id/nom/rôle : resync des métadonnées 61 (famille,
                    // sous-catégorie, spécialité, tags, skills, chemin).
                    let meta = meta_of(item, category);
                    refresh_meta(self.identity_mut(id).unwrap(), meta);
                }
                continue;
            }
            if self
                .identities
                .iter()
                .any(|i| i.name.eq_ignore_ascii_case(&name))
            {
                let d = format!(
                    "seed : nom {name} déjà porté par un autre ID — import refusé pour l'ID {id}"
                );
                if !self.divergences.contains(&d) {
                    self.divergences.push(d);
                }
                continue;
            }
            let meta = meta_of(item, category);
            self.identities.push(Identity {
                agent_id: id,
                name,
                role,
                category: meta.family.clone(),
                directory: meta.directory,
                family: meta.family,
                subcategory: meta.subcategory,
                specialty: meta.specialty,
                tags: meta.tags,
                skills: meta.skills,
                archived: false,
                created_at: now_iso(),
            });
            imported += 1;
        }
        self.identities.sort_by_key(|i| i.agent_id);
        Ok(imported)
    }

    fn ancestors(&self, id: i64) -> Vec<i64> {
        let mut out = Vec::new();
        let mut seen = HashSet::from([id]);
        let mut cur = id;
        while let Some(parent) = self.active(cur).and_then(|a| a.parent_agent_id) {
            if !seen.insert(parent) {
                break;
            }
            out.push(parent);
            cur = parent;
        }
        out
    }
    fn children(&self, id: i64) -> Vec<i64> {
        self.assignments
            .iter()
            .filter(|a| a.ended_at.is_none() && a.parent_agent_id == Some(id))
            .map(|a| a.agent_id)
            .collect()
    }
    fn subtree(&self, id: i64) -> Vec<i64> {
        let mut out = vec![id];
        let mut seen = HashSet::from([id]);
        let mut stack = vec![id];
        while let Some(cur) = stack.pop() {
            for c in self.children(cur) {
                if seen.insert(c) {
                    out.push(c);
                    stack.push(c);
                }
            }
        }
        out
    }
    fn frozen_chain(&self, id: i64) -> bool {
        let mut chain = vec![id];
        chain.extend(self.ancestors(id));
        chain.iter().any(|a| {
            self.active(*a)
                .map(|x| x.status == "blocked" || x.status == "failed")
                .unwrap_or(false)
        })
    }

    /// Officielle d'une affectation seule (points propres), plafond 99 avant validation.
    fn own_official(a: &Assignment) -> Option<u64> {
        let total: u128 = a.points.iter().map(|p| p.weight as u128).sum();
        if total == 0 {
            return None;
        }
        if a.status == "blocked" || a.status == "failed" {
            if let Some(f) = a.frozen_official_pct {
                return Some(f);
            }
        }
        let proven: u128 = a
            .points
            .iter()
            .filter(|p| p.proven)
            .map(|p| p.weight as u128)
            .sum();
        let pct = pct_of(proven, total);
        Some(if pct >= 100 && !(a.validated && proven == total) {
            99
        } else {
            pct
        })
    }
    /// Agrégat officiel du sous-arbre : somme des poids prouvés/totaux des
    /// affectations actives descendantes (estimation jamais incluse, §10.4).
    /// 100 seulement si tout est prouvé ET validé à chaque étage porteur de points.
    pub fn aggregate(&self, id: i64) -> (Option<u64>, u64, u64) {
        let (mut proven, mut total, mut all_validated) = (0u128, 0u128, true);
        for node in self.subtree(id) {
            if let Some(a) = self.active(node) {
                let t: u128 = a.points.iter().map(|p| p.weight as u128).sum();
                if t > 0 {
                    total += t;
                    proven += a
                        .points
                        .iter()
                        .filter(|p| p.proven)
                        .map(|p| p.weight as u128)
                        .sum::<u128>();
                    if !a.validated {
                        all_validated = false;
                    }
                }
            }
        }
        if total == 0 {
            return (None, 0, 0);
        }
        let pct = pct_of(proven, total);
        let pct = if pct >= 100 && !(all_validated && proven == total) {
            99
        } else {
            pct
        };
        // Poids exposés saturés à u64::MAX : jamais de wrap.
        (
            Some(pct),
            proven.min(u64::MAX as u128) as u64,
            total.min(u64::MAX as u128) as u64,
        )
    }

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

    fn parse_points(payload: &Value) -> Result<Vec<Point>, ApiError> {
        let mut out = Vec::new();
        if let Some(list) = payload.get("points").and_then(|v| v.as_array()) {
            let mut seen = HashSet::new();
            for p in list {
                let point_id = s(p, "point_id");
                let weight = p.get("weight").and_then(|v| v.as_u64()).unwrap_or(0);
                if point_id.is_empty()
                    || weight == 0
                    || weight > MAX_POINT_WEIGHT
                    || !seen.insert(point_id.clone())
                {
                    return Err(err(
                        "validation_failed",
                        "Point vérifiable invalide (point_id unique, 1 <= poids <= 1000000)",
                    ));
                }
                out.push(Point {
                    title: {
                        let t = s(p, "title");
                        if t.is_empty() {
                            point_id.clone()
                        } else {
                            t
                        }
                    },
                    point_id,
                    weight,
                    proven: false,
                    evidence: None,
                    proven_at: None,
                });
            }
        }
        Ok(out)
    }

    fn push_memory(&mut self, id: i64, kind: &str, text: String, project: &str, repo: &str) {
        if text.trim().is_empty() {
            return;
        }
        self.memory
            .entry(id.to_string())
            .or_default()
            .push(MemoryEntry {
                kind: kind.into(),
                text,
                project_id: project.into(),
                repo_id: repo.into(),
                ts: now_iso(),
            });
    }

    /// Applique une commande agents.* (§6.2 + define_points/validate/record_memory
    /// exigés par §10 et la mémoire de rôle). Refus = aucun événement (§7).
    pub fn apply(&mut self, typ: &str, payload: &Value) -> Result<Vec<RegEvent>, ApiError> {
        let ev = |typ: &str, agent_id: i64, coalesce: bool| RegEvent {
            typ: typ.into(),
            agent_id,
            coalesce,
        };
        match typ {
            "agents.create" => {
                let id = payload
                    .get("agent_id")
                    .and_then(|v| v.as_i64())
                    .ok_or_else(|| err("validation_failed", "agent_id requis"))?;
                let name = s(payload, "name");
                let role = s(payload, "role");
                let (min, max, category) =
                    role_range(&role).ok_or_else(|| err("validation_failed", "Rôle inconnu"))?;
                if id < min || id > max {
                    return Err(ApiError::new(
                        "id_out_of_range",
                        "ID hors de la plage du rôle (D5)",
                    )
                    .with_details(json!({"agent_id": id, "role": role})));
                }
                if name.is_empty() {
                    return Err(err("validation_failed", "Nom requis"));
                }
                if self.identity(id).is_some() {
                    return Err(err(
                        "name_taken",
                        "ID déjà pris, jamais réutilisé (même archivé)",
                    ));
                }
                if self
                    .identities
                    .iter()
                    .any(|i| i.name.eq_ignore_ascii_case(&name))
                {
                    return Err(err("name_taken", "Nom déjà porté, jamais réutilisé"));
                }
                let meta = meta_of(payload, category);
                self.identities.push(Identity {
                    agent_id: id,
                    name,
                    role,
                    category: meta.family.clone(),
                    directory: meta.directory,
                    family: meta.family,
                    subcategory: meta.subcategory,
                    specialty: meta.specialty,
                    tags: meta.tags,
                    skills: meta.skills,
                    archived: false,
                    created_at: now_iso(),
                });
                self.identities.sort_by_key(|i| i.agent_id);
                Ok(vec![ev("agents.created", id, false)])
            }
            "agents.rename" => {
                let id = self.resolve(payload)?;
                let name = s(payload, "name");
                if name.is_empty()
                    || self
                        .identities
                        .iter()
                        .any(|i| i.agent_id != id && i.name.eq_ignore_ascii_case(&name))
                {
                    return Err(err(
                        "name_taken",
                        "Nom vide ou déjà porté, jamais réutilisé",
                    ));
                }
                self.identity_mut(id).unwrap().name = name;
                Ok(vec![ev("agents.updated", id, false)])
            }
            "agents.set_role" => {
                let id = self.resolve(payload)?;
                let role = s(payload, "role");
                let (min, max, category) =
                    role_range(&role).ok_or_else(|| err("validation_failed", "Rôle inconnu"))?;
                if id < min || id > max {
                    return Err(ApiError::new(
                        "id_out_of_range",
                        "ID hors de la plage du nouveau rôle (D5)",
                    ));
                }
                let meta = meta_of(payload, category);
                let ident = self.identity_mut(id).unwrap();
                ident.role = role;
                refresh_meta(ident, meta);
                Ok(vec![ev("agents.updated", id, false)])
            }
            "agents.archive" => {
                let id = self.resolve(payload)?;
                if self.active(id).is_some() {
                    return Err(err(
                        "invalid_transition",
                        "Archivage refusé : affectation active",
                    ));
                }
                self.identity_mut(id).unwrap().archived = true;
                Ok(vec![ev("agents.archived", id, false)])
            }
            "agents.reactivate" => {
                let id = self.resolve(payload)?;
                self.identity_mut(id).unwrap().archived = false;
                Ok(vec![ev("agents.updated", id, false)])
            }
            "agents.assign" => {
                // 3bis.4 : selection libre atomique (meme verrou Core que
                // l'affectation) ou identite explicite, jamais les deux.
                let select = payload.get("select").filter(|v| v.is_object());
                let explicit = payload.get("agent_id").is_some()
                    || payload.get("identity_id").is_some()
                    || !s(payload, "name").is_empty();
                let id = match (select, explicit) {
                    (Some(_), true) => {
                        return Err(err(
                            "validation_failed",
                            "select et agent_id/identity_id/name sont exclusifs",
                        ))
                    }
                    (Some(criteria), false) => self.select_free_id(criteria)?,
                    _ => self.resolve(payload)?,
                };
                if self.identity(id).unwrap().archived {
                    return Err(err(
                        "invalid_transition",
                        "Agent archivé : affectation refusée",
                    ));
                }
                if self.active(id).is_some() {
                    return Err(ApiError::new(
                        "already_assigned",
                        "Une seule affectation active par identité",
                    )
                    .with_details(json!({"agent_id": id})));
                }
                let parent = self.resolve_parent(payload)?;
                if parent == Some(id) {
                    return Err(err(
                        "validation_failed",
                        "Un agent ne peut pas être son propre parent",
                    ));
                }
                if let Some(p) = parent {
                    if self.ancestors(p).contains(&id) {
                        return Err(err("validation_failed", "Cycle parent/sous-worker refusé"));
                    }
                }
                let points = Self::parse_points(payload)?;
                let job = {
                    let j = s(payload, "job");
                    if j.is_empty() {
                        s(payload, "task")
                    } else {
                        j
                    }
                };
                if job.is_empty() {
                    return Err(err("validation_failed", "job/task requis pour affecter"));
                }
                let started_at = {
                    let st = s(payload, "started_at");
                    if st.is_empty() {
                        now_iso()
                    } else {
                        st
                    }
                };
                let task_id = {
                    let t = s(payload, "task_id");
                    if t.is_empty() {
                        crate::protocol::new_ulid()
                    } else {
                        t
                    }
                };
                let project_id = s(payload, "project_id");
                let repo_id = s(payload, "repo_id");
                // 3bis.3/3bis.5 : preuve spawn et skills valides avant
                // toute mutation (un refus laisse l'identite libre).
                let stage = {
                    let st = s(payload, "stage");
                    if st.is_empty() {
                        s(payload, "etape")
                    } else {
                        st
                    }
                };
                let (spawn, injected) = {
                    let ident = self.identity(id).unwrap();
                    let spawn = match payload.get("spawn") {
                        Some(v) if !v.is_null() => Some(validate_spawn(ident, v)?),
                        _ => None,
                    };
                    (spawn, injected_skills(ident, payload)?)
                };
                self.assignments.push(Assignment {
                    assignment_id: crate::protocol::new_ulid(),
                    agent_id: id,
                    task_id,
                    task: s(payload, "task"),
                    job: job.clone(),
                    parent_agent_id: parent,
                    project_id: project_id.clone(),
                    repo_id: repo_id.clone(),
                    status: "running".into(),
                    status_reason: String::new(),
                    started_at,
                    ended_at: None,
                    outcome: None,
                    summary: String::new(),
                    points,
                    estimate_pct: None,
                    estimate_label: String::new(),
                    validated: false,
                    validation_evidence: None,
                    frozen_official_pct: None,
                    spawn,
                    injected_skills: injected,
                    stage,
                });
                if let Some(p) = parent {
                    let child_name = self.identity(id).unwrap().name.clone();
                    self.push_memory(
                        p,
                        "delegation",
                        format!("Délégué à {child_name} (ID {id}) : {job}"),
                        &project_id,
                        &repo_id,
                    );
                }
                let mut events = vec![ev("agents.assigned", id, false)];
                events.extend(
                    self.ancestors(id)
                        .iter()
                        .map(|a| ev("agents.updated", *a, false)),
                );
                Ok(events)
            }
            "agents.set_job" => {
                let id = self.resolve(payload)?;
                let job = s(payload, "job");
                if job.is_empty() {
                    return Err(err("validation_failed", "job requis"));
                }
                let a = self
                    .active_mut(id)
                    .ok_or_else(|| err("invalid_transition", "Aucune affectation active"))?;
                a.job = job;
                Ok(vec![ev("agents.updated", id, true)])
            }
            "agents.define_points" => {
                let id = self.resolve(payload)?;
                let points = Self::parse_points(payload)?;
                if points.is_empty() {
                    return Err(err("validation_failed", "points requis (poids > 0)"));
                }
                let a = self
                    .active_mut(id)
                    .ok_or_else(|| err("invalid_transition", "Aucune affectation active"))?;
                if !a.points.is_empty() {
                    return Err(err(
                        "validation_failed",
                        "Poids figés pendant le run : révision de plan explicite requise",
                    ));
                }
                a.points = points;
                let mut events = vec![ev("agents.progress_changed", id, true)];
                events.extend(
                    self.ancestors(id)
                        .iter()
                        .map(|x| ev("agents.progress_changed", *x, true)),
                );
                Ok(events)
            }
            "agents.declare_estimate" => {
                let id = self.resolve(payload)?;
                let pct = payload
                    .get("estimate_pct")
                    .or_else(|| payload.get("estimate"))
                    .and_then(|v| v.as_u64());
                let pct = match pct {
                    Some(p) if p <= 99 => p,
                    _ => {
                        return Err(err(
                            "validation_failed",
                            "Estimation déclarée : entier 0-99, jamais 100",
                        ))
                    }
                };
                if self.frozen_chain(id) {
                    return Err(err(
                        "invalid_transition",
                        "blocked/failed : progression figée",
                    ));
                }
                let a = self
                    .active_mut(id)
                    .ok_or_else(|| err("invalid_transition", "Aucune affectation active"))?;
                a.estimate_pct = Some(pct);
                let label = s(payload, "label");
                if !label.is_empty() {
                    a.estimate_label = label;
                }
                Ok(vec![ev("agents.progress_changed", id, true)])
            }
            "agents.prove_point" => {
                let id = self.resolve(payload)?;
                let point_id = s(payload, "point_id");
                if !evidence_ok(payload.get("evidence")) {
                    return Err(ApiError::new(
                        "proof_missing",
                        "Point sans preuve vérifiable : progression inchangée",
                    )
                    .with_details(json!({"point_id": point_id})));
                }
                if self.frozen_chain(id) {
                    return Err(err(
                        "invalid_transition",
                        "blocked/failed : progression figée, preuve refusée",
                    ));
                }
                let evidence = payload.get("evidence").cloned();
                let a = self
                    .active_mut(id)
                    .ok_or_else(|| err("invalid_transition", "Aucune affectation active"))?;
                let point = a
                    .points
                    .iter_mut()
                    .find(|p| p.point_id == point_id)
                    .ok_or_else(|| err("not_found", "Point vérifiable inconnu"))?;
                if point.proven {
                    return Err(err("validation_failed", "Point déjà prouvé"));
                }
                point.proven = true;
                point.evidence = evidence;
                point.proven_at = Some(now_iso());
                let mut events = vec![ev("agents.progress_changed", id, true)];
                events.extend(
                    self.ancestors(id)
                        .iter()
                        .map(|x| ev("agents.progress_changed", *x, true)),
                );
                Ok(events)
            }
            "agents.validate" => {
                let id = self.resolve(payload)?;
                if !evidence_ok(payload.get("evidence")) {
                    return Err(err("proof_missing", "Validation sans preuve du validateur"));
                }
                let evidence = payload.get("evidence").cloned();
                let a = self
                    .active_mut(id)
                    .ok_or_else(|| err("invalid_transition", "Aucune affectation active"))?;
                if a.points.is_empty() || !a.points.iter().all(|p| p.proven) {
                    return Err(err(
                        "proof_missing",
                        "Validation refusée : points non prouvés restants",
                    ));
                }
                a.validated = true;
                a.validation_evidence = evidence;
                // État final jamais coalescé perdu : émission immédiate.
                let mut events = vec![ev("agents.progress_changed", id, false)];
                events.extend(
                    self.ancestors(id)
                        .iter()
                        .map(|x| ev("agents.progress_changed", *x, false)),
                );
                Ok(events)
            }
            "agents.set_status" => {
                let id = self.resolve(payload)?;
                let status = s(payload, "status");
                if !matches!(status.as_str(), "running" | "blocked" | "failed" | "done") {
                    return Err(err(
                        "validation_failed",
                        "Statut running|blocked|failed|done",
                    ));
                }
                let current = self
                    .active(id)
                    .map(|a| a.status.clone())
                    .ok_or_else(|| err("invalid_transition", "Aucune affectation active"))?;
                let legal = match (current.as_str(), status.as_str()) {
                    (a, b) if a == b => true,
                    ("running", "blocked" | "failed" | "done") => true,
                    ("blocked", "running" | "failed" | "done") => true,
                    ("failed", "running") => true, // reprise explicite, dégel
                    _ => false,
                };
                if !legal {
                    return Err(ApiError::new(
                        "invalid_transition",
                        "Transition de statut illégale",
                    )
                    .with_details(json!({"from": current, "to": status})));
                }
                let frozen = if status == "blocked" || status == "failed" {
                    self.active(id).and_then(Self::own_official)
                } else {
                    None
                };
                let reason = s(payload, "reason");
                let a = self.active_mut(id).unwrap();
                a.status = status;
                a.status_reason = reason;
                a.frozen_official_pct = frozen;
                // Statut : émission immédiate, hors coalescing, jamais perdue (§10.4).
                let mut events = vec![ev("agents.status_changed", id, false)];
                events.extend(
                    self.ancestors(id)
                        .iter()
                        .map(|x| ev("agents.updated", *x, false)),
                );
                Ok(events)
            }
            "agents.unassign" => {
                let id = self.resolve(payload)?;
                let idx = self
                    .assignments
                    .iter()
                    .position(|a| a.agent_id == id && a.ended_at.is_none())
                    .ok_or_else(|| {
                        err("invalid_transition", "Aucune affectation active à clôturer")
                    })?;
                let outcome = {
                    let o = s(payload, "outcome");
                    if o.is_empty() {
                        self.assignments[idx].status.clone()
                    } else {
                        o
                    }
                };
                let summary = s(payload, "summary");
                let ancestors = self.ancestors(id);
                let orphans = self.children(id);
                {
                    let a = &mut self.assignments[idx];
                    a.ended_at = Some(now_iso());
                    a.outcome = Some(outcome.clone());
                    a.summary = summary.clone();
                    if outcome == "done" || outcome == "failed" || outcome == "blocked" {
                        a.status = outcome.clone();
                    }
                }
                let (job, project, repo) = {
                    let a = &self.assignments[idx];
                    (a.job.clone(), a.project_id.clone(), a.repo_id.clone())
                };
                self.push_memory(
                    id,
                    "run",
                    format!("{job} — issue {outcome}. {summary}"),
                    &project,
                    &repo,
                );
                self.push_memory(id, "task", format!("{job} ({outcome})"), &project, &repo);
                // 3bis.7 : lecon et delegations de fin de run (historique
                // separe par projet/repo via memory_export).
                let lesson = s(payload, "lesson");
                if !lesson.is_empty() {
                    self.push_memory(id, "lesson", lesson, &project, &repo);
                }
                for delegated in str_list(payload, "delegations") {
                    self.push_memory(id, "delegation", delegated, &project, &repo);
                }
                let mut events = vec![ev("agents.unassigned", id, false)];
                events.extend(ancestors.iter().map(|x| ev("agents.updated", *x, false)));
                events.extend(
                    orphans
                        .iter()
                        .map(|x| ev("agents.orphan_detected", *x, false)),
                );
                Ok(events)
            }
            "agents.record_memory" => {
                let id = self.resolve(payload)?;
                let kind = s(payload, "kind");
                if !matches!(kind.as_str(), "run" | "task" | "delegation" | "lesson") {
                    return Err(err("validation_failed", "kind run|task|delegation|lesson"));
                }
                let text = s(payload, "text");
                if text.is_empty() {
                    return Err(err("validation_failed", "text requis"));
                }
                let (project, repo) = if s(payload, "project_id").is_empty() {
                    self.active(id)
                        .map(|a| (a.project_id.clone(), a.repo_id.clone()))
                        .unwrap_or_default()
                } else {
                    (s(payload, "project_id"), s(payload, "repo_id"))
                };
                self.push_memory(id, &kind, text, &project, &repo);
                Ok(vec![ev("agents.updated", id, true)])
            }
            _ => Err(err("validation_failed", "Commande agents.* inconnue")),
        }
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    fn seeded() -> Registry {
        let mut r = Registry::default();
        let seed = json!({"identities": [
            {"id": 0, "name": "Eve", "role": "coordinatrice générale", "category": "direction", "directory": "direction/id-000-eve"},
            {"id": 1, "name": "Bob", "role": "coordinateur", "category": "coordinateurs", "directory": "coordinateurs/id-001-bob"},
            {"id": 28, "name": "Théo", "role": "worker", "category": "workers", "directory": "workers/id-028-theo"}
        ]});
        assert_eq!(r.import_seed(&seed).unwrap(), 3);
        r
    }
    fn assign_bob(r: &mut Registry, project: &str) {
        r.apply(
            "agents.assign",
            &json!({
                "agent_id": 1, "job": "Supervision étape 2", "parent_agent_id": 0,
                "project_id": project, "repo_id": "Eve",
                "points": [{"point_id": "2.1", "weight": 30}, {"point_id": "2.2", "weight": 20}]
            }),
        )
        .unwrap();
    }
    #[test]
    fn role_range_hierarchie_corrigee_et_seed_61() {
        // Hierarchie corrigee Mathieux 25/12 : 1-5 coordinateurs, 6-15 superviseurs.
        assert_eq!(role_range("coordinateur"), Some((1, 5, "coordinateurs")));
        assert_eq!(role_range("coordinatrice"), Some((1, 5, "coordinateurs")));
        assert_eq!(role_range("superviseur"), Some((6, 15, "superviseurs")));
        assert_eq!(role_range("superviseuse"), Some((6, 15, "superviseurs")));
        assert_eq!(role_range("superviseure"), Some((6, 15, "superviseurs")));
        let seed: Value = serde_json::from_str(include_str!("../registry-seed.json")).unwrap();
        let mut r = Registry::default();
        assert_eq!(r.import_seed(&seed).unwrap(), 61);
        assert_eq!(r.identity(1).unwrap().role, "coordinateur");
        assert_eq!(r.identity(1).unwrap().family, "coordinateurs");
        assert_eq!(r.identity(5).unwrap().role, "coordinateur");
        assert_eq!(r.identity(6).unwrap().role, "superviseur");
        assert_eq!(r.identity(7).unwrap().name, "Phil");
        assert_eq!(r.identity(11).unwrap().role, "superviseur");
        assert_eq!(r.identity(11).unwrap().family, "superviseurs");
        assert_eq!(r.identity(15).unwrap().role, "superviseur");
        assert_eq!(r.import_seed(&seed).unwrap(), 0, "double import idempotent");
        assert!(r.divergences.is_empty(), "{:?}", r.divergences);
    }
    #[test]
    fn seed_idempotent_et_divergence_signalee() {
        let mut r = seeded();
        let seed = json!({"identities": [{"id": 1, "name": "Robert", "role": "coordinateur"}]});
        assert_eq!(r.import_seed(&seed).unwrap(), 0);
        assert_eq!(r.identity(1).unwrap().name, "Bob");
        assert_eq!(r.divergences.len(), 1);
    }
    #[test]
    fn double_affectation_refusee_et_historique_separe() {
        let mut r = seeded();
        assign_bob(&mut r, "projet-a");
        let e = r
            .apply("agents.assign", &json!({"agent_id": 1, "job": "Autre"}))
            .unwrap_err();
        assert_eq!(e.code, "already_assigned");
        r.apply(
            "agents.unassign",
            &json!({"agent_id": 1, "outcome": "done", "summary": "A fini"}),
        )
        .unwrap();
        assign_bob(&mut r, "projet-b");
        assert_eq!(
            r.history(1, "projet-a", "")["history"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            r.history(1, "projet-b", "")["history"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let export = r.memory_export(1).unwrap();
        let history = export["history_md"].as_str().unwrap();
        assert!(history.contains("### projet-a / Eve"));
        assert!(history.contains("### projet-b / Eve"));
    }
    #[test]
    fn progression_officielle_ponderee_estimation_separee_plafond_99() {
        let mut r = seeded();
        assign_bob(&mut r, "eve-core");
        assert_eq!(r.card(1).unwrap()["progress_official_pct"], 0);
        // Sans preuve : refus, inchangée.
        let e = r
            .apply(
                "agents.prove_point",
                &json!({"agent_id": 1, "point_id": "2.1"}),
            )
            .unwrap_err();
        assert_eq!(e.code, "proof_missing");
        r.apply(
            "agents.prove_point",
            &json!({"agent_id": 1, "point_id": "2.1", "evidence": "cargo test: ok"}),
        )
        .unwrap();
        assert_eq!(r.card(1).unwrap()["progress_official_pct"], 60); // 30/50
        r.apply(
            "agents.declare_estimate",
            &json!({"agent_id": 1, "estimate_pct": 80}),
        )
        .unwrap();
        let card = r.card(1).unwrap();
        assert_eq!(card["progress_official_pct"], 60);
        assert_eq!(card["progress_estimate_pct"], 80);
        assert_eq!(
            r.apply(
                "agents.declare_estimate",
                &json!({"agent_id": 1, "estimate_pct": 100})
            )
            .unwrap_err()
            .code,
            "validation_failed"
        );
        r.apply(
            "agents.prove_point",
            &json!({"agent_id": 1, "point_id": "2.2", "evidence": "commit abc"}),
        )
        .unwrap();
        assert_eq!(r.card(1).unwrap()["progress_official_pct"], 99); // plafond avant validation
        r.apply(
            "agents.validate",
            &json!({"agent_id": 1, "evidence": "validateur étape: PASS"}),
        )
        .unwrap();
        assert_eq!(r.card(1).unwrap()["progress_official_pct"], 100);
    }
    #[test]
    fn parent_agregat_officiel_et_blocked_fige() {
        let mut r = seeded();
        assign_bob(&mut r, "eve-core");
        r.apply(
            "agents.assign",
            &json!({
                "agent_id": 28, "job": "Point worker", "parent_agent_id": 1,
                "project_id": "eve-core", "repo_id": "Eve",
                "points": [{"point_id": "w1", "weight": 50}]
            }),
        )
        .unwrap();
        r.apply(
            "agents.prove_point",
            &json!({"agent_id": 28, "point_id": "w1", "evidence": "test ok"}),
        )
        .unwrap();
        // Bob : (0 + 50) / (50 + 50) = 50, estimation de Théo exclue.
        r.apply(
            "agents.declare_estimate",
            &json!({"agent_id": 28, "estimate_pct": 99}),
        )
        .unwrap();
        let bob = r.card(1).unwrap();
        assert_eq!(bob["progress_official_pct"], 50);
        assert_eq!(bob["sub_worker_count"], 1);
        assert_eq!(bob["sub_workers"][0]["name"], "Théo");
        assert_eq!(r.card(0).unwrap()["progress_official_pct"], Value::Null);
        // Blocked : figé, preuve refusée, dénominateur inchangé.
        r.apply(
            "agents.set_status",
            &json!({"agent_id": 28, "status": "blocked", "reason": "attente"}),
        )
        .unwrap();
        assert_eq!(r.card(28).unwrap()["progress_official_pct"], 99);
        assert_eq!(r.card(1).unwrap()["points_total_weight"], 100);
        // done -> running illégal sans nouvelle affectation.
        r.apply(
            "agents.set_status",
            &json!({"agent_id": 28, "status": "done"}),
        )
        .unwrap();
        assert_eq!(
            r.apply(
                "agents.set_status",
                &json!({"agent_id": 28, "status": "running"})
            )
            .unwrap_err()
            .code,
            "invalid_transition"
        );
    }
    #[test]
    fn identite_jamais_reutilisee() {
        let mut r = seeded();
        assert_eq!(
            r.apply(
                "agents.create",
                &json!({"agent_id": 1, "name": "Nouveau", "role": "coordinateur"})
            )
            .unwrap_err()
            .code,
            "name_taken"
        );
        assert_eq!(
            r.apply(
                "agents.create",
                &json!({"agent_id": 2, "name": "Bob", "role": "coordinateur"})
            )
            .unwrap_err()
            .code,
            "name_taken"
        );
        assert_eq!(
            r.apply(
                "agents.create",
                &json!({"agent_id": 30, "name": "Zed", "role": "superviseur"})
            )
            .unwrap_err()
            .code,
            "id_out_of_range"
        );
        r.apply("agents.archive", &json!({"agent_id": 28})).unwrap();
        assert_eq!(
            r.apply(
                "agents.create",
                &json!({"agent_id": 28, "name": "Autre", "role": "worker"})
            )
            .unwrap_err()
            .code,
            "name_taken"
        );
    }
    #[test]
    fn poids_borne_et_progression_sans_overflow() {
        let mut r = seeded();
        // Borne haute : 1_000_001 refusé, 1_000_000 accepté.
        let e = r
            .apply(
                "agents.assign",
                &json!({"agent_id": 1, "job": "Trop lourd",
                        "points": [{"point_id": "p1", "weight": 1_000_001}]}),
            )
            .unwrap_err();
        assert_eq!(e.code, "validation_failed");
        r.apply(
            "agents.assign",
            &json!({"agent_id": 1, "job": "Borne haute",
                    "points": [{"point_id": "p1", "weight": 1_000_000}]}),
        )
        .unwrap();
        // Registre hérité/persisté avec poids extrêmes : le calcul ne doit
        // ni paniquer (overflow debug) ni boucler (wrap release).
        let a = r.assignments.iter_mut().find(|a| a.agent_id == 1).unwrap();
        let mk = |id: &str, proven: bool| Point {
            point_id: id.into(),
            title: id.into(),
            weight: u64::MAX,
            proven,
            evidence: None,
            proven_at: None,
        };
        a.points = vec![mk("p1", true), mk("p2", false)];
        let card = r.card(1).unwrap();
        assert_eq!(card["progress_official_pct"], 50);
        assert_eq!(card["progress_own_pct"], 50);
        assert_eq!(card["points_proven_weight"], u64::MAX);
        assert_eq!(card["points_total_weight"], u64::MAX); // saturé, jamais wrap
    }

    #[test]
    fn registre_61_testeurs_metadonnees_refresh_et_compat_persistee() {
        // Persisté 51 sans les nouveaux champs : serde default, aucun crash.
        let old: Registry = serde_json::from_value(json!({"identities":[
            {"agent_id":37,"name":"Iris","role":"worker","category":"workers","directory":"workers/id-037-iris"}
        ]})).unwrap();
        assert_eq!(old.card(37).unwrap()["family"], "");
        assert_eq!(old.card(37).unwrap()["tags"], json!([]));
        // Resync seed61 sur existant même id/nom/rôle : métadonnées rafraîchies,
        // testeur/testeuse 51-60 importés, 0 divergence.
        let mut r = old;
        let seed = json!({"identities":[
            {"id":37,"name":"Iris","role":"worker","family":"workers","subcategory":"backend/jobs-integrations",
             "specialty":"jobs et intégrations","tags":["jobs","files"],"path":"workers/backend/jobs-integrations/id-037-iris",
             "skills":{"model_invoked":["mp-tdd"],"manual_named":["security-audit"],"user_invoked_on_mathieux_demand":[]}},
            {"id":51,"name":"Hugo","role":"testeur","family":"testeurs","subcategory":"fonctionnel-regression",
             "specialty":"tests fonctionnels","tags":["régression"],"path":"testeurs/fonctionnel-regression/id-051-hugo",
             "skills":{"model_invoked":["mp-tdd"]}},
            {"id":52,"name":"Mia","role":"testeuse","category":"testeurs","directory":"testeurs/id-052-mia"}
        ]});
        assert_eq!(r.import_seed(&seed).unwrap(), 2);
        assert!(r.divergences.is_empty(), "{:?}", r.divergences);
        let iris = r.card(37).unwrap();
        assert_eq!(iris["family"], "workers");
        assert_eq!(iris["subcategory"], "backend/jobs-integrations");
        assert_eq!(iris["specialty"], "jobs et intégrations");
        assert_eq!(iris["tags"], json!(["jobs", "files"]));
        assert_eq!(iris["skills"]["model_invoked"], json!(["mp-tdd"]));
        assert_eq!(
            iris["directory"],
            "workers/backend/jobs-integrations/id-037-iris"
        );
        assert_eq!(r.card(51).unwrap()["family"], "testeurs");
        assert_eq!(r.card(52).unwrap()["category"], "testeurs");
        // Divergence nom/rôle : signalée, métadonnées NON rafraîchies.
        let bad =
            json!({"identities":[{"id":37,"name":"Autre","role":"worker","specialty":"écrasé"}]});
        assert_eq!(r.import_seed(&bad).unwrap(), 0);
        assert_eq!(r.divergences.len(), 1);
        assert_eq!(r.card(37).unwrap()["specialty"], "jobs et intégrations");
        // create/set_role : métadonnées optionnelles.
        r.apply(
            "agents.create",
            &json!({"agent_id":53,"name":"Noah","role":"testeur",
            "family":"testeurs","subcategory":"ui-responsive","specialty":"UI responsive",
            "tags":["ui"],"path":"testeurs/ui-responsive/id-053-noah",
            "skills":{"model_invoked":["ui-review"]}}),
        )
        .unwrap();
        assert_eq!(r.card(53).unwrap()["subcategory"], "ui-responsive");
        r.apply(
            "agents.set_role",
            &json!({"agent_id":53,"role":"testeur","specialty":"UI + a11y"}),
        )
        .unwrap();
        assert_eq!(r.card(53).unwrap()["specialty"], "UI + a11y");
        assert_eq!(r.card(53).unwrap()["family"], "testeurs");
    }
    #[test]
    fn snapshot_assignments_memory_pour_compteurs_et_journal() {
        let mut r = seeded();
        assign_bob(&mut r, "status-source");
        r.apply(
            "agents.set_status",
            &json!({"agent_id": 1, "status": "done", "reason": "preuve"}),
        )
        .unwrap();
        r.apply(
            "agents.unassign",
            &json!({"agent_id": 1, "outcome": "done", "summary": "preuve"}),
        )
        .unwrap();
        let snap = r.snapshot();
        assert_eq!(snap["assignments"][0]["agent_id"], 1);
        assert_eq!(snap["assignments"][0]["outcome"], "done");
        assert!(snap["assignments"][0]["ended_at"].is_string());
        assert!(!snap["memory"]["1"].as_array().unwrap().is_empty());
        assert_eq!(r.latest_assignment(1)["outcome"], "done");
    }
    fn seeded61() -> Registry {
        let mut r = Registry::default();
        let seed = json!({"identities": [
            {"id": 2, "name": "Kevin", "role": "coordinateur", "family": "coordinateurs",
             "subcategory": "coordination", "specialty": "backend API/WebSocket",
             "tags": ["backend", "api", "websocket"], "path": "coordinateurs/id-002-kevin",
             "skills": {"core_socle": ["mp-grilling"], "model_invoked": ["mp-code-review", "ponytail-review"],
                        "manual_named": ["security-audit"], "user_invoked_on_mathieux_demand": ["mp-implement"]}},
            {"id": 28, "name": "Theo", "role": "worker", "family": "workers",
             "subcategory": "backend/api-serveur", "specialty": "API serveur",
             "tags": ["api", "websocket"], "path": "workers/backend/id-028-theo",
             "skills": {"model_invoked": ["mp-tdd", "ponytail-review"],
                        "manual_named": ["security-audit"], "user_invoked_on_mathieux_demand": ["mp-implement"]}},
            {"id": 29, "name": "Eva", "role": "worker", "family": "workers",
             "subcategory": "backend/api-serveur", "specialty": "API serveur",
             "tags": ["api"], "path": "workers/backend/id-029-eva",
             "skills": {"model_invoked": ["mp-tdd"], "manual_named": [], "user_invoked_on_mathieux_demand": []}}
        ]});
        assert_eq!(r.import_seed(&seed).unwrap(), 3);
        r
    }
    #[test]
    fn selection_libre_criteres_et_aucun_libre_type() {
        let mut r = seeded61();
        r.apply("agents.assign", &json!({"agent_id": 28, "job": "API"}))
            .unwrap();
        let sel = r.select_free(&json!({"family": "workers", "subcategory": "backend/api-serveur", "tags": ["api"]})).unwrap();
        assert_eq!(sel["agent_id"], 29);
        r.apply("agents.assign", &json!({"select": {"family": "workers", "subcategory": "backend/api-serveur"}, "job": "API 2"})).unwrap();
        assert_eq!(r.card(29).unwrap()["status"], "running");
        let e = r
            .select_free(&json!({"family": "workers", "subcategory": "backend/api-serveur"}))
            .unwrap_err();
        assert_eq!(e.code, "no_free_agent");
        let e = r
            .apply("agents.assign", &json!({"agent_id": 29, "job": "bis"}))
            .unwrap_err();
        assert_eq!(e.code, "already_assigned");
    }
    #[test]
    fn spawn_preuve_identite_et_skills_injectes_selon_etape() {
        let mut r = seeded61();
        let spawn = json!({"agent_id": 28, "name": "Theo", "role": "worker", "family": "workers",
            "subcategory": "backend/api-serveur", "directory": "workers/backend/id-028-theo",
            "files_loaded": ["AGENTS.md", "PROFILE.md", "HISTORY.md"]});
        let e = r
            .apply(
                "agents.assign",
                &json!({"agent_id": 28, "job": "API", "spawn": spawn,
            "stage": "implementation", "user_skills": ["mp-implement"]}),
            )
            .unwrap_err();
        assert_eq!(e.code, "user_invoked_requires_mathieux");
        assert_eq!(r.card(28).unwrap()["status"], "idle");
        let e = r
            .apply(
                "agents.assign",
                &json!({"agent_id": 28, "job": "API", "spawn": spawn,
            "manual_skills": ["ponytail-help"]}),
            )
            .unwrap_err();
        assert_eq!(e.code, "skill_not_authorized");
        let mut bad = spawn.clone();
        bad["files_loaded"] = json!(["AGENTS.md", "PROFILE.md"]);
        let e = r
            .apply(
                "agents.assign",
                &json!({"agent_id": 28, "job": "API", "spawn": bad}),
            )
            .unwrap_err();
        assert_eq!(e.code, "proof_missing");
        r.apply(
            "agents.assign",
            &json!({"agent_id": 28, "job": "API", "spawn": spawn,
            "stage": "grill", "manual_skills": ["security-audit"],
            "project_id": "eve-core", "repo_id": "Eve"}),
        )
        .unwrap();
        let card = r.card(28).unwrap();
        assert_eq!(card["identity_loaded"], true);
        assert_eq!(card["free"], false);
        let injected: Vec<&str> = card["injected_skills"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(injected.contains(&"mp-tdd") && injected.contains(&"security-audit"));
        assert!(
            !injected.contains(&"ponytail-review"),
            "ponytail jamais en grill: {injected:?}"
        );
        assert_eq!(card["spawn"]["files_loaded"].as_array().unwrap().len(), 3);
        let export = r.export_v5();
        let a = &export["agents"][0];
        assert_eq!(a["identity_id"], 28);
        assert_eq!(a["family"], "workers");
        assert_eq!(a["subcategory"], "backend/api-serveur");
        assert!(a["tags"].as_array().unwrap().iter().any(|t| t == "api"));
        assert_eq!(a["identity_loaded"], true);
        assert!(a["injected_skills"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t == "mp-tdd"));
    }
    #[test]
    fn fin_run_libere_memoire_par_projet_repo_et_reaffectation() {
        let mut r = seeded61();
        r.apply(
            "agents.assign",
            &json!({"agent_id": 2, "job": "Points 3bis",
            "project_id": "eve-core", "repo_id": "Eve"}),
        )
        .unwrap();
        r.apply(
            "agents.unassign",
            &json!({"agent_id": 2, "outcome": "failed",
            "summary": "echec prouve", "lesson": "timeout global"}),
        )
        .unwrap();
        let card = r.card(2).unwrap();
        assert_eq!(card["status"], "idle");
        assert_eq!(card["free"], true);
        let export = r.memory_export(2).unwrap();
        let history = export["history_md"].as_str().unwrap();
        assert!(history.contains("timeout global"), "{history}");
        assert!(history.contains("eve-core / Eve"), "{history}");
        assert!(history.contains("failed"), "{history}");
        r.apply("agents.assign", &json!({"agent_id": 2, "job": "Reprise"}))
            .unwrap();
        assert_eq!(r.card(2).unwrap()["status"], "running");
    }
    #[test]
    fn skills_user_demande_mathieux_ponytail_implementation_select_specialite() {
        let mut r = seeded61();
        let sel = r
            .select_free(&json!({"specialty": "api serveur",
            "tags": ["websocket"]}))
            .unwrap();
        assert_eq!(sel["agent_id"], 28);
        assert_eq!(sel["free"], true);
        r.apply(
            "agents.assign",
            &json!({"agent_id": 28, "job": "API",
            "stage": "implementation", "user_skills": ["mp-implement"],
            "mathieux_demand": true}),
        )
        .unwrap();
        let card = r.card(28).unwrap();
        let injected: Vec<&str> = card["injected_skills"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(injected.contains(&"ponytail-review"), "{injected:?}");
        assert!(injected.contains(&"mp-implement"), "{injected:?}");
    }
    #[test]
    fn redistribution_ajout_retrait_historique_preserve_rollback_v5() {
        // 3bis.10 : ajout + retrait par reimport seed, aucun doublon,
        // historique preserve ; rollback = export v5 Core, ID conserve.
        let mut r = seeded61();
        r.apply(
            "agents.assign",
            &json!({"agent_id": 28, "job": "API",
            "project_id": "eve-core", "repo_id": "Eve"}),
        )
        .unwrap();
        r.apply(
            "agents.unassign",
            &json!({"agent_id": 28, "outcome": "done",
            "summary": "ok", "lesson": "lecon redistribution"}),
        )
        .unwrap();
        let seed2 = json!({"identities": [
            {"id": 28, "name": "Theo", "role": "worker", "family": "workers",
             "subcategory": "backend/api-serveur", "specialty": "API serveur",
             "tags": ["api", "websocket"], "path": "workers/backend/id-028-theo",
             "skills": {"model_invoked": ["mp-tdd", "rest-api-design"],
                        "manual_named": [], "user_invoked_on_mathieux_demand": []}}
        ]});
        assert_eq!(r.import_seed(&seed2).unwrap(), 0);
        let card = r.card(28).unwrap();
        let model: Vec<&str> = card["skills"]["model_invoked"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(model.contains(&"rest-api-design"), "ajout: {model:?}");
        assert_eq!(card["skills"]["manual_named"].as_array().unwrap().len(), 0);
        assert!(r.memory_export(28).unwrap()["history_md"]
            .as_str()
            .unwrap()
            .contains("lecon redistribution"));
        r.apply("agents.assign", &json!({"agent_id": 28, "job": "Rollback"}))
            .unwrap();
        let export = r.export_v5();
        assert_eq!(export["agents"][0]["identity_id"], 28);
        assert_eq!(export["agents"][0]["family"], "workers");
        r.apply(
            "agents.unassign",
            &json!({"agent_id": 28, "outcome": "done",
            "summary": "rollback rejoue"}),
        )
        .unwrap();
        assert_eq!(r.export_v5()["agents"].as_array().unwrap().len(), 0);
        assert_eq!(r.card(28).unwrap()["free"], true);
    }
    #[test]
    fn export_v5_id_conserve() {
        let mut r = seeded();
        assign_bob(&mut r, "eve-core");
        let export = r.export_v5();
        assert_eq!(export["agents"][0]["agent_id"], 1);
        assert_eq!(export["agents"][0]["name"], "Bob");
        assert_eq!(export["agents"][0]["parent"], "Eve");
    }
}
