//! Génération `eve-info` et écriture protégée des fichiers de
//! configuration de l'agent.
//!
//! Allowlist fermée de 7 fichiers sous `EVE_HOME_DIR`, adressés par
//! `path_key` (énumération, aucun chemin libre ne traverse le protocole).
//! Écriture : conflit sha256, refus vide/>512 Ko, journal ouvrable, puis
//! dépôt en file `write-queue/` sous `EVE_STATE_DIR` (le rename direct
//! sur les 7 fichiers peut être refusé par l'environnement) ; l'agent
//! applique avec son outil sanctionné et dépose un accusé que le bridge
//! valide et relaie.
//! Tout est testable sur répertoire temporaire : les racines sont
//! injectées via [`Roots`], la sonde d'outils est injectable.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local};
use sha2::{Digest, Sha256};

/// Plafond de contenu (lecture tronquée au-delà, écriture refusée).
pub const MAX_CONTENT_BYTES: usize = 512 * 1024;

/// Lecture bornée d'un SKILL.md (frontmatter seulement).
pub const MAX_SKILL_BYTES: usize = 64 * 1024;

/// Plafond des noms affichés (skills, agent, modèle…), en caractères.
pub const MAX_NAME_CHARS: usize = 120;

/// Plafond d'une trame WS `eve_file_write` avant désérialisation.
/// Aligné sur la borne serveur (`EVE_FILE_WRITE_MAX_FRAME`) : le
/// contenu est borné à 512 Kio, mais le pire cas échappé est bien
/// plus gros — un contenu de caractères de contrôle est échappé en
/// `\uXXXX` (6 octets par caractère) par serde_json, soit
/// 524 288 × 6 = 3 145 728 octets, plus ~140 octets d'enveloppe
/// (id, path_key, base_sha256) = 3 145 868 octets. La borne de
/// 4 Mio (4 194 304) couvre ce pire cas légal avec marge ; une
/// borne de 1 Mio refusait un contenu légal.
pub const MAX_WS_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// Sondes d'outils fixes, dans l'ordre d'affichage.
pub const TOOL_NAMES: [&str; 12] = [
    "rustc",
    "cargo",
    "node",
    "python3",
    "git",
    "uv",
    "docker",
    "gh",
    "pandoc",
    "semgrep",
    "ffmpeg",
    "coderabbit",
];

const TOOL_CACHE_TTL: Duration = Duration::from_secs(600);
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const PROBE_TIMEOUT_SEMGREP: Duration = Duration::from_secs(6);

/// Timeout d'une sonde `--version`. Exception semgrep (6 s) : son
/// démarrage Python dépasse régulièrement 2 s ; le cache de 10 min et
/// la sonde en tâche de fond amortissent ce coût (jamais sur la boucle WS).
pub fn probe_timeout(cmd: &str) -> Duration {
    if cmd == "semgrep" {
        PROBE_TIMEOUT_SEMGREP
    } else {
        PROBE_TIMEOUT
    }
}

/// Racines injectées : en production dérivées de la configuration
/// (`EVE_HOME_DIR`, `EVE_STATE_DIR`, `EVE_SKILLS_DIR`, `EVE_AGENT_NAME`),
/// en test pointées sur un répertoire temporaire.
#[derive(Debug, Clone)]
pub struct Roots {
    pub home: PathBuf,
    pub settings_path: PathBuf,
    pub skills_dir: PathBuf,
    pub journal_path: PathBuf,
    pub write_queue_dir: PathBuf,
    pub os_release_path: PathBuf,
    pub hostname_path: PathBuf,
    pub timezone_path: PathBuf,
    /// Nom affiché par défaut si `IDENTITY.md` n'en déclare pas.
    pub agent_name: String,
}

impl Roots {
    /// Racines de production : settings, journal et file d'écriture sous
    /// le répertoire d'état ; les 7 fichiers sous le home.
    pub fn new(home: PathBuf, state_dir: PathBuf, skills_dir: PathBuf, agent_name: String) -> Self {
        Self {
            settings_path: state_dir.join("eve-settings.json"),
            journal_path: state_dir.join("eve-file-writes.jsonl"),
            write_queue_dir: state_dir.join("write-queue"),
            skills_dir,
            os_release_path: PathBuf::from("/etc/os-release"),
            hostname_path: PathBuf::from("/proc/sys/kernel/hostname"),
            timezone_path: PathBuf::from("/etc/timezone"),
            agent_name,
            home,
        }
    }

    /// Racines aux défauts neutres relatifs à un home donné (tests) :
    /// mêmes défauts que `config::Config`.
    #[cfg(test)]
    pub fn from_home(home: PathBuf) -> Self {
        let state_dir = home.join(".local/state/eve");
        let skills_dir = home.join(".config/eve/skills");
        Self::new(home, state_dir, skills_dir, "agent".to_string())
    }

    pub fn config_path(&self, key: ConfigKey) -> PathBuf {
        self.home.join(key.file_name())
    }

    /// Home vide ou non absolu : refusé partout (écriture et génération),
    /// jamais de résolution relative au répertoire courant.
    pub fn validate(&self) -> Result<(), String> {
        if self.home.as_os_str().is_empty() || !self.home.is_absolute() {
            return Err("home invalide (vide ou non absolu)".to_string());
        }
        Ok(())
    }
}

/// Les 7 fichiers de configuration éditables (allowlist stricte).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigKey {
    Agents,
    Soul,
    Identity,
    User,
    Memory,
    Tools,
    Proactive,
}

impl ConfigKey {
    pub fn all() -> [Self; 7] {
        [
            Self::Agents,
            Self::Soul,
            Self::Identity,
            Self::User,
            Self::Memory,
            Self::Tools,
            Self::Proactive,
        ]
    }

    pub fn from_path_key(path_key: &str) -> Option<Self> {
        Self::all().into_iter().find(|k| k.path_key() == path_key)
    }

    pub fn path_key(&self) -> &'static str {
        match self {
            Self::Agents => "agents",
            Self::Soul => "soul",
            Self::Identity => "identity",
            Self::User => "user",
            Self::Memory => "memory",
            Self::Tools => "tools",
            Self::Proactive => "proactive",
        }
    }

    pub fn file_name(&self) -> &'static str {
        match self {
            Self::Agents => "AGENTS.md",
            Self::Soul => "SOUL.md",
            Self::Identity => "IDENTITY.md",
            Self::User => "USER.md",
            Self::Memory => "MEMORY.md",
            Self::Tools => "TOOLS.md",
            Self::Proactive => "PROACTIVE_PREFERENCES.md",
        }
    }

    pub fn display_path(&self) -> &'static str {
        match self {
            Self::Agents => "~/AGENTS.md",
            Self::Soul => "~/SOUL.md",
            Self::Identity => "~/IDENTITY.md",
            Self::User => "~/USER.md",
            Self::Memory => "~/MEMORY.md",
            Self::Tools => "~/TOOLS.md",
            Self::Proactive => "~/PROACTIVE_PREFERENCES.md",
        }
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// sha256 du contenu vide : base attendue pour créer un fichier absent.
pub fn empty_sha256() -> String {
    sha256_hex(b"")
}

/// Résultat d'une lecture streamée bornée : sha256 du flux complet
/// (calculé par chunks, jamais tout le fichier en RAM), tête bornée
/// à `max_head` octets, taille totale et drapeau de troncature.
#[derive(Debug, Clone)]
pub struct BoundedRead {
    pub sha256: String,
    pub head: Vec<u8>,
    pub total: u64,
    pub truncated: bool,
}

impl BoundedRead {
    pub fn empty() -> Self {
        Self {
            sha256: empty_sha256(),
            head: Vec::new(),
            total: 0,
            truncated: false,
        }
    }
}

pub fn read_bounded_file(path: &Path, max_head: usize) -> std::io::Result<BoundedRead> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut head: Vec<u8> = Vec::with_capacity(max_head.min(64 * 1024));
    let mut total: u64 = 0;
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
        if head.len() < max_head {
            let take = (max_head - head.len()).min(n);
            head.extend_from_slice(&buf[..take]);
        }
    }
    let mut sha256 = String::with_capacity(64);
    for byte in hasher.finalize() {
        sha256.push_str(&format!("{byte:02x}"));
    }
    Ok(BoundedRead {
        sha256,
        head,
        total,
        truncated: total > max_head as u64,
    })
}

/// Lecture texte bornée à `max_bytes` octets (take), perte UTF-8 tolérée.
pub fn read_bounded_string(path: &Path, max_bytes: u64) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(max_bytes).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Contenu affichable depuis une tête bornée (frontière UTF-8 respectée).
fn bounded_content_string(head: &[u8]) -> String {
    let text = String::from_utf8_lossy(head).into_owned();
    let mut cut = text.len();
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    text[..cut].to_string()
}

/// Synchronise un répertoire (durabilité crash après création,
/// append ou suppression dans la file d'écriture).
pub fn sync_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::File::open(dir)?.sync_all()
}

fn rfc3339_secs(ts: DateTime<Local>) -> String {
    // Horodatages RFC3339 à offset explicite, en heure VM (UTC, +00:00) :
    // l'app localise l'affichage, les noms de backup restent en heure VM.
    ts.to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

fn mtime_rfc3339(path: &std::path::Path) -> Option<String> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let ts: DateTime<Local> = modified.into();
    Some(rfc3339_secs(ts))
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolInfo {
    pub name: String,
    pub version: String,
}

/// Première ligne non vide d'une sortie `--version`.
pub fn first_version_line(output: &str) -> Option<String> {
    output
        .lines()
        .map(|l| l.trim())
        .find(|l| !l.is_empty())
        .map(|l| l.to_string())
}

pub fn probe_tools_with(probe: &dyn Fn(&str) -> Option<String>) -> Vec<ToolInfo> {
    TOOL_NAMES
        .iter()
        .filter_map(|name| {
            probe(name).map(|version| ToolInfo {
                name: name.to_string(),
                version,
            })
        })
        .collect()
}

/// PATH augmenté des sondes d'outils ; réutilisé par `eve_command`
/// (même liste que les sondes).
pub(crate) fn augmented_path() -> String {
    let home = crate::config::Config::from_env().home_dir;
    let mut parts: Vec<String> = Vec::new();
    if !home.as_os_str().is_empty() {
        let home = home.display();
        parts.extend([format!("{home}/.local/bin"), format!("{home}/.cargo/bin")]);
    }
    if let Ok(inherited) = std::env::var("PATH") {
        if !inherited.is_empty() {
            parts.push(inherited);
        }
    }
    parts.join(":")
}

/// Sonde de production : `<cmd> --version`, timeout par outil
/// (voir [`probe_timeout`]), PATH augmenté.
/// Absent ou muet → `None` (omis de l'inventaire).
pub fn probe_tool_production(cmd: &str) -> Option<String> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(cmd)
        .arg("--version")
        .env("PATH", augmented_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + probe_timeout(cmd);
    loop {
        match child.try_wait() {
            Ok(Some(_status)) => {
                let output = child.wait_with_output().ok()?;
                let stdout = String::from_utf8_lossy(&output.stdout);
                if let Some(line) = first_version_line(&stdout) {
                    return Some(line);
                }
                let stderr = String::from_utf8_lossy(&output.stderr);
                return first_version_line(&stderr);
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    }
}

pub struct ToolCache {
    fetched_at: Option<Instant>,
    tools: Vec<ToolInfo>,
}

impl ToolCache {
    pub fn new() -> Self {
        Self {
            fetched_at: None,
            tools: Vec::new(),
        }
    }

    pub fn fresh(&self) -> Option<Vec<ToolInfo>> {
        match self.fetched_at {
            Some(at) if at.elapsed() < TOOL_CACHE_TTL => Some(self.tools.clone()),
            _ => None,
        }
    }

    pub fn store(&mut self, tools: Vec<ToolInfo>) {
        self.fetched_at = Some(Instant::now());
        self.tools = tools;
    }

    pub fn get_or_probe(&mut self, probe: &dyn Fn(&str) -> Option<String>) -> Vec<ToolInfo> {
        if let Some(tools) = self.fresh() {
            return tools;
        }
        let tools = probe_tools_with(probe);
        // Une liste vide (échec de sonde probable) n'est jamais cachée
        // 10 min : l'appel suivant re-sonde.
        if !tools.is_empty() {
            self.store(tools.clone());
        }
        tools
    }
}

/// Sondes de production en parallèle (un thread par outil) : le pire
/// cas tombe de ~28 s séquentiel au timeout le plus long (semgrep 6 s).
/// Ordre d'affichage préservé. À n'appeler qu'en tâche de fond.
pub fn probe_tools_production() -> Vec<ToolInfo> {
    let versions: Vec<Option<String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = TOOL_NAMES
            .iter()
            .map(|name| scope.spawn(move || probe_tool_production(name)))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_default())
            .collect()
    });
    TOOL_NAMES
        .iter()
        .zip(versions)
        .filter_map(|(name, version)| {
            version.map(|version| ToolInfo {
                name: name.to_string(),
                version,
            })
        })
        .collect()
}

struct SharedToolState {
    tools: Vec<ToolInfo>,
    fetched_at: Option<Instant>,
    refreshing: bool,
}

/// Cache d'outils partagé, rafraîchi en tâche de fond : la boucle WS
/// sert toujours le dernier résultat connu immédiatement (jamais
/// d'attente de sonde), un thread de fond rafraîchit si périmé.
/// Échec de sonde (panique, liste vide) : rien n'est caché, le tick
/// suivant réessaie.
#[derive(Clone)]
pub struct SharedToolCache {
    inner: Arc<Mutex<SharedToolState>>,
}

impl SharedToolCache {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(SharedToolState {
                tools: Vec::new(),
                fetched_at: None,
                refreshing: false,
            })),
        }
    }

    /// Dernier résultat connu, sans jamais bloquer sur une sonde.
    pub fn snapshot(&self) -> Vec<ToolInfo> {
        self.inner.lock().unwrap().tools.clone()
    }

    /// Sert le snapshot immédiatement ; si périmé et aucun rafraîchissement
    /// en cours, lance `probe` dans un thread de fond.
    pub fn snapshot_or_refresh<F>(&self, probe: F) -> Vec<ToolInfo>
    where
        F: FnOnce() -> Vec<ToolInfo> + Send + 'static,
    {
        {
            let mut state = self.inner.lock().unwrap();
            let fresh = state
                .fetched_at
                .is_some_and(|at| at.elapsed() < TOOL_CACHE_TTL);
            if fresh || state.refreshing {
                drop(state);
                return self.snapshot();
            }
            state.refreshing = true;
        }
        let snapshot = self.snapshot();
        let inner = Arc::clone(&self.inner);
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(probe));
            let mut state = inner.lock().unwrap();
            state.refreshing = false;
            match result {
                Ok(tools) if !tools.is_empty() => {
                    state.tools = tools;
                    state.fetched_at = Some(Instant::now());
                }
                // Échec ou liste vide : on garde l'ancien snapshot et
                // fetched_at inchangé → réessai au tick suivant.
                _ => {}
            }
        });
        snapshot
    }
}

