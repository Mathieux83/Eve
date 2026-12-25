use super::*;

pub(super) fn strip_quotes(value: &str) -> String {
    let v = value.trim();
    if v.len() >= 2
        && ((v.starts_with('\'') && v.ends_with('\'')) || (v.starts_with('"') && v.ends_with('"')))
    {
        v[1..v.len() - 1].to_string()
    } else {
        v.to_string()
    }
}

/// Parse le frontmatter YAML borné d'un SKILL.md → (nom, description).
/// Cas dégradés tolérés : repli sur le nom du dossier, description vide.
/// Borné : seul le bloc `---` initial est lu (200 lignes max),
/// description tronquée à 240 caractères.
pub fn parse_skill_frontmatter(content: &str, dir_name: &str) -> (String, String) {
    let mut name: Option<String> = None;
    let mut description: Option<String> = None;
    let mut lines = content.lines();
    if let Some(first) = lines.next() {
        if first.trim() == "---" {
            let mut block: Vec<&str> = Vec::new();
            for line in lines.by_ref().take(200) {
                if line.trim() == "---" {
                    break;
                }
                block.push(line);
            }
            let mut i = 0;
            while i < block.len() {
                let line = block[i];
                i += 1;
                let Some((key, value)) = line.split_once(':') else {
                    continue;
                };
                let key = key.trim().to_lowercase();
                if key != "name" && key != "description" {
                    continue;
                }
                let mut value = value.trim().to_string();
                if matches!(value.as_str(), ">" | "|" | ">-" | "|-" | ">+" | "|+") {
                    // Bloc replié/littéral : lignes indentées suivantes.
                    let mut parts: Vec<String> = Vec::new();
                    while i < block.len()
                        && (block[i].starts_with(' ') || block[i].starts_with('\t'))
                    {
                        let part = block[i].trim();
                        if !part.is_empty() {
                            parts.push(part.to_string());
                        }
                        i += 1;
                    }
                    value = parts.join(" ");
                }
                let value = strip_quotes(&value);
                if key == "name" && name.is_none() && !value.is_empty() {
                    name = Some(value);
                } else if key == "description" && description.is_none() {
                    description = Some(value);
                }
            }
        }
    }
    (
        name.unwrap_or_else(|| dir_name.to_string()),
        truncate_chars(&description.unwrap_or_default(), 240),
    )
}

pub(super) fn settings_string(
    settings: &serde_json::Value,
    key: &str,
    max_chars: usize,
) -> Option<String> {
    settings
        .get(key)
        .and_then(|v| v.as_str())
        .map(|s| truncate_chars(s.trim(), max_chars))
        .filter(|s| !s.is_empty())
}

pub(super) fn agent_name(roots: &Roots) -> String {
    if roots.validate().is_err() {
        return roots.agent_name.clone();
    }
    let path = roots.config_path(ConfigKey::Identity);
    if let Some(content) = read_bounded_string(&path, MAX_SKILL_BYTES as u64) {
        for line in content.lines() {
            if let Some(idx) = line.find("**Name:**") {
                let value = line[idx + "**Name:**".len()..].trim();
                if !value.is_empty() {
                    return truncate_chars(value, MAX_NAME_CHARS);
                }
            }
        }
    }
    roots.agent_name.clone()
}

pub(super) fn timezone_fallback(roots: &Roots, now: DateTime<Local>) -> String {
    if let Some(content) = read_bounded_string(&roots.timezone_path, 4096) {
        let tz = content.trim();
        if !tz.is_empty() {
            return truncate_chars(tz, MAX_NAME_CHARS);
        }
    }
    now.format("%:z").to_string()
}

pub(super) fn proactivity_fallback(roots: &Roots) -> String {
    if roots.validate().is_err() {
        return String::new();
    }
    let path = roots.config_path(ConfigKey::Proactive);
    let Some(content) = read_bounded_string(&path, MAX_SKILL_BYTES as u64) else {
        return String::new();
    };
    let mut parts: Vec<&str> = Vec::new();
    let mut total = 0usize;
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        total += line.chars().count() + 1;
        parts.push(line);
        if total >= 280 {
            break;
        }
    }
    truncate_chars(&parts.join(" "), 280)
}

pub(super) fn hostname(roots: &Roots) -> String {
    if let Some(content) = read_bounded_string(&roots.hostname_path, 4096) {
        let host = content.trim();
        if !host.is_empty() {
            return truncate_chars(host, MAX_NAME_CHARS);
        }
    }
    truncate_chars(
        &std::env::var("HOSTNAME").unwrap_or_else(|_| "unknown".to_string()),
        MAX_NAME_CHARS,
    )
}

