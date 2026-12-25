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

mod apply;
mod cards;
mod export;
mod meta;
mod payload;
mod progress;
mod seed;
mod selection;
mod skills;
#[cfg(test)]
mod tests;
mod tree;

use meta::*;
use payload::*;
use skills::*;