fn strip_quotes(value: &str) -> String {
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

fn settings_string(settings: &serde_json::Value, key: &str, max_chars: usize) -> Option<String> {
    settings
        .get(key)
        .and_then(|v| v.as_str())
        .map(|s| truncate_chars(s.trim(), max_chars))
        .filter(|s| !s.is_empty())
}

fn agent_name(roots: &Roots) -> String {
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

fn timezone_fallback(roots: &Roots, now: DateTime<Local>) -> String {
    if let Some(content) = read_bounded_string(&roots.timezone_path, 4096) {
        let tz = content.trim();
        if !tz.is_empty() {
            return truncate_chars(tz, MAX_NAME_CHARS);
        }
    }
    now.format("%:z").to_string()
}

fn proactivity_fallback(roots: &Roots) -> String {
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

fn hostname(roots: &Roots) -> String {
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

fn os_name(roots: &Roots) -> String {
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

fn config_file_entry(roots: &Roots, key: ConfigKey) -> serde_json::Value {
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

fn skills_inventory(roots: &Roots) -> Vec<serde_json::Value> {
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

#[derive(Debug, serde::Deserialize)]
pub struct EveFileWriteReq {
    pub id: String,
    pub path_key: String,
    pub content: String,
    pub base_sha256: String,
}

fn result_error(id: &str, message: &str) -> serde_json::Value {
    serde_json::json!({
        "type": "eve_file_write_result",
        "id": id,
        "status": "error",
        "error": message,
    })
}

/// Ouvre le journal en append (crée le dossier et le fichier au besoin).
/// Toute erreur est propagée : un journal impossible refuse l'écriture.
fn open_journal(roots: &Roots) -> std::io::Result<std::fs::File> {
    if let Some(parent) = roots.journal_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&roots.journal_path)
}

/// Valide le journal AVANT le dépôt en file : si le journal est
/// impossible, l'écriture est refusée, cible inchangée, aucun dépôt.
/// L'append d'application est fait par l'agent, pas par le bridge.
fn validate_journal(roots: &Roots) -> std::io::Result<()> {
    open_journal(roots).map(|_| ())
}

/// Crée un fichier neuf en `create_new` (refuse symlink pré-planté
/// et course d'écriture), mode 600 à la création (unix).
fn create_new_synced(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

/// Écrit un fichier neuf complet et synchronisé (`create_new`).
fn write_new_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = create_new_synced(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Ouvre un fichier/répertoire sans suivre de symlink et sans
/// bloquer sur un FIFO (unix : O_NOFOLLOW|O_NONBLOCK), puis fstat
/// sur le fd par l'appelant. Non-unix : ouverture simple.
fn open_no_follow(path: &Path, write: bool) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    if write {
        options.write(true);
    } else {
        options.read(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    options.open(path)
}

/// Crée un dossier privé (0700 atomique unix) au besoin. Refuse un
/// chemin symlink ou non-répertoire ; un dossier préexistant est
/// resserré à 0700 via fchmod sur fd ouvert en O_NOFOLLOW après
/// fstat (aucun chmod ne suit un lien).
fn ensure_private_dir(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(md) if md.file_type().is_symlink() => Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "dossier refusé (symlink)",
        )),
        Ok(md) if md.is_dir() => {
            let dir = open_no_follow(path, false)?;
            let fd_md = dir.metadata()?;
            if !fd_md.is_dir() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "dossier refusé (pas un répertoire)",
                ));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                dir.set_permissions(std::fs::Permissions::from_mode(0o700))?;
            }
            Ok(())
        }
        Ok(_) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "dossier refusé (pas un répertoire)",
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt as _;
                builder.mode(0o700);
            }
            match builder.create(path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    // Course de création : re-vérifier sans suivre de lien.
                    let md = std::fs::symlink_metadata(path)?;
                    if md.is_dir() && !md.file_type().is_symlink() {
                        Ok(())
                    } else {
                        Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "dossier refusé (symlink)",
                        ))
                    }
                }
                Err(e) => Err(e),
            }
        }
        Err(e) => Err(e),
    }
}

/// Dossier de file privé (0700, symlink refusé).
fn ensure_write_queue_dir(roots: &Roots) -> std::io::Result<()> {
    ensure_private_dir(&roots.write_queue_dir)
}

/// Append d'une ligne wake : ouverture
/// O_APPEND|O_CREAT|O_NOFOLLOW|O_NONBLOCK (symlink/FIFO refusés
/// sans blocage), fstat fichier régulier, fchmod 0600 via fd, un
/// seul `write_all` du buffer complet, sync_data puis sync_dir.
fn append_wake_line(
    roots: &Roots,
    canonical_id: &str,
    key: ConfigKey,
    now: DateTime<Local>,
) -> std::io::Result<()> {
    let wake_entry = serde_json::json!({
        "type": "eve_write_request",
        "id": canonical_id,
        "path_key": key.path_key(),
        "ts": rfc3339_secs(now),
    });
    let line = format!("{wake_entry}\n");
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut wake = options.open(roots.write_queue_dir.join("wake.jsonl"))?;
    let fd_md = wake.metadata()?;
    if !fd_md.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "wake refusé (pas un fichier régulier)",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        wake.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    wake.write_all(line.as_bytes())?;
    wake.sync_data()?;
    sync_dir(&roots.write_queue_dir)
}

/// Dépôt en file d'une demande validée (contrat figé, spec A) :
/// `<id>.content` puis `<id>.json` en `create_new` synchronisés,
/// puis append synchronisé dans `wake.jsonl`. Noms et `id` de la
/// demande en UUID canonique ; `request_id` conserve l'id tel
/// qu'envoyé pour la corrélation serveur. Échec à une étape :
/// nettoyage des seuls fichiers créés par cet appel (+ sync_dir),
/// un id déjà en file donne `AlreadyExists` et n'est jamais
/// écrasé ni nettoyé.
fn enqueue_write(
    roots: &Roots,
    req: &EveFileWriteReq,
    canonical_id: &str,
    key: ConfigKey,
    base_sha256: &str,
    now: DateTime<Local>,
) -> Result<serde_json::Value, String> {
    ensure_write_queue_dir(roots).map_err(|e| format!("file d'écriture impossible: {e}"))?;
    let content_name = format!("{canonical_id}.content");
    let content_path = roots.write_queue_dir.join(&content_name);
    let meta_path = roots.write_queue_dir.join(format!("{canonical_id}.json"));
    let mut created: Vec<PathBuf> = Vec::new();
    let cleanup = |created: &[PathBuf]| {
        for path in created {
            let _ = std::fs::remove_file(path);
        }
        if !created.is_empty() {
            let _ = sync_dir(&roots.write_queue_dir);
        }
    };
    let duplicate =
        |e: &std::io::Error| format!("id déjà en file (demande en attente d'application): {e}");
    match write_new_synced(&content_path, req.content.as_bytes()) {
        Ok(()) => created.push(content_path.clone()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(duplicate(&e));
        }
        Err(e) => return Err(format!("dépôt du contenu impossible: {e}")),
    }
    let meta = serde_json::json!({
        "schema": 1,
        "id": canonical_id,
        "request_id": req.id,
        "path_key": key.path_key(),
        "base_sha256": base_sha256,
        "content_sha256": sha256_hex(req.content.as_bytes()),
        "content_file": content_name,
        "bytes": req.content.len(),
        "requested_at": rfc3339_secs(now),
    });
    let meta_text = format!("{meta}\n");
    match write_new_synced(&meta_path, meta_text.as_bytes()) {
        Ok(()) => created.push(meta_path.clone()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            cleanup(&created);
            return Err(duplicate(&e));
        }
        Err(e) => {
            cleanup(&created);
            return Err(format!("dépôt des métadonnées impossible: {e}"));
        }
    }
    if let Err(e) = sync_dir(&roots.write_queue_dir) {
        cleanup(&created);
        return Err(format!("synchronisation de la file impossible: {e}"));
    }
    if let Err(e) = append_wake_line(roots, canonical_id, key, now) {
        cleanup(&created);
        return Err(format!("réveil (wake) impossible: {e}"));
    }
    Ok(serde_json::json!({
        "type": "eve_file_write_result",
        "id": req.id,
        "status": "pending",
        "queued_at": rfc3339_secs(now),
    }))
}

/// Réponse conflict : contenu courant borné à 512 Ko, champ additif
/// rétrocompatible `current_truncated:true` si le fichier externe dépasse.
fn conflict_response(id: &str, current: &BoundedRead) -> serde_json::Value {
    let mut conflict = serde_json::json!({
        "type": "eve_file_write_result",
        "id": id,
        "status": "conflict",
        "current_content": bounded_content_string(&current.head),
        "current_sha256": current.sha256,
    });
    if current.truncated {
        conflict["current_truncated"] = serde_json::json!(true);
    }
    conflict
}

