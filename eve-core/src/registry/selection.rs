//! Selection libre anti-double et resolution d'identite/parent.

use super::*;

impl Registry {
    pub fn identity(&self, id: i64) -> Option<&Identity> {
        self.identities.iter().find(|i| i.agent_id == id)
    }
    pub(super) fn identity_mut(&mut self, id: i64) -> Option<&mut Identity> {
        self.identities.iter_mut().find(|i| i.agent_id == id)
    }
    pub fn active(&self, id: i64) -> Option<&Assignment> {
        self.assignments
            .iter()
            .find(|a| a.agent_id == id && a.ended_at.is_none())
    }
    pub(super) fn active_mut(&mut self, id: i64) -> Option<&mut Assignment> {
        self.assignments
            .iter_mut()
            .find(|a| a.agent_id == id && a.ended_at.is_none())
    }
    /// Résout agent_id ou name (adapter CLI compatible status-agent : --name).
    /// Selection libre 3bis.4 : famille/sous-categorie/specialite/tags/role,
    /// non archivee, sans affectation active, plus petit ID libre.
    /// Aucun libre = no_free_agent (escalade coordinateur, pas d'usurpation).
    pub(super) fn select_free_id(&self, criteria: &Value) -> Result<i64, ApiError> {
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
    pub(super) fn resolve(&self, payload: &Value) -> Result<i64, ApiError> {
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
    pub(super) fn resolve_parent(&self, payload: &Value) -> Result<Option<i64>, ApiError> {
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
}
