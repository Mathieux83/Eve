use super::*;

// ---------------------------------------------------------------------------
// v3 : validation stricte des lignes de commande (garde-fou exécuteur)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct CommandLine {
    pub id: String,
    pub ts: Option<DateTime<FixedOffset>>,
    pub cmd: String,
    pub cwd: Option<String>,
    /// Affinité de voie (ticket 15a) : nom du worker demandeur, additif.
    pub lane: Option<String>,
    /// Tags additifs (ticket 15a) : `git:<repo>`, `heavy`, `net`, inconnus ignorés.
    pub tags: Vec<String>,
}

/// Un id sûr pour nommer des fichiers résultats : alphanumérique, `-`, `_`.
pub fn valid_command_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

#[derive(Deserialize)]
pub(super) struct RawCommandLine {
    pub(super) id: String,
    pub(super) ts: Option<String>,
    pub(super) cmd: String,
    pub(super) cwd: Option<String>,
    // Additifs 15a : absents = défauts ; champs inconnus ignorés par serde
    // (rétrocompatibilité ascendante, un ancien exécuteur lit aussi ces lignes).
    #[serde(default)]
    pub(super) lane: Option<String>,
    #[serde(default)]
    pub(super) tags: Vec<String>,
}

/// Bornes 15a : lane/tags ≤ 64 caractères, sans caractère de contrôle.
pub(super) fn valid_lane_or_tag(value: &str) -> bool {
    !value.is_empty() && value.chars().count() <= 64 && !value.chars().any(|c| c.is_control())
}

/// Valide une ligne de `commands.jsonl` avant toute exécution.
pub fn parse_command_line(line: &str) -> Result<CommandLine, String> {
    let raw: RawCommandLine =
        serde_json::from_str(line.trim()).map_err(|e| format!("JSON invalide : {e}"))?;
    if !valid_command_id(&raw.id) {
        return Err(format!("id de commande refusé : {:?}", raw.id));
    }
    if raw.cmd.trim().is_empty() {
        return Err("commande vide refusée".to_string());
    }
    // Validation bornée 15a : un tag mal formé ne doit jamais faire
    // exécuter une commande sans son mutex (`git:` sans repo = invalide).
    if let Some(lane) = &raw.lane {
        if !valid_lane_or_tag(lane) {
            return Err(format!("lane refusée : {lane:?}"));
        }
    }
    if raw.tags.len() > 8 {
        return Err(format!("trop de tags : {} > 8", raw.tags.len()));
    }
    let mut git_tags = 0usize;
    for tag in &raw.tags {
        if !valid_lane_or_tag(tag) {
            return Err(format!("tag refusé : {tag:?}"));
        }
        if let Some(repo) = tag_git_repo(tag) {
            git_tags += 1;
            if repo.trim().is_empty() {
                return Err("tag git: sans repo refusé".to_string());
            }
        }
    }
    if git_tags > 1 {
        return Err("plusieurs tags git: refusés (un seul repo par commande)".to_string());
    }
    Ok(CommandLine {
        id: raw.id,
        ts: raw.ts.as_deref().and_then(parse_ts),
        cmd: raw.cmd,
        cwd: raw.cwd.filter(|c| !c.trim().is_empty()),
        lane: raw.lane,
        tags: raw.tags,
    })
}

/// Repo d'un tag `git:<repo>` : préfixe reconnu insensible à la casse
/// (`GIT:Eve` accepté, revue 15a) ; le repo garde sa casse d'origine.
pub(super) fn tag_git_repo(tag: &str) -> Option<&str> {
    tag.get(..4)
        .filter(|prefix| prefix.eq_ignore_ascii_case("git:"))
        .map(|_| &tag[4..])
}

/// Repo du tag `git:<repo>` (unique, validé au parsing), si présent.
pub fn git_repo_tag(line: &CommandLine) -> Option<&str> {
    line.tags
        .iter()
        .find_map(|t| tag_git_repo(t))
        .map(|repo| repo.trim())
        .filter(|repo| !repo.is_empty())
}

/// Commande lourde : tag explicite `heavy` seul (casse insensible ;
/// défaut spec 15a, pas d'heuristique automatique non demandée).
pub fn is_heavy(line: &CommandLine) -> bool {
    line.tags.iter().any(|t| t.eq_ignore_ascii_case("heavy"))
}

/// Commande réseau : tag `net` (casse insensible), ou `gh` détecté.
pub fn is_net(line: &CommandLine) -> bool {
    line.tags.iter().any(|t| t.eq_ignore_ascii_case("net")) || is_gh(line)
}

/// Sépare les lignes valides des erreurs (lignes vides ignorées).
#[cfg(test)]
pub fn parse_command_lines(jsonl: &str) -> (Vec<CommandLine>, Vec<String>) {
    let mut valid = Vec::new();
    let mut errors = Vec::new();
    for line in jsonl.lines() {
        if line.trim().is_empty() {
            continue;
        }
        match parse_command_line(line) {
            Ok(c) => valid.push(c),
            Err(e) => errors.push(e),
        }
    }
    (valid, errors)
}