/// Lecture bornée de l'état courant : fichier absent = état vide
/// (sha du vide), toute autre erreur est propagée.
fn read_current(path: &Path) -> std::io::Result<(BoundedRead, bool)> {
    match read_bounded_file(path, MAX_CONTENT_BYTES) {
        Ok(bounded) => Ok((bounded, true)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((BoundedRead::empty(), false)),
        Err(e) => Err(e),
    }
}

/// Traite une requête `eve_file_write` → (réponse JSON, info refresh requis).
/// Étapes spec A : validation UUID + allowlist, refus vide/>512 Ko,
/// conflit sha256 immédiat, re-vérification sha, journal ouvrable,
/// puis dépôt en file et réponse `pending`. Le booléen vaut
/// « envoyer un eve_info frais » : toujours `false` ici (pending,
/// conflict et error ne changent pas la cible ; seul un accusé `ok`
/// collecté plus tard le déclenche).
pub fn handle_eve_file_write(
    roots: &Roots,
    req: &EveFileWriteReq,
    now: DateTime<Local>,
) -> (serde_json::Value, bool) {
    handle_eve_file_write_with_hook(roots, req, now, &|| {})
}

/// Variante avec crochet de test : `hook` est invoqué après la
/// lecture initiale, juste avant la re-vérification du sha (simule
/// une modification externe entre la lecture et le dépôt).
pub fn handle_eve_file_write_with_hook(
    roots: &Roots,
    req: &EveFileWriteReq,
    now: DateTime<Local>,
    hook: &dyn Fn(),
) -> (serde_json::Value, bool) {
    if let Err(message) = roots.validate() {
        return (result_error(&req.id, &message), false);
    }
    let canonical_id = match uuid::Uuid::parse_str(&req.id) {
        Ok(parsed) => parsed.to_string(),
        Err(_) => {
            return (result_error(&req.id, "id invalide (UUID attendu)"), false);
        }
    };
    let Some(key) = ConfigKey::from_path_key(&req.path_key) else {
        return (result_error(&req.id, "path_key hors allowlist"), false);
    };
    if req.content.trim().is_empty() {
        return (result_error(&req.id, "contenu vide refusé"), false);
    }
    if req.content.len() > MAX_CONTENT_BYTES {
        return (
            result_error(&req.id, "contenu trop volumineux (> 512 Ko)"),
            false,
        );
    }
    let base_sha256 = req.base_sha256.trim().to_lowercase();
    let path = roots.config_path(key);
    let (current, _existed) = match read_current(&path) {
        Ok(state) => state,
        Err(e) => {
            return (
                result_error(&req.id, &format!("fichier illisible: {e}")),
                false,
            );
        }
    };
    // Fichier absent : création uniquement si base == sha du vide
    // (cohérent avec l'entrée dégradée de génération), sinon conflict.
    if current.sha256 != base_sha256 {
        return (conflict_response(&req.id, &current), false);
    }
    hook();
    // Re-lecture et re-vérification du sha juste avant le dépôt :
    // évite de mettre en file une demande déjà périmée. La vraie
    // garde contre l'écrasement est la re-vérification de l'agent au
    // moment de l'application (base_sha256 relu avant écriture) ;
    // la fenêtre résiduelle dépôt→application est couverte par
    // cette double validation, pas par un verrou.
    // Changé entre-temps → conflict immédiat, aucun dépôt.
    let (rechecked, _still_exists) = match read_current(&path) {
        Ok(state) => state,
        Err(e) => {
            return (
                result_error(&req.id, &format!("relecture impossible: {e}")),
                false,
            );
        }
    };
    if rechecked.sha256 != base_sha256 {
        return (conflict_response(&req.id, &rechecked), false);
    }
    // Journal validé juste avant le dépôt : impossible → refus,
    // aucun dépôt. L'append d'application revient à l'agent.
    if let Err(e) = validate_journal(roots) {
        return (
            result_error(&req.id, &format!("journal impossible: {e}")),
            false,
        );
    }
    match enqueue_write(roots, req, &canonical_id, key, &base_sha256, now) {
        Ok(pending) => (pending, false),
        Err(message) => (result_error(&req.id, &message), false),
    }
}

/// Plafond d'accusés collectés par passe (borne le scan du daemon).
pub const MAX_ACKS_PER_COLLECT: usize = 128;

/// Plafond des messages d'erreur relayés depuis un accusé.
const MAX_ACK_ERROR_CHARS: usize = 500;

/// Plafond de lecture d'un accusé ou d'une demande (métadonnées).
const MAX_ACK_META_BYTES: usize = 64 * 1024;

/// Trame finale prête à envoyer + nettoyage à faire APRÈS envoi WS
/// réussi seulement (si l'envoi échoue, les fichiers restent et
/// l'accusé repartira après reconnexion).
#[derive(Debug, Clone)]
pub struct AckDelivery {
    pub frame: serde_json::Value,
    pub cleanup_paths: Vec<PathBuf>,
    pub info_refresh: bool,
}

/// Supprime les fichiers d'une demande livrée (accusé, métadonnées,
/// contenu), puis synchronise les répertoires touchés. `NotFound`
/// toléré ; autres erreurs journalisées stderr.
pub fn cleanup_ack_files(paths: &[PathBuf]) {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for path in paths {
        match std::fs::remove_file(path) {
            Ok(()) => {
                if let Some(parent) = path.parent() {
                    let parent = parent.to_path_buf();
                    if !dirs.contains(&parent) {
                        dirs.push(parent);
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => eprintln!("eve-bridge: nettoyage file impossible ({path:?}): {e}"),
        }
    }
    for dir in dirs {
        let _ = sync_dir(&dir);
    }
}

fn ack_synthetic_error(id: &str, reason: &str, cleanup_paths: Vec<PathBuf>) -> AckDelivery {
    AckDelivery {
        frame: result_error(
            id,
            &truncate_chars(
                &format!("accusé d'application invalide: {reason}"),
                MAX_ACK_ERROR_CHARS,
            ),
        ),
        cleanup_paths,
        info_refresh: false,
    }
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// Lecture plafonnée d'une métadonnée/accusé : ouverture
/// O_NOFOLLOW|O_NONBLOCK puis fstat sur le fd (fichier régulier
/// exigé : symlink/FIFO refusés sans blocage, pas de TOCTOU
/// chemin→ouverture), `take(64 Kio+1)` sans hash du fichier
/// entier ; > 64 Kio = illisible.
fn read_meta_json(path: &Path) -> Option<serde_json::Value> {
    let file = open_no_follow(path, false).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    file.take((MAX_ACK_META_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() > MAX_ACK_META_BYTES {
        return None;
    }
    serde_json::from_slice(&buf).ok()
}

/// Nom de backup strict : fichier simple contenant « .bak- », sans
/// séparateur, sans « .. », sans caractère de contrôle, ≤ 240 car.
/// (rejet explicite, jamais de troncature silencieuse).
fn valid_backup_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= 240
        && name.contains(".bak-")
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && !name.chars().any(|c| c.is_control())
        && name.trim() == name
}

/// mtime d'accusé : accepté seulement s'il parse en RFC3339,
/// sinon repli sur le mtime réel du fichier cible.
fn ack_mtime(ack: &serde_json::Value, target: &Path) -> Option<String> {
    ack.get("mtime")
        .and_then(|v| v.as_str())
        .filter(|s| s.chars().count() <= 64 && chrono::DateTime::parse_from_rfc3339(s).is_ok())
        .map(|s| s.to_string())
        .or_else(|| mtime_rfc3339(target))
}

struct QueuedRequest {
    key: ConfigKey,
    base_sha256: String,
    content_sha256: String,
    request_id: String,
}

/// Valide la demande en file d'un accusé, intégrité du contenu
/// comprise (longueur == `bytes`, sha256 == `content_sha256`,
/// `base_sha256` 64 hex). `file_id` nomme les fichiers (canonique,
/// ou stem d'origine pour un dépôt legacy) ; `canonical_id` est
/// l'UUID canonique attendu dans les ids. `None` si incohérente.
/// Le contenu est lu via fd O_NOFOLLOW|O_NONBLOCK + fstat, hash
/// borné à `bytes+1` octets.
fn load_queued_request(roots: &Roots, file_id: &str, canonical_id: &str) -> Option<QueuedRequest> {
    let meta = read_meta_json(&roots.write_queue_dir.join(format!("{file_id}.json")))?;
    if meta.get("schema").and_then(|v| v.as_u64()) != Some(1) {
        return None;
    }
    let meta_id_ok = meta
        .get("id")
        .and_then(|v| v.as_str())
        .and_then(|s| uuid::Uuid::parse_str(s).ok())
        .map(|u| u.to_string() == canonical_id)
        .unwrap_or(false);
    if !meta_id_ok {
        return None;
    }
    let request_id = meta
        .get("request_id")
        .and_then(|v| v.as_str())
        .filter(|s| {
            uuid::Uuid::parse_str(s)
                .map(|u| u.to_string() == canonical_id)
                .unwrap_or(false)
        })
        .unwrap_or(file_id)
        .to_string();
    let key = ConfigKey::from_path_key(meta.get("path_key")?.as_str()?)?;
    let base_sha256 = meta.get("base_sha256")?.as_str()?;
    if !is_sha256_hex(base_sha256) {
        return None;
    }
    let content_sha256 = meta.get("content_sha256")?.as_str()?;
    if !is_sha256_hex(content_sha256) {
        return None;
    }
    if meta.get("content_file").and_then(|v| v.as_str())
        != Some(format!("{file_id}.content").as_str())
    {
        return None;
    }
    let bytes = meta.get("bytes")?.as_u64()?;
    if bytes > MAX_CONTENT_BYTES as u64 {
        return None;
    }
    let content_path = roots.write_queue_dir.join(format!("{file_id}.content"));
    let content_file = open_no_follow(&content_path, false).ok()?;
    let fd_md = content_file.metadata().ok()?;
    if !fd_md.is_file() || fd_md.len() != bytes {
        return None;
    }
    let mut content = Vec::new();
    content_file
        .take(bytes + 1)
        .read_to_end(&mut content)
        .ok()?;
    if content.len() as u64 != bytes || sha256_hex(&content) != content_sha256.to_lowercase() {
        return None;
    }
    Some(QueuedRequest {
        key,
        base_sha256: base_sha256.to_lowercase(),
        content_sha256: content_sha256.to_lowercase(),
        request_id,
    })
}

/// Construit la livraison d'un accusé dont la demande existe.
/// Toute incohérence → erreur synthétique bornée (nettoyée après
/// envoi, donc sans boucle de renvoi). Les trames portent
/// `request_id` (id tel qu'envoyé par l'app, corrélation serveur).
fn build_ack_delivery(
    roots: &Roots,
    canonical_id: &str,
    file_id: &str,
    result_path: &Path,
    cleanup_paths: Vec<PathBuf>,
) -> AckDelivery {
    let Some(request) = load_queued_request(roots, file_id, canonical_id) else {
        return ack_synthetic_error(canonical_id, "demande en file incohérente", cleanup_paths);
    };
    let id = request.request_id.as_str();
    let Some(ack) = read_meta_json(result_path) else {
        return ack_synthetic_error(id, "accusé illisible", cleanup_paths);
    };
    if ack.get("schema").and_then(|v| v.as_u64()) != Some(1) {
        return ack_synthetic_error(id, "schema différent de 1", cleanup_paths);
    }
    if ack.get("type").and_then(|v| v.as_str()) != Some("eve_file_write_result") {
        return ack_synthetic_error(id, "type inattendu", cleanup_paths);
    }
    let ack_id_ok = ack
        .get("id")
        .and_then(|v| v.as_str())
        .and_then(|s| uuid::Uuid::parse_str(s).ok())
        .map(|u| u.to_string() == canonical_id)
        .unwrap_or(false);
    if !ack_id_ok {
        return ack_synthetic_error(id, "id incohérent", cleanup_paths);
    }
    match ack.get("status").and_then(|v| v.as_str()) {
        Some("ok") => {
            let new_sha256 = ack
                .get("new_sha256")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_lowercase();
            if new_sha256 != request.content_sha256 {
                return ack_synthetic_error(
                    id,
                    "new_sha256 différent du contenu demandé",
                    cleanup_paths,
                );
            }
            let backup_name = ack.get("backup_name").and_then(|v| v.as_str());
            let Some(backup_name) = backup_name.filter(|s| valid_backup_name(s)) else {
                return ack_synthetic_error(id, "backup_name invalide", cleanup_paths);
            };
            // Contrôle cible : application non constatée si la cible
            // est restée au base_sha alors que le contenu diffère.
            // Sha actuel == new_sha256, ou troisième valeur (fichier
            // avancé après application) → relayer ok.
            let target = roots.config_path(request.key);
            match read_current(&target) {
                Ok((current, _)) => {
                    if new_sha256 != request.base_sha256 && current.sha256 == request.base_sha256 {
                        return ack_synthetic_error(
                            id,
                            "application non constatée (cible restée au sha de base)",
                            cleanup_paths,
                        );
                    }
                }
                Err(e) => {
                    return ack_synthetic_error(
                        id,
                        &format!("relecture de la cible impossible: {e}"),
                        cleanup_paths,
                    );
                }
            }
            AckDelivery {
                frame: serde_json::json!({
                    "type": "eve_file_write_result",
                    "id": id,
                    "status": "ok",
                    "new_sha256": new_sha256,
                    "mtime": ack_mtime(&ack, &target),
                    "backup_name": backup_name,
                }),
                cleanup_paths,
                info_refresh: true,
            }
        }
        Some("conflict") => {
            // Réponse canonique reconstruite par le bridge depuis la
            // cible relue (les champs de l'accusé sont ignorés).
            match read_current(&roots.config_path(request.key)) {
                Ok((current, _)) => AckDelivery {
                    frame: conflict_response(id, &current),
                    cleanup_paths,
                    info_refresh: false,
                },
                Err(e) => ack_synthetic_error(
                    id,
                    &format!("relecture de la cible impossible: {e}"),
                    cleanup_paths,
                ),
            }
        }
        Some("error") => {
            let message = ack
                .get("error")
                .and_then(|v| v.as_str())
                .map(|s| truncate_chars(s.trim(), MAX_ACK_ERROR_CHARS))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "erreur d'application par l'agent".to_string());
            AckDelivery {
                frame: result_error(id, &message),
                cleanup_paths,
                info_refresh: false,
            }
        }
        _ => ack_synthetic_error(id, "status inconnu", cleanup_paths),
    }
}

/// Plafond d'entrées SCANNÉES par passe dans `results/` : le
/// compteur s'incrémente à chaque entrée du `read_dir` (fichiers
/// non-.json compris), break à 1024. Les livraisons restent
/// bornées à [`MAX_ACKS_PER_COLLECT`]. Les fichiers non-.json
/// (temporaires d'un dépôt d'accusé de l'agent en cours) ne sont
/// quarantinés qu'après 60 s.
const MAX_ACK_NAMES_SCANNED: usize = 1024;

/// Âge minimal avant réparation/quarantaine d'un fichier jeune
/// (dépôt incomplet, temporaire d'accusé en cours).
const REPAIR_AGE_SECS: i64 = 60;

/// Bornes des ensembles mémoire du collecteur.
const MAX_STUCK_ACKS: usize = 512;
const MAX_WAKE_REEMITTED: usize = 1024;
const MAX_WAKE_FAILURES: usize = 512;

/// Plafond de fichiers en quarantaine (purge des plus anciens).
const MAX_QUARANTINE_FILES: usize = 256;

/// Empreinte d'un accusé non supprimable (déjà signalé, nettoyage
/// tenté et échoué) : re-signalé seulement si elle change. Le nom
/// reste en `OsString` (noms non-UTF8 gérés tels quels).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct AckFingerprint {
    name: std::ffi::OsString,
    mtime_nanos: u128,
    size: u64,
    is_dir: bool,
}

fn ack_fingerprint(name: &std::ffi::OsStr, path: &Path) -> Option<AckFingerprint> {
    let md = std::fs::symlink_metadata(path).ok()?;
    let mtime_nanos = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some(AckFingerprint {
        name: name.to_os_string(),
        mtime_nanos,
        size: md.len(),
        is_dir: md.is_dir(),
    })
}

/// Âge d'un fichier (mtime) supérieur au seuil de réparation ?
fn file_aged(path: &Path, now_secs: i64) -> bool {
    std::fs::symlink_metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| now_secs - d.as_secs() as i64 > REPAIR_AGE_SECS)
        .unwrap_or(false)
}

/// Collecteur d'accusés avec mémoire de processus : accusés
/// non supprimables déjà signalés, wakes ré-émis, échecs de
/// ré-émission wake (backoff par empreinte meta). Vit dans le
/// daemon (tâche bloquante dédiée) ; `collect_write_acks` en est
/// la forme sans mémoire pour les appels ponctuels.
#[derive(Debug, Default)]
pub struct AckCollector {
    stuck: std::collections::HashSet<AckFingerprint>,
    stuck_order: std::collections::VecDeque<AckFingerprint>,
    wake_reemitted: std::collections::HashSet<String>,
    wake_reemitted_order: std::collections::VecDeque<String>,
    wake_failures: std::collections::HashMap<String, (u128, u64)>,
    wake_failures_order: std::collections::VecDeque<String>,
}

impl AckCollector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Mémorise une empreinte non supprimable, éviction FIFO du
    /// plus ancien au-delà du plafond (jamais de clear global).
    fn note_stuck(&mut self, fingerprint: AckFingerprint) {
        if self.stuck.insert(fingerprint.clone()) {
            self.stuck_order.push_back(fingerprint);
            while self.stuck_order.len() > MAX_STUCK_ACKS {
                if let Some(old) = self.stuck_order.pop_front() {
                    self.stuck.remove(&old);
                }
            }
        }
    }

    fn mark_wake_reemitted(&mut self, canonical_id: &str) {
        if self.wake_reemitted.insert(canonical_id.to_string()) {
            self.wake_reemitted_order
                .push_back(canonical_id.to_string());
            while self.wake_reemitted_order.len() > MAX_WAKE_REEMITTED {
                if let Some(old) = self.wake_reemitted_order.pop_front() {
                    self.wake_reemitted.remove(&old);
                }
            }
        }
    }

    /// Mémorise un échec de ré-émission wake (empreinte meta
    /// mtime+taille) : pas de retry ni de log tant que la meta ne
    /// change pas ; éviction FIFO au-delà du plafond.
    fn note_wake_failure(&mut self, canonical_id: &str, fingerprint: (u128, u64)) {
        if self
            .wake_failures
            .insert(canonical_id.to_string(), fingerprint)
            .is_none()
        {
            self.wake_failures_order.push_back(canonical_id.to_string());
            while self.wake_failures_order.len() > MAX_WAKE_FAILURES {
                if let Some(old) = self.wake_failures_order.pop_front() {
                    self.wake_failures.remove(&old);
                }
            }
        }
    }

    /// Nettoyage post-envoi + mémoire : tout accusé encore présent
    /// après le nettoyage est mémorisé comme non supprimable (il
    /// ne sera re-signalé que s'il change).
    pub fn cleanup(&mut self, paths: &[PathBuf]) {
        cleanup_ack_files(paths);
        for path in paths {
            if path
                .parent()
                .and_then(|p| p.file_name())
                .map(|n| n == "results")
                .unwrap_or(false)
            {
                if let Some(name) = path.file_name() {
                    if let Some(fp) = ack_fingerprint(name, path) {
                        eprintln!(
                            "eve-bridge: accusé non supprimable mémorisé (signalé une fois): {:?}",
                            name.to_string_lossy()
                        );
                        self.note_stuck(fp);
                    }
                }
            }
        }
    }

    /// Purge la quarantaine au-delà du plafond (plus anciens par
    /// mtime d'abord, nom en départage).
    fn enforce_quarantine_cap(&self, quarantine_dir: &Path) {
        let Ok(entries) = std::fs::read_dir(quarantine_dir) else {
            return;
        };
        let mut files: Vec<(u128, std::ffi::OsString)> = Vec::new();
        let mut scanned = 0usize;
        for entry in entries.flatten() {
            scanned += 1;
            if scanned > 8192 {
                break;
            }
            let name = entry.file_name();
            let mtime_nanos = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            files.push((mtime_nanos, name));
        }
        if files.len() <= MAX_QUARANTINE_FILES {
            return;
        }
        files.sort();
        let excess = files.len() - MAX_QUARANTINE_FILES;
        let mut purged = 0usize;
        for (_, name) in files.iter().take(excess) {
            if std::fs::remove_file(quarantine_dir.join(name)).is_ok() {
                purged += 1;
            }
        }
        if purged > 0 {
            eprintln!(
                "eve-bridge: quarantaine purgée de {purged} fichier(s) (plafond {MAX_QUARANTINE_FILES})"
            );
            let _ = sync_dir(quarantine_dir);
        }
    }

    /// Quarantaine d'un accusé orphelin dès la première
    /// constatation : déplacement vers `results-quarantine/`
    /// (0700, plafond appliqué), suppression si le déplacement
    /// est impossible, log unique ; échec total = empreinte
    /// mémorisée (pas de retry silencieux chaque tick). Travaille
    /// en `OsString` (noms non-UTF8 déplacés tels quels).
    fn quarantine_orphan(&mut self, roots: &Roots, name: &std::ffi::OsStr, reason: &str) {
        let src = roots.write_queue_dir.join("results").join(name);
        if let Some(fp) = ack_fingerprint(name, &src) {
            if self.stuck.contains(&fp) {
                return;
            }
        }
        let quarantine_dir = roots.write_queue_dir.join("results-quarantine");
        let moved = ensure_private_dir(&quarantine_dir).and_then(|_| {
            for attempt in 0..100u32 {
                let dest_name = if attempt == 0 {
                    name.to_os_string()
                } else {
                    let mut dest = name.to_os_string();
                    dest.push(format!("-{attempt}"));
                    dest
                };
                let dest = quarantine_dir.join(&dest_name);
                if std::fs::symlink_metadata(&dest).is_ok() {
                    continue;
                }
                return std::fs::rename(&src, &dest);
            }
            Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "trop de collisions en quarantaine",
            ))
        });
        match moved {
            Ok(()) => {
                eprintln!(
                    "eve-bridge: accusé orphelin mis en quarantaine ({reason}): {:?}",
                    name.to_string_lossy()
                );
                let _ = sync_dir(&roots.write_queue_dir.join("results"));
                let _ = sync_dir(&quarantine_dir);
                self.enforce_quarantine_cap(&quarantine_dir);
            }
            Err(_) => match std::fs::remove_file(&src) {
                Ok(()) => {
                    eprintln!(
                        "eve-bridge: accusé orphelin supprimé (quarantaine impossible, {reason}): {:?}",
                        name.to_string_lossy()
                    );
                    let _ = sync_dir(&roots.write_queue_dir.join("results"));
                }
                Err(_) => {
                    if let Some(fp) = ack_fingerprint(name, &src) {
                        eprintln!(
                            "eve-bridge: accusé orphelin non déplaçable mémorisé ({reason}): {:?}",
                            name.to_string_lossy()
                        );
                        self.note_stuck(fp);
                    }
                }
            },
        }
    }

    /// Réparation des dépôts incomplets : meta sans accusé âgée de
    /// plus de 60 s → wake ré-émis (une fois par id et par
    /// processus ; échec mémorisé par empreinte meta, log unique) ;
    /// `.content` sans `.json` âgé → suppression. Seuls les
    /// candidats `.content`/`.json` comptent au plafond de scan
    /// et sont triés (pas de famine par ordre de `read_dir`).
    fn repair_incomplete_deposits(&mut self, roots: &Roots, now: DateTime<Local>) {
        let Ok(md) = std::fs::symlink_metadata(&roots.write_queue_dir) else {
            return;
        };
        if md.file_type().is_symlink() || !md.is_dir() {
            return;
        }
        let Ok(entries) = std::fs::read_dir(&roots.write_queue_dir) else {
            return;
        };
        let now_secs = now.timestamp();
        let mut candidates: Vec<String> = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !(name.ends_with(".content") || name.ends_with(".json")) {
                continue;
            }
            candidates.push(name);
            if candidates.len() >= MAX_ACK_NAMES_SCANNED {
                break;
            }
        }
        candidates.sort();
        let mut deleted_any = false;
        for name in &candidates {
            if let Some(stem) = name.strip_suffix(".content") {
                let Ok(parsed) = uuid::Uuid::parse_str(stem) else {
                    continue;
                };
                let canonical = parsed.to_string();
                let meta_path = roots.write_queue_dir.join(format!("{canonical}.json"));
                let legacy_meta_path = roots.write_queue_dir.join(format!("{stem}.json"));
                let content_path = roots.write_queue_dir.join(name);
                if std::fs::symlink_metadata(&meta_path).is_err()
                    && std::fs::symlink_metadata(&legacy_meta_path).is_err()
                    && file_aged(&content_path, now_secs)
                    && std::fs::remove_file(&content_path).is_ok()
                {
                    eprintln!("eve-bridge: content orphelin âgé supprimé (réparation): {name}");
                    deleted_any = true;
                }
            } else if let Some(stem) = name.strip_suffix(".json") {
                let Ok(parsed) = uuid::Uuid::parse_str(stem) else {
                    continue;
                };
                let canonical = parsed.to_string();
                if self.wake_reemitted.contains(&canonical) {
                    continue;
                }
                let meta_path = roots.write_queue_dir.join(name);
                let ack_path = roots
                    .write_queue_dir
                    .join("results")
                    .join(format!("{canonical}.json"));
                let legacy_ack_path = roots
                    .write_queue_dir
                    .join("results")
                    .join(format!("{stem}.json"));
                if std::fs::symlink_metadata(&ack_path).is_ok()
                    || std::fs::symlink_metadata(&legacy_ack_path).is_ok()
                {
                    continue;
                }
                if !file_aged(&meta_path, now_secs) {
                    continue;
                }
                let meta_fingerprint = ack_fingerprint(std::ffi::OsStr::new(name), &meta_path)
                    .map(|fp| (fp.mtime_nanos, fp.size));
                if let Some(fp) = meta_fingerprint {
                    if self.wake_failures.get(&canonical) == Some(&fp) {
                        continue; // échec déjà mémorisé, meta inchangée
                    }
                }
                let Some(meta) = read_meta_json(&meta_path) else {
                    continue;
                };
                let Some(key) = meta
                    .get("path_key")
                    .and_then(|v| v.as_str())
                    .and_then(ConfigKey::from_path_key)
                else {
                    continue;
                };
                match append_wake_line(roots, &canonical, key, now) {
                    Ok(()) => {
                        eprintln!(
                            "eve-bridge: wake ré-émis pour dépôt sans accusé (réparation): {canonical}"
                        );
                        self.mark_wake_reemitted(&canonical);
                    }
                    Err(e) => {
                        eprintln!(
                            "eve-bridge: ré-émission wake impossible, backoff mémorisé ({canonical}): {e}"
                        );
                        if let Some(fp) = meta_fingerprint {
                            self.note_wake_failure(&canonical, fp);
                        }
                    }
                }
            }
        }
        if deleted_any {
            let _ = sync_dir(&roots.write_queue_dir);
        }
    }

    /// Collecte les accusés `write-queue/results/` : réparation
    /// des dépôts incomplets, scan borné en entrées scannées
    /// (non-.json âgés quarantinés, jeunes intacts), quarantaine
    /// des orphelins, livraisons bornées à
    /// [`MAX_ACKS_PER_COLLECT`]. Repli legacy : si la meta
    /// canonique est absente, la meta au stem d'origine est
    /// cherchée (robustesse, pas une migration). Produit les
    /// trames finales et les nettoyages à appliquer après envoi
    /// WS réussi (via [`AckCollector::cleanup`]).
    pub fn collect(&mut self, roots: &Roots, now: DateTime<Local>) -> Vec<AckDelivery> {
        // Dossier de file symlink ou absent : rien à collecter
        // (même refus qu'au dépôt, jamais au travers d'un lien).
        match std::fs::symlink_metadata(&roots.write_queue_dir) {
            Ok(md) if md.is_dir() && !md.file_type().is_symlink() => {}
            _ => return Vec::new(),
        }
        self.repair_incomplete_deposits(roots, now);
        let results_dir = roots.write_queue_dir.join("results");
        let Ok(entries) = std::fs::read_dir(&results_dir) else {
            return Vec::new();
        };
        let now_secs = now.timestamp();
        let mut names: Vec<std::ffi::OsString> = Vec::new();
        let mut scanned = 0usize;
        for entry in entries {
            scanned += 1;
            if scanned > MAX_ACK_NAMES_SCANNED {
                break;
            }
            let Ok(entry) = entry else {
                continue;
            };
            names.push(entry.file_name());
        }
        names.sort();
        // Élagage des empreintes dont l'accusé a disparu.
        self.stuck
            .retain(|fp| ack_fingerprint(&fp.name, &results_dir.join(&fp.name)).is_some());
        self.stuck_order.retain(|fp| self.stuck.contains(fp));
        let mut deliveries = Vec::new();
        for name in names {
            if deliveries.len() >= MAX_ACKS_PER_COLLECT {
                break;
            }
            let result_path = results_dir.join(&name);
            let Some(name_str) = name.to_str() else {
                // Nom non-UTF8 : orphelin, quarantaine en OsString.
                if file_aged(&result_path, now_secs) || name.to_string_lossy().ends_with(".json") {
                    self.quarantine_orphan(roots, &name, "nom non-UTF8");
                }
                continue;
            };
            let Some(stem) = name_str.strip_suffix(".json") else {
                // Fichier non-.json : temporaire de l'agent possible —
                // quarantaine seulement s'il est âgé (> 60 s).
                if file_aged(&result_path, now_secs) {
                    self.quarantine_orphan(roots, &name, "fichier non-json âgé");
                }
                continue;
            };
            let parsed = match uuid::Uuid::parse_str(stem) {
                Ok(parsed) => parsed,
                Err(_) => {
                    self.quarantine_orphan(roots, &name, "nom non-UUID");
                    continue;
                }
            };
            let canonical_id = parsed.to_string();
            if let Some(fp) = ack_fingerprint(&name, &result_path) {
                if self.stuck.contains(&fp) {
                    continue;
                }
            }
            // Meta canonique, repli legacy sur le stem d'origine.
            let canonical_meta = roots.write_queue_dir.join(format!("{canonical_id}.json"));
            let file_id: String = if std::fs::symlink_metadata(&canonical_meta).is_ok() {
                canonical_id.clone()
            } else if stem != canonical_id
                && std::fs::symlink_metadata(roots.write_queue_dir.join(format!("{stem}.json")))
                    .is_ok()
            {
                stem.to_string()
            } else {
                self.quarantine_orphan(roots, &name, "sans demande");
                continue;
            };
            let cleanup_paths = vec![
                result_path.clone(),
                roots.write_queue_dir.join(format!("{file_id}.json")),
                roots.write_queue_dir.join(format!("{file_id}.content")),
            ];
            deliveries.push(build_ack_delivery(
                roots,
                &canonical_id,
                &file_id,
                &result_path,
                cleanup_paths,
            ));
        }
        deliveries
    }
}

