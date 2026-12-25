//! Skills injectes au spawn selon l'etape, validation du spawn prouve.

use super::*;

pub(super) fn skill_mode(skills: &Value, key: &str) -> Vec<String> {
    str_list(skills, key)
}
pub(super) fn is_ponytail(skill: &str) -> bool {
    skill == "ponytail" || skill.starts_with("ponytail-")
}
/// Ponytail : implementation/revue/audit seulement, jamais grill ni spec (3bis.5).
pub(super) fn stage_allows_ponytail(stage: &str) -> bool {
    let st = stage.trim().to_ascii_lowercase();
    ["implement", "review", "revue", "audit"]
        .iter()
        .any(|k| st.contains(k))
}
pub(super) fn skill_err(skill: &str, id: i64, msg: &str) -> ApiError {
    ApiError::new("skill_not_authorized", msg).with_details(json!({"skill": skill, "agent_id": id}))
}
/// Injection 3bis.5 : socle + model_invoked (ou sous-ensemble demande),
/// manual_named seulement si nomme, user_invoked seulement demande Mathieux.
pub(super) fn injected_skills(ident: &Identity, payload: &Value) -> Result<Vec<String>, ApiError> {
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
pub(super) fn validate_spawn(ident: &Identity, spawn: &Value) -> Result<Value, ApiError> {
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

pub(super) fn evidence_ok(v: Option<&Value>) -> bool {
    match v {
        Some(Value::String(t)) => !t.trim().is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        _ => false,
    }
}
