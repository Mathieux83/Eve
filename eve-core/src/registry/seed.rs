//! Import du seed des identites (idempotent, divergences signalees).

use super::*;

impl Registry {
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
}