pub(super) fn os_name(roots: &Roots) -> String {
    let Some(content) = read_bounded_string(&roots.os_release_path, 16 * 1024) else {
        return "unknown".to_string();
    };
    let mut fallback: Option<String> = None;
    for line in content.lines() {
        if let Some((key, value)) = line.split_once('=') {
            match key.trim() {
                "PRETTY_NAME" => return truncate_chars(&strip_quotes(value), MAX_NAME_CHARS),
                "NAME" => fallback = Some(strip_quotes(value)),
                _ => {}
            }
        }
    }
    truncate_chars(
        &fallback.unwrap_or_else(|| "unknown".to_string()),
        MAX_NAME_CHARS,
    )
}

pub(super) fn config_file_entry(roots: &Roots, key: ConfigKey) -> serde_json::Value {
    let path = roots.config_path(key);
    // HOME invalide ou fichier absent/illisible : entrée dégradée
    // (contenu vide, sha du vide), sans toucher au système de fichiers
    // via un chemin relatif. Lecture streamée bornée sinon : le sha256
    // couvre le flux complet sans charger le fichier en RAM.
    let bounded = if roots.validate().is_ok() {
        read_bounded_file(&path, MAX_CONTENT_BYTES).unwrap_or_else(|_| BoundedRead::empty())
    } else {
        BoundedRead::empty()
    };
    let mut entry = serde_json::json!({
        "key": key.path_key(),
        "name": key.file_name(),
        "path": key.display_path(),
        "size_bytes": bounded.total,
        "mtime": if roots.validate().is_ok() { mtime_rfc3339(&path) } else { None },
        "sha256": bounded.sha256,
        "content": bounded_content_string(&bounded.head),
    });
    if bounded.truncated {
        entry["truncated"] = serde_json::json!(true);
    }
    entry
}

pub(super) fn skills_inventory(roots: &Roots) -> Vec<serde_json::Value> {
    let mut skills: Vec<(String, serde_json::Value)> = Vec::new();
    if roots.validate().is_err() {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(&roots.skills_dir) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let dir_path = entry.path();
        if !dir_path.is_dir() {
            continue;
        }
        let dir_name = entry.file_name().to_string_lossy().into_owned();
        let skill_md = dir_path.join("SKILL.md");
        // Lecture bornée : 64 Ko max par SKILL.md (frontmatter).
        let Some(content) = read_bounded_string(&skill_md, MAX_SKILL_BYTES as u64) else {
            continue;
        };
        let (name, description) = parse_skill_frontmatter(&content, &dir_name);
        let name = truncate_chars(&name, MAX_NAME_CHARS);
        let value = serde_json::json!({
            "name": name,
            "description": description,
            "dir": truncate_chars(&dir_name, MAX_NAME_CHARS),
        });
        skills.push((name, value));
    }
    skills.sort_by_key(|a| a.0.to_lowercase());
    skills.into_iter().map(|(_, v)| v).collect()
}

/// Génère le document eve-info complet.
/// Lecture seule : 7 fichiers allowlistés, frontmatters skills,
/// settings optionnel, hostname/OS/timezone système. Rien d'autre.
pub fn generate_eve_info(
    roots: &Roots,
    tools: &[ToolInfo],
    now: DateTime<Local>,
) -> serde_json::Value {
    let settings: serde_json::Value = if roots.validate().is_ok() {
        read_bounded_string(&roots.settings_path, 256 * 1024)
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| serde_json::json!({}))
    } else {
        serde_json::json!({})
    };
    let model = settings_string(&settings, "model", MAX_NAME_CHARS);
    let timezone = settings_string(&settings, "timezone", MAX_NAME_CHARS)
        .unwrap_or_else(|| timezone_fallback(roots, now));
    let proactivity = settings_string(&settings, "proactivity", 280)
        .unwrap_or_else(|| proactivity_fallback(roots));
    let config_files: Vec<serde_json::Value> = ConfigKey::all()
        .iter()
        .map(|key| config_file_entry(roots, *key))
        .collect();
    let tools_json: Vec<serde_json::Value> = tools
        .iter()
        .map(|t| serde_json::json!({"name": t.name, "version": t.version}))
        .collect();
    serde_json::json!({
        "schema": 1,
        "generated_at": rfc3339_secs(now),
        "settings": {
            "agent_name": agent_name(roots),
            "model": model,
            "timezone": timezone,
            "proactivity": proactivity,
            "hostname": hostname(roots),
            "os": os_name(roots),
        },
        "config_files": config_files,
        "skills": skills_inventory(roots),
        "tools": tools_json,
    })
}
