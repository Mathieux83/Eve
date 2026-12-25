use super::*;

// ---------------------------------------------------------------------------
// T12 F3a : panneau Eve — `eve-info.json` et protocole `eve_file_write`
// ---------------------------------------------------------------------------

/// Plafonds de rendu `eve-info` (même discipline que T10 : un
/// snapshot adverse ne fait pas exploser l'UI). Le bridge réel
/// publie 7 fichiers, ~42 skills, ~12 outils.
pub(super) const MAX_CONFIG_FILES_RENDER: usize = 16;
pub(super) const MAX_SKILLS_RENDER: usize = 512;
pub(super) const MAX_TOOLS_RENDER: usize = 256;
pub(super) const MAX_CONFIG_CONTENT_BYTES: usize = 512 * 1024;
pub(super) const MAX_CURRENT_CONTENT_BYTES: usize = 600 * 1024;

/// Tronque une chaîne à `max` caractères (frontière de caractère).
pub(super) fn cap_chars(text: String, max: usize) -> String {
    if text.chars().count() <= max {
        text
    } else {
        text.chars().take(max).collect()
    }
}

/// Plafonne un contenu de fichier à 512 Kio (frontière de
/// caractère) ; retourne (contenu, plafonné ?).
pub(super) fn cap_content_bytes(text: String, max: usize) -> (String, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_string(), true)
}

/// Snapshot `eve-info.json` (T12 F3a) : settings, 7 fichiers de
/// configuration allowlistés avec sha256, skills et outils de la
/// VM d'Eve. Tous les champs tolérants : absent/null -> défaut.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveInfo {
    pub schema: Option<i64>,
    pub generated_at: Option<DateTime<FixedOffset>>,
    pub settings: EveSettings,
    pub config_files: Vec<EveConfigFile>,
    pub skills: Vec<EveSkill>,
    pub tools: Vec<EveTool>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveSettings {
    pub agent_name: String,
    /// Fait runtime : `null` côté bridge -> « non renseigné ».
    pub model: Option<String>,
    pub timezone: String,
    pub proactivity: String,
    pub hostname: String,
    pub os: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveConfigFile {
    /// `path_key` de l'allowlist (agents, soul, identity, user,
    /// memory, tools, proactive) — jamais un chemin libre.
    pub key: String,
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    pub mtime: Option<DateTime<FixedOffset>>,
    pub sha256: String,
    pub content: String,
    /// Contenu tronqué côté bridge (fichier > 512 Kio) : édition
    /// désactivée pour ce fichier.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveSkill {
    pub name: String,
    pub description: String,
    pub dir: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EveTool {
    pub name: String,
    pub version: String,
}

#[derive(Deserialize, Default)]
pub(super) struct RawEveInfo {
    #[serde(default)]
    pub(super) schema: Option<i64>,
    #[serde(default)]
    pub(super) generated_at: Option<String>,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) settings: RawEveSettings,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) config_files: Vec<RawEveConfigFile>,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) skills: Vec<RawEveSkill>,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) tools: Vec<RawEveTool>,
}

#[derive(Deserialize, Default)]
pub(super) struct RawEveSettings {
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) agent_name: String,
    #[serde(default)]
    pub(super) model: Option<String>,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) timezone: String,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) proactivity: String,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) hostname: String,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) os: String,
}

#[derive(Deserialize, Default)]
pub(super) struct RawEveConfigFile {
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) key: String,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) name: String,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) path: String,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) size_bytes: u64,
    #[serde(default)]
    pub(super) mtime: Option<String>,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) sha256: String,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) content: String,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) truncated: bool,
}

#[derive(Deserialize, Default)]
pub(super) struct RawEveSkill {
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) name: String,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) description: String,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) dir: String,
}

#[derive(Deserialize, Default)]
pub(super) struct RawEveTool {
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) name: String,
    #[serde(default, deserialize_with = "de_null_default")]
    pub(super) version: String,
}

/// Parse `eve-info.json` (T12 F3a). JSON invalide -> erreur
/// explicite ; schéma absent ou 1 accepté, tout autre rejeté
/// proprement ; champs absents/null tolérés (défauts), jamais de
/// panic. Plafonds de rendu appliqués (fichiers, skills, outils,
/// contenus et textes).
pub fn parse_eve_info(json: &str) -> Result<EveInfo, String> {
    let raw: RawEveInfo =
        serde_json::from_str(json).map_err(|e| format!("eve-info illisible : {e}"))?;
    match raw.schema {
        None | Some(1) => {}
        Some(v) => {
            return Err(format!(
                "eve-info : schéma {v} non pris en charge (attendu 1)"
            ));
        }
    }
    let mut skills: Vec<EveSkill> = raw
        .skills
        .into_iter()
        .take(MAX_SKILLS_RENDER)
        .map(|s| EveSkill {
            name: cap_chars(s.name, 256),
            description: cap_chars(s.description, 1000),
            dir: cap_chars(s.dir, 256),
        })
        .collect();
    skills.sort_by_key(|s| s.name.to_lowercase());
    Ok(EveInfo {
        schema: raw.schema,
        generated_at: raw.generated_at.as_deref().and_then(parse_ts),
        settings: EveSettings {
            agent_name: cap_chars(raw.settings.agent_name, 256),
            model: raw
                .settings
                .model
                .map(|m| cap_chars(m, 256))
                .filter(|m| !m.trim().is_empty()),
            timezone: cap_chars(raw.settings.timezone, 128),
            proactivity: cap_chars(raw.settings.proactivity, 4096),
            hostname: cap_chars(raw.settings.hostname, 256),
            os: cap_chars(raw.settings.os, 512),
        },
        config_files: raw
            .config_files
            .into_iter()
            .take(MAX_CONFIG_FILES_RENDER)
            .map(|f| {
                let (content, capped) = cap_content_bytes(f.content, MAX_CONFIG_CONTENT_BYTES);
                EveConfigFile {
                    key: cap_chars(f.key, 64),
                    name: cap_chars(f.name, 256),
                    path: cap_chars(f.path, 512),
                    size_bytes: f.size_bytes,
                    mtime: f.mtime.as_deref().and_then(parse_ts),
                    sha256: cap_chars(f.sha256, 128),
                    content,
                    truncated: f.truncated || capped,
                }
            })
            .collect(),
        skills,
        tools: raw
            .tools
            .into_iter()
            .take(MAX_TOOLS_RENDER)
            .map(|t| EveTool {
                name: cap_chars(t.name, 128),
                version: cap_chars(t.version, 256),
            })
            .collect(),
    })
}