/// Collecte sans mémoire (appel ponctuel) : voir [`AckCollector`].
/// Le daemon utilise le collecteur à mémoire ; cette forme sert
/// aux appels ponctuels et aux tests.
#[allow(dead_code)]
pub fn collect_write_acks(roots: &Roots) -> Vec<AckDelivery> {
    AckCollector::new().collect(roots, chrono::Local::now())
}

#[derive(Debug, serde::Deserialize)]
struct LightFrame {
    #[serde(rename = "type")]
    kind: Option<String>,
    id: Option<String>,
}

/// Type et id d'une trame, sans désérialiser son contenu.
pub fn frame_kind_and_id(text: &str) -> (Option<String>, Option<String>) {
    match serde_json::from_str::<LightFrame>(text) {
        Ok(frame) => (frame.kind, frame.id),
        Err(_) => (None, None),
    }
}

/// Borne WS : une trame `eve_file_write` de plus de 4 Mio est refusée
/// en `error` avant toute désérialisation complète du contenu
/// (seuls type/id sont lus). `None` si la trame peut continuer.
/// La borne ne vise que `eve_file_write` : les autres trames
/// entrantes (chat, typing, présence) ne sont pas concernées.
pub fn oversized_eve_file_write_error(text: &str) -> Option<serde_json::Value> {
    if text.len() <= MAX_WS_FRAME_BYTES {
        return None;
    }
    let (kind, id) = frame_kind_and_id(text);
    if kind.as_deref() != Some("eve_file_write") {
        return None;
    }
    Some(result_error(
        id.as_deref().unwrap_or(""),
        "trame trop volumineuse (> 4 Mio)",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    fn temp_roots() -> (tempfile::TempDir, Roots) {
        let dir = tempfile::tempdir().unwrap();
        let roots = Roots::from_home(dir.path().to_path_buf());
        fs::create_dir_all(roots.journal_path.parent().unwrap()).unwrap();
        (dir, roots)
    }

    fn write_file(path: &Path, content: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn fixed_now() -> DateTime<Local> {
        // Heure murale locale fixe, indépendante du fuseau de la VM.
        use chrono::TimeZone as _;
        Local.with_ymd_and_hms(2026, 1, 15, 10, 31, 5).unwrap()
    }

    fn req(path_key: &str, content: &str, base_sha256: &str) -> EveFileWriteReq {
        EveFileWriteReq {
            id: uuid::Uuid::new_v4().to_string(),
            path_key: path_key.to_string(),
            content: content.to_string(),
            base_sha256: base_sha256.to_string(),
        }
    }

    fn queue_entries(roots: &Roots) -> Vec<String> {
        let mut names: Vec<String> = match fs::read_dir(&roots.write_queue_dir) {
            Ok(entries) => entries
                .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
                .collect(),
            Err(_) => Vec::new(),
        };
        names.sort();
        names
    }

    fn assert_no_queue(roots: &Roots) {
        let entries = queue_entries(roots);
        assert!(
            entries.iter().all(|n| n == "wake.jsonl" || n == "results"),
            "file d'écriture non vide: {entries:?}"
        );
        let wake = roots.write_queue_dir.join("wake.jsonl");
        if wake.is_file() {
            assert!(
                fs::read_to_string(&wake).unwrap().trim().is_empty(),
                "wake non vide sans dépôt"
            );
        }
    }

    fn queue_meta(roots: &Roots, id: &str) -> serde_json::Value {
        let text = fs::read_to_string(roots.write_queue_dir.join(format!("{id}.json"))).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn deposit_pending(roots: &Roots, request: &EveFileWriteReq) -> serde_json::Value {
        let (resp, info_refresh) = handle_eve_file_write(roots, request, fixed_now());
        assert_eq!(resp["status"], "pending", "resp={resp}");
        assert!(!info_refresh, "pending ne rafraîchit pas eve_info");
        resp
    }

    fn write_ack(roots: &Roots, id: &str, ack: &serde_json::Value) {
        let dir = roots.write_queue_dir.join("results");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("{id}.json")), ack.to_string()).unwrap();
    }

    fn write_raw_ack(roots: &Roots, file_name: &str, raw: &str) {
        let dir = roots.write_queue_dir.join("results");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(file_name), raw).unwrap();
    }

    #[test]
    fn sha256_vecteur_connu() {
        // Vecteur FIPS 180-4 : sha256("abc").
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn allowlist_path_key_refuse_inconnu() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "contenu initial\n");
        let base = sha256_hex(b"contenu initial\n");
        for bad in ["token", "../TOOLS.md", "tools2", "", "TOOLS"] {
            let (resp, wrote) =
                handle_eve_file_write(&roots, &req(bad, "nouveau\n", &base), fixed_now());
            assert_eq!(resp["status"], "error", "path_key={bad:?}");
            assert!(!wrote);
            assert_eq!(
                fs::read_to_string(&tools_path).unwrap(),
                "contenu initial\n"
            );
        }
        // id non-UUID refusé aussi, sans écriture.
        let mut bad_id = req("tools", "nouveau\n", &base);
        bad_id.id = "pas-un-uuid".to_string();
        let (resp, wrote) = handle_eve_file_write(&roots, &bad_id, fixed_now());
        assert_eq!(resp["status"], "error");
        assert!(!wrote);
        assert_eq!(
            fs::read_to_string(&tools_path).unwrap(),
            "contenu initial\n"
        );
    }

    #[test]
    fn ecriture_conflit_sha() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "version VM\n");
        let stale_base = sha256_hex(b"ancienne version\n");
        let (resp, wrote) = handle_eve_file_write(
            &roots,
            &req("tools", "version app\n", &stale_base),
            fixed_now(),
        );
        assert_eq!(resp["status"], "conflict");
        assert_eq!(resp["current_content"], "version VM\n");
        assert_eq!(resp["current_sha256"], sha256_hex(b"version VM\n"));
        assert!(!wrote);
        assert_no_queue(&roots);
        assert_eq!(fs::read_to_string(&tools_path).unwrap(), "version VM\n");
        // Aucun backup créé lors d'un conflit.
        let baks: Vec<_> = fs::read_dir(roots.home.clone())
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .contains(".bak-")
            })
            .collect();
        assert!(baks.is_empty());
    }

    #[test]
    fn ecriture_refus_vide_et_trop_gros() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let (resp, wrote) =
            handle_eve_file_write(&roots, &req("tools", "  \n\t\n", &base), fixed_now());
        assert_eq!(resp["status"], "error");
        assert!(!wrote);
        let gros = "a".repeat(MAX_CONTENT_BYTES + 1);
        let (resp, wrote) = handle_eve_file_write(&roots, &req("tools", &gros, &base), fixed_now());
        assert_eq!(resp["status"], "error");
        assert!(!wrote);
        assert_no_queue(&roots);
        assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
    }

    #[test]
    fn journal_casse_avant_depot_creation_refusee() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        assert!(!tools_path.exists());
        // Création d'un fichier absent, journal cassé entre la
        // lecture initiale et le dépôt : refus, aucun dépôt en file.
        let journal_path = roots.journal_path.clone();
        let hook = move || {
            let _ = fs::remove_file(&journal_path);
            fs::create_dir_all(&journal_path).unwrap();
        };
        let (resp, wrote) = handle_eve_file_write_with_hook(
            &roots,
            &req("tools", "créé\n", &sha256_hex(b"")),
            fixed_now(),
            &hook,
        );
        assert_eq!(resp["status"], "error");
        assert!(!wrote);
        assert!(!tools_path.exists(), "aucune création côté bridge");
        assert!(backup_names(&roots).is_empty(), "aucun backup côté bridge");
        assert_no_queue(&roots);
    }

    #[test]
    fn depot_file_pending_wake_sans_backup_ni_journal_application() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "ancien contenu\n");
        let base = sha256_hex(b"ancien contenu\n");
        let request = req("tools", "nouveau contenu\n", &base);
        let id = request.id.clone();
        let (resp, info_refresh) = handle_eve_file_write(&roots, &request, fixed_now());
        assert_eq!(resp["status"], "pending");
        assert!(!info_refresh);
        assert!(
            resp["queued_at"]
                .as_str()
                .unwrap()
                .starts_with("2026-01-15T10:31:05"),
            "queued_at={}",
            resp["queued_at"]
        );
        // Cible inchangée, aucun backup ni temporaire côté bridge.
        assert_eq!(fs::read_to_string(&tools_path).unwrap(), "ancien contenu\n");
        assert!(backup_names(&roots).is_empty());
        for e in fs::read_dir(roots.home.clone()).unwrap() {
            let name = e.unwrap().file_name().to_string_lossy().into_owned();
            assert!(!name.contains(".tmp-"), "résidu temporaire: {name}");
        }
        // Dépôt en file : contenu exact + métadonnées du contrat.
        let content_path = roots.write_queue_dir.join(format!("{id}.content"));
        assert_eq!(
            fs::read_to_string(&content_path).unwrap(),
            "nouveau contenu\n"
        );
        let meta = queue_meta(&roots, &id);
        assert_eq!(meta["schema"], 1);
        assert_eq!(meta["id"], id);
        assert_eq!(meta["path_key"], "tools");
        assert_eq!(meta["base_sha256"], base);
        assert_eq!(meta["content_sha256"], sha256_hex(b"nouveau contenu\n"));
        assert_eq!(meta["content_file"], format!("{id}.content"));
        assert_eq!(meta["bytes"], "nouveau contenu\n".len());
        assert!(meta["requested_at"]
            .as_str()
            .unwrap()
            .starts_with("2026-01-15T10:31:05"));
        // Wake : une ligne eve_write_request.
        let wake = fs::read_to_string(roots.write_queue_dir.join("wake.jsonl")).unwrap();
        let wake_lines: Vec<&str> = wake.lines().filter(|l| !l.trim().is_empty()).collect();
        assert_eq!(wake_lines.len(), 1);
        let wake_entry: serde_json::Value = serde_json::from_str(wake_lines[0]).unwrap();
        assert_eq!(wake_entry["type"], "eve_write_request");
        assert_eq!(wake_entry["id"], id);
        assert_eq!(wake_entry["path_key"], "tools");
        assert!(wake_entry["ts"].as_str().is_some());
        // Journal : ouvrable (validé) mais aucune ligne d'application.
        let journal = fs::read_to_string(&roots.journal_path).unwrap_or_default();
        assert!(journal.trim().is_empty(), "journal={journal:?}");
    }

    #[test]
    fn eve_info_schema_complet() {
        let (_dir, mut roots) = temp_roots();
        roots.os_release_path = roots.home.join("os-release");
        roots.hostname_path = roots.home.join("hostname");
        roots.timezone_path = roots.home.join("timezone");
        write_file(
            &roots.os_release_path,
            "PRETTY_NAME=\"TestOS 1.0\"\nNAME=\"TestOS\"\n",
        );
        write_file(&roots.hostname_path, "vm-test\n");
        write_file(&roots.timezone_path, "Europe/Berlin\n");
        write_file(
            &roots.config_path(ConfigKey::Identity),
            "# IDENTITY\n\n- **Name:** Nova\n",
        );
        write_file(&roots.config_path(ConfigKey::Agents), "abc");
        for key in ConfigKey::all() {
            let p = roots.config_path(key);
            if !p.exists() {
                write_file(&p, &format!("contenu {}\n", key.file_name()));
            }
        }
        write_file(
            &roots.settings_path,
            r#"{"model":"Example Model 1.0","timezone":"Europe/Berlin","proactivity":"Réponses courtes."}"#,
        );
        write_file(
            &roots.skills_dir.join("skill-exemple").join("SKILL.md"),
            "---\nname: skill-exemple\ndescription: 'Exemple de skill.'\n---\n# Skill exemple\n",
        );
        let tools = vec![ToolInfo {
            name: "rustc".to_string(),
            version: "rustc 1.85.0".to_string(),
        }];
        let info = generate_eve_info(&roots, &tools, fixed_now());
        assert_eq!(info["schema"], 1);
        assert!(info["generated_at"]
            .as_str()
            .unwrap()
            .starts_with("2026-01-15T10:31:05"));
        assert_eq!(info["settings"]["agent_name"], "Nova");
        assert_eq!(info["settings"]["model"], "Example Model 1.0");
        assert_eq!(info["settings"]["timezone"], "Europe/Berlin");
        assert_eq!(info["settings"]["proactivity"], "Réponses courtes.");
        assert_eq!(info["settings"]["hostname"], "vm-test");
        assert_eq!(info["settings"]["os"], "TestOS 1.0");
        let files = info["config_files"].as_array().unwrap();
        assert_eq!(files.len(), 7);
        let agents = files.iter().find(|f| f["key"] == "agents").unwrap();
        assert_eq!(agents["name"], "AGENTS.md");
        assert_eq!(agents["path"], "~/AGENTS.md");
        assert_eq!(agents["size_bytes"], 3);
        // sha256("abc"), vecteur indépendant.
        assert_eq!(
            agents["sha256"],
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(agents["content"], "abc");
        assert!(agents["mtime"].as_str().is_some());
        assert_eq!(info["skills"][0]["name"], "skill-exemple");
        assert_eq!(info["skills"][0]["description"], "Exemple de skill.");
        assert_eq!(info["skills"][0]["dir"], "skill-exemple");
        assert_eq!(info["tools"][0]["name"], "rustc");
        assert_eq!(info["tools"][0]["version"], "rustc 1.85.0");

        // Replis sans eve-settings.json : model null, timezone fichier,
        // proactivity depuis PROACTIVE_PREFERENCES.md.
        fs::remove_file(&roots.settings_path).unwrap();
        write_file(
            &roots.config_path(ConfigKey::Proactive),
            "# Préférences\n\nMessages légers.\nPoints aux échéances.\n",
        );
        let info2 = generate_eve_info(&roots, &[], fixed_now());
        assert!(info2["settings"]["model"].is_null());
        assert_eq!(info2["settings"]["timezone"], "Europe/Berlin");
        let pro = info2["settings"]["proactivity"].as_str().unwrap();
        assert!(pro.contains("Messages légers."));
        assert!(pro.chars().count() <= 280);
    }

    #[test]
    fn parse_frontmatter_skill() {
        let (name, desc) = parse_skill_frontmatter(
            "---\nname: autre-skill\ndescription: \"Autre exemple.\"\nlicense: MIT\n---\n# x\n",
            "dossier",
        );
        assert_eq!(name, "autre-skill");
        assert_eq!(desc, "Autre exemple.");
        // Sans frontmatter : repli dossier, description vide.
        let (name, desc) = parse_skill_frontmatter("# Titre\ntexte\n", "mon-skill");
        assert_eq!(name, "mon-skill");
        assert_eq!(desc, "");
        // Frontmatter sans description.
        let (name, desc) = parse_skill_frontmatter("---\nname: solo\n---\n", "dossier");
        assert_eq!(name, "solo");
        assert_eq!(desc, "");
        // Description longue tronquée à 240 caractères.
        let long = format!("---\nname: x\ndescription: {}\n---\n", "d".repeat(400));
        let (_n, desc) = parse_skill_frontmatter(&long, "dossier");
        assert_eq!(desc.chars().count(), 240);
    }

    #[test]
    fn probe_outils_version() {
        assert_eq!(
            first_version_line("rustc 1.85.0 (abc)\nextra\n"),
            Some("rustc 1.85.0 (abc)".to_string())
        );
        assert_eq!(first_version_line("\n\n"), None);
        assert_eq!(first_version_line(""), None);
        let probe = |cmd: &str| -> Option<String> {
            match cmd {
                "rustc" => Some("rustc 1.85.0".to_string()),
                "git" => Some("git version 2.55.0".to_string()),
                _ => None,
            }
        };
        let tools = probe_tools_with(&probe);
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].name, "rustc");
        assert_eq!(tools[1].name, "git");
        assert_eq!(tools[1].version, "git version 2.55.0");
        // Cache : second appel sans re-sonde.
        let mut cache = ToolCache::new();
        let first = cache.get_or_probe(&probe);
        assert_eq!(first.len(), 2);
        let boom = |_cmd: &str| -> Option<String> { panic!("re-sonde interdite") };
        let second = cache.get_or_probe(&boom);
        assert_eq!(second.len(), 2);
    }

    fn backup_names(roots: &Roots) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(roots.home.clone())
            .unwrap()
            .filter_map(|e| {
                let name = e.ok()?.file_name().to_string_lossy().into_owned();
                name.contains(".bak-").then_some(name)
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn journal_impossible_refuse_avant_depot() {
        let (_dir, mut roots) = temp_roots();
        // Journal impossible : le chemin du journal est un dossier.
        roots.journal_path = roots.home.join("journal-dir");
        fs::create_dir_all(&roots.journal_path).unwrap();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let (resp, wrote) =
            handle_eve_file_write(&roots, &req("tools", "nouveau\n", &base), fixed_now());
        assert_eq!(resp["status"], "error");
        assert!(!wrote);
        assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
        assert!(backup_names(&roots).is_empty(), "aucun backup orphelin");
        assert_no_queue(&roots);
    }

    #[test]
    fn lecture_config_plus_512ko_tronquee_sha_correct() {
        let (_dir, roots) = temp_roots();
        let mut full = vec![b'a'; MAX_CONTENT_BYTES + 100_000];
        full.extend_from_slice(b"QUEUE-MARQUEUR");
        fs::write(roots.config_path(ConfigKey::Tools), &full).unwrap();
        let info = generate_eve_info(&roots, &[], fixed_now());
        let tools = info["config_files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == "tools")
            .unwrap()
            .clone();
        assert_eq!(tools["truncated"], true);
        assert_eq!(tools["size_bytes"], full.len());
        assert_eq!(tools["sha256"], sha256_hex(&full));
        let content = tools["content"].as_str().unwrap();
        assert!(content.len() <= MAX_CONTENT_BYTES);
        assert!(!content.contains("QUEUE-MARQUEUR"));
    }

    #[test]
    fn skill_md_geant_lecture_bornee_64ko() {
        let (_dir, roots) = temp_roots();
        // Frontmatter dont le nom n'apparaît qu'après 64 Ko : la lecture
        // bornée ne doit pas le voir (repli sur le nom du dossier).
        let mut content = String::from("---\nx: ");
        content.push_str(&"a".repeat(70 * 1024));
        content.push_str("\nname: nom-trop-loin\ndescription: tardive\n---\n# x\n");
        write_file(
            &roots.skills_dir.join("skill-borne").join("SKILL.md"),
            &content,
        );
        let info = generate_eve_info(&roots, &[], fixed_now());
        assert_eq!(info["skills"][0]["name"], "skill-borne");
        assert_eq!(info["skills"][0]["description"], "");
    }

    #[test]
    fn queue_symlink_content_non_traverse_id_refuse() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        // Symlink pendant pré-planté sur <id>.content : create_new
        // doit refuser sans écrire au travers ni supprimer le lien.
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "nouveau\n", &base);
        fs::create_dir_all(&roots.write_queue_dir).unwrap();
        let victim = roots.home.join("victime.txt");
        let link = roots
            .write_queue_dir
            .join(format!("{}.content", request.id));
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        let (resp, wrote) = handle_eve_file_write(&roots, &request, fixed_now());
        assert_eq!(resp["status"], "error");
        assert!(!wrote);
        assert!(!victim.exists(), "écriture au travers du symlink interdite");
        assert!(
            fs::symlink_metadata(&link).is_ok(),
            "le fichier préexistant ne doit pas être nettoyé"
        );
        assert!(!roots
            .write_queue_dir
            .join(format!("{}.json", request.id))
            .exists());
        assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
    }

    #[test]
    fn creation_fichier_absent_sha_vide_uniquement() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        // base != sha du vide → conflict, aucune création.
        let (resp, wrote) = handle_eve_file_write(
            &roots,
            &req("tools", "créé\n", &sha256_hex(b"autre\n")),
            fixed_now(),
        );
        assert_eq!(resp["status"], "conflict");
        assert!(!wrote);
        assert!(!tools_path.exists());
        assert_no_queue(&roots);
        // base == sha du vide → dépôt autorisé, création par l'agent ensuite.
        let request = req("tools", "créé\n", &sha256_hex(b""));
        let id = request.id.clone();
        let (resp, wrote) = handle_eve_file_write(&roots, &request, fixed_now());
        assert_eq!(resp["status"], "pending");
        assert!(!wrote);
        assert!(!tools_path.exists(), "le bridge ne crée pas la cible");
        assert_eq!(
            fs::read_to_string(roots.write_queue_dir.join(format!("{id}.content"))).unwrap(),
            "créé\n"
        );
    }

    #[test]
    fn home_invalide_refuse_ecriture_et_generation() {
        let (_dir, mut roots) = temp_roots();
        roots.home = PathBuf::from("home-relatif");
        let (resp, wrote) = handle_eve_file_write(
            &roots,
            &req("tools", "nouveau\n", &sha256_hex(b"")),
            fixed_now(),
        );
        assert_eq!(resp["status"], "error");
        assert!(!wrote);
        assert_no_queue(&roots);
        // Génération dégradée : aucun contenu lu depuis un home relatif.
        let info = generate_eve_info(&roots, &[], fixed_now());
        for f in info["config_files"].as_array().unwrap() {
            assert_eq!(f["content"], "");
            assert_eq!(f["size_bytes"], 0);
        }
        assert!(info["skills"].as_array().unwrap().is_empty());
    }

    #[test]
    fn conflit_contenu_borne_512ko() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        let external = "b".repeat(MAX_CONTENT_BYTES + 50_000);
        fs::write(&tools_path, &external).unwrap();
        let (resp, wrote) = handle_eve_file_write(
            &roots,
            &req(
                "tools",
                "version app\n",
                &sha256_hex("base périmée\n".as_bytes()),
            ),
            fixed_now(),
        );
        assert_eq!(resp["status"], "conflict");
        assert!(!wrote);
        assert_eq!(resp["current_truncated"], true);
        assert!(resp["current_content"].as_str().unwrap().len() <= MAX_CONTENT_BYTES);
        assert_eq!(resp["current_sha256"], sha256_hex(external.as_bytes()));
        assert_eq!(fs::read_to_string(&tools_path).unwrap(), external);
        assert_no_queue(&roots);
    }

    #[test]
    fn permissions_cible_inchangees_file_restrictive() {
        use std::os::unix::fs::PermissionsExt as _;
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        fs::set_permissions(&tools_path, fs::Permissions::from_mode(0o660)).unwrap();
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "nouveau\n", &base);
        let id = request.id.clone();
        let (resp, wrote) = handle_eve_file_write(&roots, &request, fixed_now());
        assert_eq!(resp["status"], "pending");
        assert!(!wrote);
        let mode = fs::metadata(&tools_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o660, "permissions de la cible touchées");
        assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
        let dmode = fs::metadata(&roots.write_queue_dir)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dmode, 0o700, "dossier write-queue non restrictif");
        for name in [
            format!("{id}.content"),
            format!("{id}.json"),
            "wake.jsonl".to_string(),
        ] {
            let fmode = fs::metadata(roots.write_queue_dir.join(&name))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(fmode, 0o600, "{name} non restrictif");
        }
    }

    #[test]
    fn cache_outils_vide_non_cache() {
        let mut cache = ToolCache::new();
        let empty_probe = |_cmd: &str| -> Option<String> { None };
        assert!(cache.get_or_probe(&empty_probe).is_empty());
        // Un échec/une liste vide ne doit pas être cachée 10 min :
        // l'appel suivant re-sonde.
        let ok_probe =
            |cmd: &str| -> Option<String> { (cmd == "rustc").then(|| "rustc 1.85.0".to_string()) };
        let tools = cache.get_or_probe(&ok_probe);
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "rustc");
    }

    #[test]
    fn noms_skills_et_agent_bornes_120() {
        let (_dir, roots) = temp_roots();
        write_file(
            &roots.config_path(ConfigKey::Identity),
            &format!("- **Name:** {}\n", "N".repeat(200)),
        );
        write_file(
            &roots.skills_dir.join("long").join("SKILL.md"),
            &format!("---\nname: {}\ndescription: d\n---\n", "s".repeat(200)),
        );
        let info = generate_eve_info(&roots, &[], fixed_now());
        assert_eq!(
            info["settings"]["agent_name"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            120
        );
        assert_eq!(
            info["skills"][0]["name"].as_str().unwrap().chars().count(),
            120
        );
    }

    #[test]
    fn toctou_modification_entre_lecture_et_depot_conflit() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        // Modification externe simulée entre lecture initiale et dépôt.
        let hook_path = tools_path.clone();
        let hook = move || {
            fs::write(&hook_path, "modifié entre-temps\n").unwrap();
        };
        let (resp, wrote) = handle_eve_file_write_with_hook(
            &roots,
            &req("tools", "version app\n", &base),
            fixed_now(),
            &hook,
        );
        assert_eq!(resp["status"], "conflict");
        assert_eq!(resp["current_content"], "modifié entre-temps\n");
        assert!(!wrote);
        // Aucun écrasement : la modification externe survit.
        assert_eq!(
            fs::read_to_string(&tools_path).unwrap(),
            "modifié entre-temps\n"
        );
        assert!(backup_names(&roots).is_empty(), "aucun backup");
        assert_no_queue(&roots);
        // Aucune trace journal pour une écriture refusée.
        let journal = fs::read_to_string(&roots.journal_path).unwrap_or_default();
        assert!(journal.trim().is_empty());
    }

    #[test]
    fn journal_casse_entre_lecture_et_depot_refuse() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        // Le journal devient impossible entre lecture et dépôt :
        // refus avant dépôt, cible inchangée, aucun fichier en file.
        let journal_path = roots.journal_path.clone();
        let hook = move || {
            let _ = fs::remove_file(&journal_path);
            fs::create_dir_all(&journal_path).unwrap();
        };
        let (resp, wrote) = handle_eve_file_write_with_hook(
            &roots,
            &req("tools", "nouveau\n", &base),
            fixed_now(),
            &hook,
        );
        assert_eq!(resp["status"], "error");
        assert!(!wrote);
        assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
        assert_no_queue(&roots);
    }

    #[test]
    fn sonde_lente_ne_bloque_pas_snapshot() {
        let cache = SharedToolCache::new();
        let started = Instant::now();
        let first = cache.snapshot_or_refresh(|| {
            std::thread::sleep(Duration::from_millis(1500));
            vec![ToolInfo {
                name: "rustc".to_string(),
                version: "rustc 1.85.0".to_string(),
            }]
        });
        let elapsed = started.elapsed();
        assert!(
            first.is_empty(),
            "snapshot initial vide servi tout de suite"
        );
        assert!(
            elapsed < Duration::from_millis(300),
            "snapshot bloqué {elapsed:?} sur la sonde lente"
        );
        // Le fond finit par publier ; le snapshot suit sans blocage.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let tools = cache.snapshot();
            if tools.len() == 1 {
                assert_eq!(tools[0].name, "rustc");
                break;
            }
            assert!(
                Instant::now() < deadline,
                "rafraîchissement fond jamais publié"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
        // Cache frais : pas de re-sonde.
        let tools = cache.snapshot_or_refresh(|| panic!("re-sonde interdite"));
        assert_eq!(tools.len(), 1);
    }

    #[test]
    fn sonde_en_echec_reessaie_au_tick_suivant() {
        let cache = SharedToolCache::new();
        let _ = cache.snapshot_or_refresh(|| panic!("sonde en panne"));
        // Laisser l'échec se terminer, puis réessayer : doit re-sonder.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let tools = cache.snapshot_or_refresh(|| {
                vec![ToolInfo {
                    name: "git".to_string(),
                    version: "git version 2.55.0".to_string(),
                }]
            });
            if tools.len() == 1 {
                break;
            }
            assert!(Instant::now() < deadline, "aucun réessai après échec");
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(cache.snapshot()[0].name, "git");
    }

    #[test]
    fn trame_ws_trop_grosse_refusee_sans_deserialiser() {
        let id = uuid::Uuid::new_v4().to_string();
        let big = serde_json::json!({
            "type": "eve_file_write",
            "id": id,
            "path_key": "tools",
            "content": "x".repeat(MAX_WS_FRAME_BYTES),
            "base_sha256": sha256_hex(b""),
        })
        .to_string();
        assert!(big.len() > MAX_WS_FRAME_BYTES);
        let err = oversized_eve_file_write_error(&big).expect("refus attendu");
        assert_eq!(err["status"], "error");
        assert_eq!(err["id"], id);
        // Trame normale : pas de refus.
        let small = serde_json::json!({"type": "eve_file_write", "id": id}).to_string();
        assert!(oversized_eve_file_write_error(&small).is_none());
        // Grosse trame d'un autre type : hors périmètre de la borne.
        let chat =
            serde_json::json!({"type": "msg", "text": "x".repeat(MAX_WS_FRAME_BYTES)}).to_string();
        assert!(oversized_eve_file_write_error(&chat).is_none());
    }

    #[test]
    fn trame_pire_cas_512kio_controles_acceptee_et_traitee() {
        // Pire cas légal (spec F3a) : contenu de 512 Kio composé de
        // caractères de contrôle, échappés \uXXXX (6 octets chacun)
        // par serde_json → trame ≈ 3 145 868 octets, au-delà de
        // l'ancienne borne de 1 Mio mais sous la borne serveur 4 Mio.
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "contenu initial\n");
        let base = sha256_hex(b"contenu initial\n");
        let content = "\u{1}".repeat(MAX_CONTENT_BYTES);
        assert_eq!(content.len(), MAX_CONTENT_BYTES);
        let id = uuid::Uuid::new_v4().to_string();
        let frame = serde_json::json!({
            "type": "eve_file_write",
            "id": id,
            "path_key": "tools",
            "content": content,
            "base_sha256": base,
        })
        .to_string();
        assert!(frame.len() > 1024 * 1024, "trame={}", frame.len());
        assert!(frame.len() < 4 * 1024 * 1024, "trame={}", frame.len());
        // La borne de trame laisse passer le pire cas légal…
        assert!(oversized_eve_file_write_error(&frame).is_none());
        // …et le traitement bout-en-bout dépose le contenu tel quel.
        let req: EveFileWriteReq = serde_json::from_str(&frame).unwrap();
        let (resp, wrote) = handle_eve_file_write(&roots, &req, fixed_now());
        assert_eq!(resp["status"], "pending", "resp={resp}");
        assert!(!wrote);
        assert_eq!(fs::read(&tools_path).unwrap(), b"contenu initial\n");
        assert_eq!(
            fs::read(roots.write_queue_dir.join(format!("{id}.content"))).unwrap(),
            content.as_bytes()
        );
    }

    #[test]
    fn trame_au_dela_4mio_refusee_message_explicite() {
        assert_eq!(MAX_WS_FRAME_BYTES, 4 * 1024 * 1024);
        let id = uuid::Uuid::new_v4().to_string();
        let envelope = |content: &str| {
            serde_json::json!({
                "type": "eve_file_write",
                "id": id,
                "path_key": "tools",
                "content": content,
                "base_sha256": sha256_hex(b""),
            })
            .to_string()
        };
        // À la borne exacte (4 Mio) : acceptée par le garde de trame
        // (le refus éventuel vient ensuite du plafond de contenu).
        let base_len = envelope("").len();
        let at_bound = envelope(&"x".repeat(MAX_WS_FRAME_BYTES - base_len));
        assert_eq!(at_bound.len(), MAX_WS_FRAME_BYTES);
        assert!(oversized_eve_file_write_error(&at_bound).is_none());
        // Un octet au-delà : refus explicite, message à jour.
        let over = envelope(&"x".repeat(MAX_WS_FRAME_BYTES - base_len + 1));
        assert_eq!(over.len(), MAX_WS_FRAME_BYTES + 1);
        let err = oversized_eve_file_write_error(&over).expect("refus attendu");
        assert_eq!(err["status"], "error");
        assert_eq!(err["id"], id);
        assert!(
            err["error"].as_str().unwrap().contains("4 Mio"),
            "error={}",
            err["error"]
        );
        // Trame chat > 4 Mio : hors périmètre, comportement inchangé.
        let chat = serde_json::json!({"type": "msg", "text": "x".repeat(MAX_WS_FRAME_BYTES + 1)})
            .to_string();
        assert!(oversized_eve_file_write_error(&chat).is_none());
    }

    #[test]
    fn timeouts_sondes_et_sync_dir() {
        assert_eq!(probe_timeout("semgrep"), Duration::from_secs(6));
        assert_eq!(probe_timeout("rustc"), Duration::from_secs(2));
        assert_eq!(probe_timeout("git"), Duration::from_secs(2));
        let dir = tempfile::tempdir().unwrap();
        sync_dir(dir.path()).unwrap();
        // HOME vide refusé explicitement.
        let roots = Roots::from_home(PathBuf::new());
        assert!(roots.validate().is_err());
    }

    #[test]
    fn lecture_bornee_streaming_sha_et_tete() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gros.bin");
        let mut full = vec![b'z'; 300_000];
        full.extend_from_slice(b"FIN");
        fs::write(&path, &full).unwrap();
        let bounded = read_bounded_file(&path, 1000).unwrap();
        assert_eq!(bounded.total, full.len() as u64);
        assert_eq!(bounded.head.len(), 1000);
        assert!(bounded.truncated);
        assert_eq!(bounded.sha256, sha256_hex(&full));
        let exact = read_bounded_file(&path, full.len()).unwrap();
        assert!(!exact.truncated);
        assert_eq!(exact.head, full);
    }

    #[test]
    fn depot_id_duplique_error_sans_ecraser_file() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "premier\n", &base);
        deposit_pending(&roots, &request);
        // Même id, contenu différent : error explicite, file intacte.
        let mut dup = req("tools", "second\n", &base);
        dup.id = request.id.clone();
        let (resp, wrote) = handle_eve_file_write(&roots, &dup, fixed_now());
        assert_eq!(resp["status"], "error");
        assert!(!wrote);
        assert!(
            resp["error"].as_str().unwrap().contains("déjà en file"),
            "error={}",
            resp["error"]
        );
        assert_eq!(
            fs::read_to_string(
                roots
                    .write_queue_dir
                    .join(format!("{}.content", request.id))
            )
            .unwrap(),
            "premier\n"
        );
        let wake = fs::read_to_string(roots.write_queue_dir.join("wake.jsonl")).unwrap();
        assert_eq!(wake.lines().filter(|l| !l.trim().is_empty()).count(), 1);
        assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
    }

    #[test]
    fn depot_echec_wake_nettoie_fichiers_crees() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        // wake.jsonl est un dossier : l'append échoue après création
        // de .content/.json, qui doivent être nettoyés.
        fs::create_dir_all(roots.write_queue_dir.join("wake.jsonl")).unwrap();
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "nouveau\n", &base);
        let (resp, wrote) = handle_eve_file_write(&roots, &request, fixed_now());
        assert_eq!(resp["status"], "error");
        assert!(!wrote);
        assert!(!roots
            .write_queue_dir
            .join(format!("{}.content", request.id))
            .exists());
        assert!(!roots
            .write_queue_dir
            .join(format!("{}.json", request.id))
            .exists());
        assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
    }

    #[test]
    fn accuse_ok_trame_finale_nettoyage_apres_envoi() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "appliqué\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        // L'agent applique (outil sanctionné simulé) puis dépose l'accusé.
        fs::write(&tools_path, "appliqué\n").unwrap();
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1,
                "type": "eve_file_write_result",
                "id": id,
                "status": "ok",
                "new_sha256": sha256_hex("appliqué\n".as_bytes()),
                "mtime": "2026-01-15T10:31:06+01:00",
                "backup_name": "TOOLS.md.bak-20260115-103106",
            }),
        );
        let deliveries = collect_write_acks(&roots);
        assert_eq!(deliveries.len(), 1);
        let delivery = &deliveries[0];
        assert_eq!(delivery.frame["status"], "ok");
        assert_eq!(delivery.frame["id"], id);
        assert_eq!(
            delivery.frame["new_sha256"],
            sha256_hex("appliqué\n".as_bytes())
        );
        assert_eq!(
            delivery.frame["backup_name"],
            "TOOLS.md.bak-20260115-103106"
        );
        assert_eq!(delivery.frame["mtime"], "2026-01-15T10:31:06+01:00");
        assert!(delivery.info_refresh, "ok déclenche un eve_info frais");
        // Avant envoi WS réussi : rien n'est nettoyé.
        assert_eq!(delivery.cleanup_paths.len(), 3);
        for p in &delivery.cleanup_paths {
            assert!(p.exists(), "nettoyé trop tôt: {p:?}");
        }
        // Après envoi simulé : nettoyage complet, cible conservée.
        cleanup_ack_files(&delivery.cleanup_paths);
        for p in &delivery.cleanup_paths {
            assert!(!p.exists(), "résidu après nettoyage: {p:?}");
        }
        assert_eq!(fs::read_to_string(&tools_path).unwrap(), "appliqué\n");
        assert!(collect_write_acks(&roots).is_empty());
    }

    #[test]
    fn accuse_ok_sha_incoherent_erreur_synthetique() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "nouveau\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "ok",
                "new_sha256": sha256_hex(b"autre contenu\n"),
                "backup_name": "TOOLS.md.bak-20260115-103106",
            }),
        );
        let deliveries = collect_write_acks(&roots);
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].frame["status"], "error");
        assert_eq!(deliveries[0].frame["id"], id);
        assert!(!deliveries[0].info_refresh);
        assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
    }

    #[test]
    fn accuse_ok_sans_backup_erreur_synthetique() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "nouveau\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "ok",
                "new_sha256": sha256_hex(b"nouveau\n"),
                "backup_name": "  ",
            }),
        );
        let deliveries = collect_write_acks(&roots);
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].frame["status"], "error");
        assert!(!deliveries[0].info_refresh);
    }

    #[test]
    fn accuse_conflict_relecture_canonique() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "version app\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        // La cible change entre dépôt et application ; l'accusé
        // conflit porte des champs périmés que le bridge ignore.
        fs::write(&tools_path, "modifié entre-temps\n").unwrap();
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "conflict",
                "current_content": "périmé",
                "current_sha256": sha256_hex("périmé".as_bytes()),
            }),
        );
        let deliveries = collect_write_acks(&roots);
        assert_eq!(deliveries.len(), 1);
        let frame = &deliveries[0].frame;
        assert_eq!(frame["status"], "conflict");
        assert_eq!(frame["current_content"], "modifié entre-temps\n");
        assert_eq!(
            frame["current_sha256"],
            sha256_hex("modifié entre-temps\n".as_bytes())
        );
        assert!(!deliveries[0].info_refresh);
        assert_eq!(
            fs::read_to_string(&tools_path).unwrap(),
            "modifié entre-temps\n"
        );
    }

    #[test]
    fn accuse_error_message_borne() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "nouveau\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "error",
                "error": "é".repeat(2000),
            }),
        );
        let deliveries = collect_write_acks(&roots);
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].frame["status"], "error");
        let message = deliveries[0].frame["error"].as_str().unwrap();
        assert!(message.chars().count() <= 500, "message non borné");
        assert!(!message.is_empty());
        assert!(!deliveries[0].info_refresh);
    }

    #[test]
    fn accuse_malforme_erreur_synthetique_sans_boucle() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "nouveau\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        write_raw_ack(&roots, &format!("{id}.json"), "pas du json {");
        let deliveries = collect_write_acks(&roots);
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].frame["status"], "error");
        assert_eq!(deliveries[0].frame["id"], id);
        let message = deliveries[0].frame["error"].as_str().unwrap();
        assert!(message.chars().count() <= 500);
        // Nettoyage après envoi : pas de boucle de renvoi.
        cleanup_ack_files(&deliveries[0].cleanup_paths);
        assert!(collect_write_acks(&roots).is_empty());
        assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
    }

    #[test]
    fn accuse_id_incoherent_erreur_synthetique() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "nouveau\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result",
                "id": uuid::Uuid::new_v4().to_string(),
                "status": "error", "error": "x",
            }),
        );
        let deliveries = collect_write_acks(&roots);
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].frame["status"], "error");
        assert_eq!(deliveries[0].frame["id"], id);
    }

    #[test]
    fn accuse_sans_demande_mis_en_quarantaine() {
        let (_dir, roots) = temp_roots();
        let id = uuid::Uuid::new_v4().to_string();
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "ok",
                "new_sha256": sha256_hex(b"x\n"),
                "backup_name": "TOOLS.md.bak-20260115-103106",
            }),
        );
        let mut collector = AckCollector::new();
        assert!(collector.collect(&roots, fixed_now()).is_empty());
        // Quarantaine dès la première constatation : déplacé, pas relayé.
        assert!(!roots
            .write_queue_dir
            .join("results")
            .join(format!("{id}.json"))
            .exists());
        assert!(roots
            .write_queue_dir
            .join("results-quarantine")
            .join(format!("{id}.json"))
            .exists());
        // Tick suivant : rien à re-signaler.
        assert!(collector.collect(&roots, fixed_now()).is_empty());
        assert!(collect_write_acks(&roots).is_empty());
    }

    #[test]
    fn accuse_nom_non_uuid_mis_en_quarantaine() {
        let (_dir, roots) = temp_roots();
        write_raw_ack(&roots, "pas-un-uuid.json", "{}");
        assert!(collect_write_acks(&roots).is_empty());
        assert!(!roots
            .write_queue_dir
            .join("results")
            .join("pas-un-uuid.json")
            .exists());
        assert!(roots
            .write_queue_dir
            .join("results-quarantine")
            .join("pas-un-uuid.json")
            .exists());
        assert!(collect_write_acks(&roots).is_empty());
    }

    #[test]
    fn collecte_accuses_bornee_128() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        for _ in 0..130 {
            let request = req("tools", "nouveau\n", &base);
            let id = request.id.clone();
            deposit_pending(&roots, &request);
            write_ack(
                &roots,
                &id,
                &serde_json::json!({
                    "schema": 1, "type": "eve_file_write_result", "id": id,
                    "status": "error", "error": "échec simulé",
                }),
            );
        }
        let first = collect_write_acks(&roots);
        assert_eq!(first.len(), 128);
        for d in &first {
            cleanup_ack_files(&d.cleanup_paths);
        }
        let second = collect_write_acks(&roots);
        assert_eq!(second.len(), 2);
    }

    #[test]
    fn collecte_orphelins_n_affament_pas_les_valides() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        // 130 accusés orphelins triés avant la demande valide.
        for i in 0..130u32 {
            let orphan = format!("00000000-0000-4000-8000-{i:012}");
            write_ack(
                &roots,
                &orphan,
                &serde_json::json!({
                    "schema": 1, "type": "eve_file_write_result", "id": orphan,
                    "status": "error", "error": "orphelin",
                }),
            );
        }
        let mut request = req("tools", "nouveau\n", &base);
        request.id = "ffffffff-ffff-4fff-bfff-ffffffffffff".to_string();
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "error", "error": "échec simulé",
            }),
        );
        let deliveries = collect_write_acks(&roots);
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].frame["id"], id);
        assert_eq!(deliveries[0].frame["status"], "error");
        // Les orphelins ont été mis en quarantaine, pas seulement ignorés.
        let quarantined = fs::read_dir(roots.write_queue_dir.join("results-quarantine"))
            .unwrap()
            .count();
        assert_eq!(quarantined, 130);
    }

    #[test]
    fn accuse_trop_gros_64kio_erreur_synthetique() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "nouveau\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        // Accusé JSON valide mais > 64 Kio : malformé pour le bridge.
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "error", "error": "x".repeat(100 * 1024),
            }),
        );
        let deliveries = collect_write_acks(&roots);
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].frame["status"], "error");
        assert_eq!(deliveries[0].frame["id"], id);
        let message = deliveries[0].frame["error"].as_str().unwrap();
        assert!(message.chars().count() <= 500, "erreur non bornée");
        assert!(message.contains("invalide"), "message={message}");
    }

    #[test]
    fn content_altere_ou_longueur_differente_erreur_synthetique() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        for tamper in ["sha", "longueur"] {
            let request = req("tools", "nouveau\n", &base);
            let id = request.id.clone();
            deposit_pending(&roots, &request);
            let content_path = roots.write_queue_dir.join(format!("{id}.content"));
            if tamper == "sha" {
                fs::write(&content_path, "modifie\n").unwrap(); // même longueur (8 octets), autre sha
            } else {
                fs::write(&content_path, "nouveau\nX").unwrap(); // longueur ≠ meta.bytes
            }
            fs::write(&tools_path, "nouveau\n").unwrap();
            write_ack(
                &roots,
                &id,
                &serde_json::json!({
                    "schema": 1, "type": "eve_file_write_result", "id": id,
                    "status": "ok",
                    "new_sha256": sha256_hex(b"nouveau\n"),
                    "backup_name": "TOOLS.md.bak-20260115-103106",
                }),
            );
            let deliveries = collect_write_acks(&roots);
            assert_eq!(deliveries.len(), 1, "tamper={tamper}");
            assert_eq!(
                deliveries[0].frame["status"], "error",
                "tamper={tamper} ne doit pas relayer ok"
            );
            assert!(!deliveries[0].info_refresh);
            cleanup_ack_files(&deliveries[0].cleanup_paths);
            fs::write(&tools_path, "initial\n").unwrap();
        }
    }

    #[test]
    fn meta_base_sha_invalide_erreur_synthetique() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "nouveau\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        let meta_path = roots.write_queue_dir.join(format!("{id}.json"));
        let mut meta = queue_meta(&roots, &id);
        meta["base_sha256"] = serde_json::json!("pas-du-hexa");
        fs::write(&meta_path, meta.to_string()).unwrap();
        fs::write(&tools_path, "nouveau\n").unwrap();
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "ok",
                "new_sha256": sha256_hex(b"nouveau\n"),
                "backup_name": "TOOLS.md.bak-20260115-103106",
            }),
        );
        let deliveries = collect_write_acks(&roots);
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].frame["status"], "error");
        assert!(!deliveries[0].info_refresh);
    }

    #[test]
    fn ok_cible_restee_au_base_erreur_application_non_constatee() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "nouveau\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        // Accusé ok mais la cible n'a pas bougé (application non constatée).
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "ok",
                "new_sha256": sha256_hex(b"nouveau\n"),
                "backup_name": "TOOLS.md.bak-20260115-103106",
            }),
        );
        let deliveries = collect_write_acks(&roots);
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].frame["status"], "error");
        assert!(
            deliveries[0].frame["error"]
                .as_str()
                .unwrap()
                .contains("application non constatée"),
            "error={}",
            deliveries[0].frame["error"]
        );
        assert!(!deliveries[0].info_refresh);
    }

    #[test]
    fn ok_cible_troisieme_valeur_relai_ok() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "nouveau\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        // L'agent a appliqué, puis le fichier a encore avancé avant le tick.
        fs::write(&tools_path, "avancé après application\n").unwrap();
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "ok",
                "new_sha256": sha256_hex(b"nouveau\n"),
                "backup_name": "TOOLS.md.bak-20260115-103106",
            }),
        );
        let deliveries = collect_write_acks(&roots);
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].frame["status"], "ok");
        assert!(deliveries[0].info_refresh);
    }

    #[test]
    fn accuse_malforme_non_supprimable_signale_une_fois() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "nouveau\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        // <uuid>.json est un répertoire : malformé et remove_file échoue.
        let ack_dir = roots
            .write_queue_dir
            .join("results")
            .join(format!("{id}.json"));
        fs::create_dir_all(&ack_dir).unwrap();
        let mut collector = AckCollector::new();
        let deliveries = collector.collect(&roots, fixed_now());
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].frame["status"], "error");
        // Envoi simulé réussi + nettoyage tenté : le répertoire survit.
        collector.cleanup(&deliveries[0].cleanup_paths);
        assert!(ack_dir.is_dir());
        // Pas de re-signalement chaque seconde tant qu'il ne change pas.
        assert!(collector.collect(&roots, fixed_now()).is_empty());
        assert!(collector.collect(&roots, fixed_now()).is_empty());
        // S'il change (remplacé par un vrai accusé), re-signalé.
        fs::remove_dir(&ack_dir).unwrap();
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "error", "error": "échec réel",
            }),
        );
        // La demande a été nettoyée au premier cleanup (meta/content
        // supprimés) : le nouvel accusé est orphelin → quarantaine,
        // donc toujours aucune livraison, mais pas de boucle non plus.
        assert!(collector.collect(&roots, fixed_now()).is_empty());
        assert!(roots
            .write_queue_dir
            .join("results-quarantine")
            .join(format!("{id}.json"))
            .exists());
    }

    #[test]
    fn dossier_file_symlink_depot_refuse() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let victim = roots.home.join("victime-dir");
        fs::create_dir_all(&victim).unwrap();
        std::os::unix::fs::symlink(&victim, &roots.write_queue_dir).unwrap();
        let base = sha256_hex(b"initial\n");
        let (resp, wrote) =
            handle_eve_file_write(&roots, &req("tools", "nouveau\n", &base), fixed_now());
        assert_eq!(resp["status"], "error");
        assert!(!wrote);
        assert!(
            fs::read_dir(&victim).unwrap().next().is_none(),
            "dépôt au travers du symlink interdit"
        );
        assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
        // La collecte refuse aussi de travailler au travers du lien.
        let orphan_id = uuid::Uuid::new_v4().to_string();
        let victim_results = victim.join("results");
        fs::create_dir_all(&victim_results).unwrap();
        fs::write(victim_results.join(format!("{orphan_id}.json")), "{}").unwrap();
        assert!(collect_write_acks(&roots).is_empty());
        assert!(
            victim_results.join(format!("{orphan_id}.json")).exists(),
            "collecte au travers du symlink interdite"
        );
    }

    #[test]
    fn depot_incomplet_age_wake_reemis_une_fois() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "nouveau\n", &base);
        deposit_pending(&roots, &request);
        let wake_path = roots.write_queue_dir.join("wake.jsonl");
        let wake_lines = |roots: &Roots| {
            fs::read_to_string(roots.write_queue_dir.join("wake.jsonl"))
                .unwrap_or_default()
                .lines()
                .filter(|l| !l.trim().is_empty())
                .count()
        };
        assert_eq!(wake_lines(&roots), 1);
        let mut collector = AckCollector::new();
        let now = chrono::Local::now();
        // Meta jeune (< 60 s) : pas de ré-émission.
        assert!(collector.collect(&roots, now).is_empty());
        assert_eq!(wake_lines(&roots), 1);
        // Meta âgée > 60 s sans accusé : wake ré-émis une fois.
        let aged = now + chrono::Duration::seconds(120);
        assert!(collector.collect(&roots, aged).is_empty());
        assert_eq!(wake_lines(&roots), 2);
        let _ = wake_path;
        // Une fois par id et par processus.
        let later = now + chrono::Duration::seconds(600);
        assert!(collector.collect(&roots, later).is_empty());
        assert_eq!(wake_lines(&roots), 2);
    }

    #[test]
    fn meta_avec_accuse_pas_de_reemission_wake() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "nouveau\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "error", "error": "échec simulé",
            }),
        );
        let mut collector = AckCollector::new();
        let aged = chrono::Local::now() + chrono::Duration::seconds(120);
        let deliveries = collector.collect(&roots, aged);
        assert_eq!(deliveries.len(), 1);
        let wake = fs::read_to_string(roots.write_queue_dir.join("wake.jsonl")).unwrap();
        assert_eq!(
            wake.lines().filter(|l| !l.trim().is_empty()).count(),
            1,
            "pas de ré-émission quand un accusé attend"
        );
    }

    #[test]
    fn content_orphelin_age_supprime_jeune_conserve() {
        let (_dir, roots) = temp_roots();
        fs::create_dir_all(&roots.write_queue_dir).unwrap();
        let orphan = roots
            .write_queue_dir
            .join(format!("{}.content", uuid::Uuid::new_v4()));
        fs::write(&orphan, "orphelin\n").unwrap();
        let mut collector = AckCollector::new();
        let now = chrono::Local::now();
        assert!(collector.collect(&roots, now).is_empty());
        assert!(orphan.exists(), "content jeune conservé");
        let aged = now + chrono::Duration::seconds(120);
        assert!(collector.collect(&roots, aged).is_empty());
        assert!(!orphan.exists(), "content orphelin âgé supprimé");
    }

    #[test]
    fn backup_name_strict_et_mtime_illisible_repli() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        for bad in [
            "../TOOLS.md.bak-20260115-103106",
            "TOOLS.md-sans-bak",
            "TOOLS.md.bak-20260115-103106\u{7}",
            "dossier/TOOLS.md.bak-20260115-103106",
        ] {
            let request = req("tools", "nouveau\n", &base);
            let id = request.id.clone();
            deposit_pending(&roots, &request);
            fs::write(&tools_path, "nouveau\n").unwrap();
            write_ack(
                &roots,
                &id,
                &serde_json::json!({
                    "schema": 1, "type": "eve_file_write_result", "id": id,
                    "status": "ok",
                    "new_sha256": sha256_hex(b"nouveau\n"),
                    "backup_name": bad,
                }),
            );
            let deliveries = collect_write_acks(&roots);
            assert_eq!(deliveries.len(), 1, "bad={bad:?}");
            assert_eq!(
                deliveries[0].frame["status"], "error",
                "bad={bad:?} doit être rejeté, pas tronqué"
            );
            cleanup_ack_files(&deliveries[0].cleanup_paths);
            fs::write(&tools_path, "initial\n").unwrap();
        }
        // mtime illisible : repli sur le mtime réel de la cible.
        let request = req("tools", "nouveau\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        fs::write(&tools_path, "nouveau\n").unwrap();
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "ok",
                "new_sha256": sha256_hex(b"nouveau\n"),
                "mtime": "pas une date",
                "backup_name": "TOOLS.md.bak-20260115-103106",
            }),
        );
        let deliveries = collect_write_acks(&roots);
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].frame["status"], "ok");
        let mtime = deliveries[0].frame["mtime"].as_str().unwrap();
        assert_ne!(mtime, "pas une date");
        assert!(
            chrono::DateTime::parse_from_rfc3339(mtime).is_ok(),
            "mtime={mtime}"
        );
    }

    #[test]
    fn uuid_canonique_noms_et_id_final_original() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let mut request = req("tools", "nouveau\n", &base);
        let canonical = uuid::Uuid::new_v4().to_string();
        request.id = canonical.to_uppercase();
        let (resp, _) = handle_eve_file_write(&roots, &request, fixed_now());
        assert_eq!(resp["status"], "pending");
        // La réponse pending garde l'id tel qu'envoyé (corrélation serveur).
        assert_eq!(resp["id"], canonical.to_uppercase());
        // Noms de fichiers canoniques (minuscules).
        assert!(roots
            .write_queue_dir
            .join(format!("{canonical}.content"))
            .exists());
        assert!(roots
            .write_queue_dir
            .join(format!("{canonical}.json"))
            .exists());
        let meta = queue_meta(&roots, &canonical);
        assert_eq!(meta["id"], canonical);
        assert_eq!(meta["request_id"], canonical.to_uppercase());
        // Accusé canonique → trame finale avec l'id d'origine.
        fs::write(&tools_path, "nouveau\n").unwrap();
        write_ack(
            &roots,
            &canonical,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": canonical,
                "status": "ok",
                "new_sha256": sha256_hex(b"nouveau\n"),
                "backup_name": "TOOLS.md.bak-20260115-103106",
            }),
        );
        let deliveries = collect_write_acks(&roots);
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].frame["status"], "ok");
        assert_eq!(deliveries[0].frame["id"], canonical.to_uppercase());
    }

    #[test]
    fn scan_1024_entrees_non_json_borne_et_valide_livre() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "nouveau\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        fs::write(&tools_path, "nouveau\n").unwrap();
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "ok",
                "new_sha256": sha256_hex(b"nouveau\n"),
                "backup_name": "TOOLS.md.bak-20260115-103106",
            }),
        );
        // 1100 fichiers non-json âgés dans results/ : le scan compte
        // les entrées scannées (plafond 1024), met les non-json âgés
        // en quarantaine, et l'accusé valide finit livré.
        let results = roots.write_queue_dir.join("results");
        for i in 0..1100 {
            fs::write(results.join(format!("temp-{i:04}.tmp")), "x").unwrap();
        }
        let mut collector = AckCollector::new();
        let aged = chrono::Local::now() + chrono::Duration::seconds(120);
        let count_tmp = || {
            fs::read_dir(&results)
                .unwrap()
                .filter(|e| {
                    e.as_ref()
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .ends_with(".tmp")
                })
                .count()
        };
        // La borne de 1024 entrées scannées par passe rend le nombre
        // de passes dépendant de l'ordre de `read_dir` (propre au
        // filesystem) : si l'accusé valide est dans la première
        // fenêtre, il est livré dès la première passe alors que
        // 1100 - 1023 = 77 fichiers .tmp restent hors fenêtre.
        // Comme le daemon, on nettoie après livraison et on
        // continue les passes jusqu'à drainage complet, au lieu de
        // s'arrêter à la livraison.
        let mut delivered = Vec::new();
        for _pass in 0..5 {
            let batch = collector.collect(&roots, aged);
            for delivery in &batch {
                collector.cleanup(&delivery.cleanup_paths);
            }
            delivered.extend(batch);
            if !delivered.is_empty() && count_tmp() == 0 {
                break;
            }
        }
        assert_eq!(delivered.len(), 1, "accusé valide jamais livré");
        assert_eq!(delivered[0].frame["status"], "ok");
        // Tous les non-json âgés ont été quarantinés (plafond 256
        // appliqué : les plus anciens purgés au fil de l'eau).
        assert_eq!(count_tmp(), 0);
        let quarantined = fs::read_dir(roots.write_queue_dir.join("results-quarantine"))
            .unwrap()
            .count();
        assert!(quarantined <= 256, "quarantaine non bornée: {quarantined}");
    }

    #[test]
    fn fichier_non_json_jeune_non_touche_age_quarantaine() {
        let (_dir, roots) = temp_roots();
        let results = roots.write_queue_dir.join("results");
        fs::create_dir_all(&results).unwrap();
        // Fichier temporaire d'un dépôt d'accusé de l'agent en cours.
        let tmp = results.join(".ack-en-cours.tmp");
        fs::write(&tmp, "partiel").unwrap();
        let mut collector = AckCollector::new();
        let now = chrono::Local::now();
        assert!(collector.collect(&roots, now).is_empty());
        assert!(tmp.exists(), "fichier jeune touché par la collecte");
        let aged = now + chrono::Duration::seconds(120);
        assert!(collector.collect(&roots, aged).is_empty());
        assert!(!tmp.exists(), "fichier âgé non quarantiné");
        assert!(roots
            .write_queue_dir
            .join("results-quarantine")
            .join(".ack-en-cours.tmp")
            .exists());
    }

    #[test]
    fn quarantaine_plafond_256_purge_plus_anciens() {
        let (_dir, roots) = temp_roots();
        let quarantine = roots.write_queue_dir.join("results-quarantine");
        fs::create_dir_all(&quarantine).unwrap();
        for i in 0..260 {
            fs::write(quarantine.join(format!("q{i:03}.json")), "x").unwrap();
        }
        // Un orphelin de plus déclenche la purge des plus anciens.
        let id = uuid::Uuid::new_v4().to_string();
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "error", "error": "orphelin",
            }),
        );
        assert!(collect_write_acks(&roots).is_empty());
        let names: Vec<String> = fs::read_dir(&quarantine)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), 256, "plafond quarantaine non appliqué");
        assert!(
            !names.contains(&"q000.json".to_string()),
            "plus ancien non purgé"
        );
        assert!(
            names.contains(&format!("{id}.json")),
            "nouvel orphelin absent"
        );
    }

    #[test]
    fn quarantaine_collision_suffixe() {
        let (_dir, roots) = temp_roots();
        let id = uuid::Uuid::new_v4().to_string();
        let quarantine = roots.write_queue_dir.join("results-quarantine");
        fs::create_dir_all(&quarantine).unwrap();
        fs::write(quarantine.join(format!("{id}.json")), "ancien").unwrap();
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "error", "error": "orphelin",
            }),
        );
        assert!(collect_write_acks(&roots).is_empty());
        assert_eq!(
            fs::read_to_string(quarantine.join(format!("{id}.json"))).unwrap(),
            "ancien",
            "collision écrasée"
        );
        assert!(quarantine.join(format!("{id}.json-1")).exists());
    }

    #[test]
    fn nom_non_utf8_quarantaine() {
        use std::os::unix::ffi::OsStrExt as _;
        let (_dir, roots) = temp_roots();
        let results = roots.write_queue_dir.join("results");
        fs::create_dir_all(&results).unwrap();
        let name = std::ffi::OsStr::from_bytes(b"bad-\xff.json");
        fs::write(results.join(name), "{}").unwrap();
        assert!(collect_write_acks(&roots).is_empty());
        assert!(!results.join(name).exists());
        assert!(roots
            .write_queue_dir
            .join("results-quarantine")
            .join(name)
            .exists());
        assert!(collect_write_acks(&roots).is_empty());
    }

    #[test]
    fn quarantaine_impossible_memoiree_sans_boucle() {
        use std::os::unix::ffi::OsStrExt as _;
        let (_dir, roots) = temp_roots();
        // Quarantaine impossible : le chemin est un fichier régulier.
        fs::create_dir_all(&roots.write_queue_dir).unwrap();
        fs::write(
            roots.write_queue_dir.join("results-quarantine"),
            "pas un dossier",
        )
        .unwrap();
        // Orphelin non supprimable par remove_file : un répertoire.
        let results = roots.write_queue_dir.join("results");
        fs::create_dir_all(&results).unwrap();
        let name = std::ffi::OsStr::from_bytes(b"orphelin-\xff.json");
        fs::create_dir_all(results.join(name)).unwrap();
        let mut collector = AckCollector::new();
        assert!(collector.collect(&roots, fixed_now()).is_empty());
        assert!(results.join(name).is_dir(), "orphelin déplacé à tort");
        // Échec mémorisé : passes suivantes silencieuses, sans boucle.
        assert!(collector.collect(&roots, fixed_now()).is_empty());
        assert!(collector.collect(&roots, fixed_now()).is_empty());
        assert!(results.join(name).is_dir());
    }

    #[test]
    fn accuse_symlink_refuse_sans_traverser() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "nouveau\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        let victim = roots.home.join("victime-ack.json");
        fs::write(
            &victim,
            serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "ok",
                "new_sha256": sha256_hex(b"nouveau\n"),
                "backup_name": "TOOLS.md.bak-20260115-103106",
            })
            .to_string(),
        )
        .unwrap();
        fs::write(&tools_path, "nouveau\n").unwrap();
        let results = roots.write_queue_dir.join("results");
        fs::create_dir_all(&results).unwrap();
        std::os::unix::fs::symlink(&victim, results.join(format!("{id}.json"))).unwrap();
        let deliveries = collect_write_acks(&roots);
        assert_eq!(deliveries.len(), 1);
        assert_eq!(
            deliveries[0].frame["status"], "error",
            "accusé symlink relayé à tort"
        );
        assert!(!deliveries[0].info_refresh);
    }

    #[test]
    fn accuse_fifo_refuse_sans_blocage() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "nouveau\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        let results = roots.write_queue_dir.join("results");
        fs::create_dir_all(&results).unwrap();
        let fifo = results.join(format!("{id}.json"));
        let c_path = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        // Si la lecture bloquait sur le FIFO, ce test ne terminerait pas.
        let deliveries = collect_write_acks(&roots);
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].frame["status"], "error");
        cleanup_ack_files(&deliveries[0].cleanup_paths);
        assert!(!fifo.exists());
    }

    #[test]
    fn content_symlink_refuse() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "nouveau\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        let content_path = roots.write_queue_dir.join(format!("{id}.content"));
        let victim = roots.home.join("victime-content");
        fs::write(&victim, "nouveau\n").unwrap();
        fs::remove_file(&content_path).unwrap();
        std::os::unix::fs::symlink(&victim, &content_path).unwrap();
        fs::write(&tools_path, "nouveau\n").unwrap();
        write_ack(
            &roots,
            &id,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": id,
                "status": "ok",
                "new_sha256": sha256_hex(b"nouveau\n"),
                "backup_name": "TOOLS.md.bak-20260115-103106",
            }),
        );
        let deliveries = collect_write_acks(&roots);
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].frame["status"], "error");
        assert!(!deliveries[0].info_refresh);
    }

    #[test]
    fn wake_fifo_depot_refuse_sans_blocage() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        fs::create_dir_all(&roots.write_queue_dir).unwrap();
        let fifo = roots.write_queue_dir.join("wake.jsonl");
        let c_path = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "nouveau\n", &base);
        let (resp, wrote) = handle_eve_file_write(&roots, &request, fixed_now());
        assert_eq!(resp["status"], "error");
        assert!(!wrote);
        assert!(!roots
            .write_queue_dir
            .join(format!("{}.content", request.id))
            .exists());
        assert_eq!(fs::read_to_string(&tools_path).unwrap(), "initial\n");
    }

    #[test]
    fn dossier_preexistant_resserre_0700() {
        use std::os::unix::fs::PermissionsExt as _;
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        fs::create_dir_all(&roots.write_queue_dir).unwrap();
        fs::set_permissions(&roots.write_queue_dir, fs::Permissions::from_mode(0o755)).unwrap();
        let base = sha256_hex(b"initial\n");
        deposit_pending(&roots, &req("tools", "nouveau\n", &base));
        let mode = fs::metadata(&roots.write_queue_dir)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700, "dossier préexistant non resserré");
    }

    #[test]
    fn wake_reemission_echec_backoff_empreinte() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        let request = req("tools", "nouveau\n", &base);
        let id = request.id.clone();
        deposit_pending(&roots, &request);
        // Wake devient impossible : wake.jsonl remplacé par un dossier.
        let wake_path = roots.write_queue_dir.join("wake.jsonl");
        fs::remove_file(&wake_path).unwrap();
        fs::create_dir_all(&wake_path).unwrap();
        let mut collector = AckCollector::new();
        let aged = chrono::Local::now() + chrono::Duration::seconds(120);
        assert!(collector.collect(&roots, aged).is_empty());
        // Wake réparé, mais empreinte meta inchangée : pas de retry.
        fs::remove_dir(&wake_path).unwrap();
        assert!(collector.collect(&roots, aged).is_empty());
        assert!(!wake_path.exists(), "ré-émission malgré le backoff");
        // Meta modifiée (mtime/taille) : retry autorisé, wake ré-émis.
        let meta_path = roots.write_queue_dir.join(format!("{id}.json"));
        let meta_text = fs::read_to_string(&meta_path).unwrap();
        fs::write(&meta_path, format!("{meta_text}\n")).unwrap();
        assert!(collector.collect(&roots, aged).is_empty());
        let wake = fs::read_to_string(&wake_path).unwrap();
        assert_eq!(wake.lines().filter(|l| !l.trim().is_empty()).count(), 1);
    }

    #[test]
    fn repair_candidats_non_affames_par_non_candidats() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        deposit_pending(&roots, &req("tools", "nouveau\n", &base));
        for i in 0..1100 {
            fs::write(
                roots.write_queue_dir.join(format!("divers-{i:04}.txt")),
                "x",
            )
            .unwrap();
        }
        let mut collector = AckCollector::new();
        let aged = chrono::Local::now() + chrono::Duration::seconds(120);
        assert!(collector.collect(&roots, aged).is_empty());
        let wake = fs::read_to_string(roots.write_queue_dir.join("wake.jsonl")).unwrap();
        assert_eq!(
            wake.lines().filter(|l| !l.trim().is_empty()).count(),
            2,
            "meta affamée par les non-candidats"
        );
    }

    #[test]
    fn depot_legacy_id_non_canonique_repli() {
        let (_dir, roots) = temp_roots();
        let tools_path = roots.config_path(ConfigKey::Tools);
        write_file(&tools_path, "initial\n");
        let base = sha256_hex(b"initial\n");
        // Dépôt legacy (ancien code) : noms et id en majuscules.
        let canonical = uuid::Uuid::new_v4().to_string();
        let legacy = canonical.to_uppercase();
        fs::create_dir_all(&roots.write_queue_dir).unwrap();
        fs::write(
            roots.write_queue_dir.join(format!("{legacy}.content")),
            "nouveau\n",
        )
        .unwrap();
        fs::write(
            roots.write_queue_dir.join(format!("{legacy}.json")),
            serde_json::json!({
                "schema": 1,
                "id": legacy,
                "path_key": "tools",
                "base_sha256": base,
                "content_sha256": sha256_hex(b"nouveau\n"),
                "content_file": format!("{legacy}.content"),
                "bytes": "nouveau\n".len(),
                "requested_at": "2026-01-15T10:31:05+01:00",
            })
            .to_string(),
        )
        .unwrap();
        fs::write(&tools_path, "nouveau\n").unwrap();
        write_ack(
            &roots,
            &legacy,
            &serde_json::json!({
                "schema": 1, "type": "eve_file_write_result", "id": legacy,
                "status": "ok",
                "new_sha256": sha256_hex(b"nouveau\n"),
                "backup_name": "TOOLS.md.bak-20260115-103106",
            }),
        );
        let deliveries = collect_write_acks(&roots);
        assert_eq!(deliveries.len(), 1, "dépôt legacy non retrouvé");
        assert_eq!(deliveries[0].frame["status"], "ok");
        assert_eq!(deliveries[0].frame["id"], legacy);
        cleanup_ack_files(&deliveries[0].cleanup_paths);
        assert!(!roots
            .write_queue_dir
            .join(format!("{legacy}.json"))
            .exists());
    }
}
