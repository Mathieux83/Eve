//! Metadonnees d'identite issues du seed/payload (famille, dossier, skills).

use super::*;

/// Métadonnées 61 d'un item seed/payload ; family<-category, directory<-path.
pub(super) struct Meta {
    pub(super) family: String,
    pub(super) subcategory: String,
    pub(super) specialty: String,
    pub(super) tags: Vec<String>,
    pub(super) skills: Value,
    pub(super) directory: String,
}
pub(super) fn meta_of(item: &Value, default_family: &str) -> Meta {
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
pub(super) fn refresh_meta(ident: &mut Identity, meta: Meta) {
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
