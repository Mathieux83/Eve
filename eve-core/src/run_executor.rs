//! Eve Run executor unique — backend shadow (étape 7, points 7.1/7.3 préparé).
//!
//! Core planifie (voies parallèles, mutex repo/`gh`, porte CPU 85 % sur
//! les commandes `heavy`, timeouts, rédaction des secrets, idempotence
//! par id, historique/résultats persistés) et dispatche vers le pont
//! session utilisateur (`session_bridge`, processus séparé en session
//! interactive, visible minimisé) via une file shadow dédiée
//! `<data_dir>/run-shadow/` — jamais la file prod v5
//! (`commands.jsonl`/`results\` de `C:\Users\Public\eve-chat`), jamais
//! fermée ni touchée ici. La bascule exclusive v5 -> Core (point 7.3)
//! est seulement préparée (script `scripts/run-bascule-prep.ps1`,
//! rollback rejoué en shadow) : elle n'est PAS appliquée, l'executor
//! prod reste v5 tant que Mathieux n'a pas donné le go.
//!
//! Scopes shadow : dashboard-pc `run:read`/`run:write`, agent-vm
//! `run:read`/`run:write` (soumission), iPhone `run:read` lecture seule
//! (vues rédigées), écriture refusée même si un scope fuit. Sans TLS,
//! soumission loopback uniquement (exécution de
//! code : plus strict que le panneau).
//!
//! Reprise après restart sans double exécution : les records sont
//! persistés en projection `run` ; une commande en file non dispatchée
//! est replanifiée, une commande dispatchée/en cours est adoptée si le
//! pont vit (heartbeat + marqueur), sinon marquée `interrupted` —
//! jamais ré-exécutée. Le pont, lui, refuse de ré-exécuter un id dont
//! le résultat existe déjà.
//!
//! Rédaction : la commande et la sortie ne sont exposées (API, WSS,
//! journal d'événements, logs) que rédigées. La commande brute ne vit
//! que dans le record persisté (data_dir ACL restreinte) et le fichier
//! de dispatch shadow, le temps de l'exécution ; elle est écrasée par
//! sa forme rédigée dès la fin. La sortie est rédigée par le pont avant
//! écriture du fichier résultat, et re-rédigée ici en défense.
use crate::auth::Principal;
use crate::protocol::{now_iso, ApiError};
use crate::store::Store;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{Read, Seek, SeekFrom};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const CHANNEL: &str = "run";
/// Porte CPU de lancement des commandes `heavy` (spec T15, comme v5).
pub const CPU_HEAVY_THRESHOLD: f64 = 85.0;
pub const DEFAULT_LANES: usize = 3;
pub const MAX_LANES: usize = 8;
/// Timeout dur par défaut et plafond, alignés sur l'executor v5 (600 s).
pub const DEFAULT_TIMEOUT_S: u64 = 600;
pub const MAX_TIMEOUT_S: u64 = 600;
const MAX_CMD_BYTES: usize = 32 * 1024;
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
const OUTPUT_CHUNK_BYTES: u64 = 16 * 1024;
const MAX_HISTORY: usize = 200;
/// Bornes champs exposes, communes submit Core / miroir v5 / vue API.
const MAX_CWD_BYTES: usize = 1024;
const MAX_LANE_CHARS: usize = 64;
const MAX_TAGS: usize = 8;
const MAX_TAG_CHARS: usize = 64;
/// Pont v5 lecture seule : queue .txt et fenetre delta plafonnees,
/// jamais de lecture entiere d'un fichier v5.
const V5_OUTPUT_TAIL_BYTES: u64 = 64 * 1024;
const V5_DELTA_MAX_BYTES: u64 = 512 * 1024;
/// Heartbeat pont frais si âge inférieur (le pont écrit chaque seconde).
const BRIDGE_FRESH: Duration = Duration::from_secs(3);
/// Pont absent en continu au-delà : une commande en cours est
/// `interrupted` (jamais ré-exécutée), une dispatchée non démarrée
/// annulable est finalisée `cancelled` si annulation demandée.
const BRIDGE_DEAD_GRACE: Duration = Duration::from_secs(15);

/// Événement à publier sur le canal `run` : (type, payload).
pub type RunEvent = (String, Value);

fn epoch_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Voies depuis `EVE_CORE_RUN_LANES` (défaut 3, borné 1..=8, comme v5).
pub fn lanes_from_env() -> usize {
    std::env::var("EVE_CORE_RUN_LANES")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_LANES)
        .clamp(1, MAX_LANES)
}

// ---------------------------------------------------------------------
// Rédaction des secrets (commande + sortie, avant journal/diffusion)
// ---------------------------------------------------------------------

const SECRET_KEYWORDS: &[&str] = &[
    "token",
    "secret",
    "password",
    "passwd",
    "passphrase",
    "pwd",
    "api_key",
    "apikey",
    "api-key",
    "authorization",
    "credential",
    "private_key",
    "access_key",
    "bearer",
];

/// Rédige les formes plausibles de secret : `clé=valeur` / `clé: valeur`
/// (clé contenant un mot-clé secret), `--flag valeur`, `Bearer valeur`,
/// préfixes connus (ghp_, github_pat_, sk-, xoxb-, AKIA, glpat-), JWT,
/// userinfo d'URL. Un hash git ou un sha256 nus restent lisibles.
/// Borné : ce n'est pas le rédacteur exhaustif de `eve-ssh.sh`, c'est la
/// barrière Core/pont avant diffusion ; ne jamais mettre un secret dans
/// une commande reste la règle.
pub fn redact(text: &str) -> String {
    let mut out = redact_url_userinfo(text);
    out = redact_known_prefixes(&out);
    out = redact_jwt(&out);
    redact_key_values(&out)
}

fn redact_url_userinfo(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find("://") {
        let after = &rest[pos + 3..];
        let authority_end = after
            .find(|c: char| c == '/' || c.is_whitespace() || c == '"' || c == '\'')
            .unwrap_or(after.len());
        let authority = &after[..authority_end];
        if let Some(at) = authority.rfind('@') {
            if authority[..at].contains(':') {
                out.push_str(&rest[..pos + 3]);
                out.push_str("<redacted>@");
                rest = &after[at + 1..];
                continue;
            }
        }
        out.push_str(&rest[..pos + 3]);
        rest = after;
    }
    out.push_str(rest);
    out
}

fn redact_known_prefixes(text: &str) -> String {
    const PREFIXES: &[&str] = &[
        "github_pat_",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "sk-ant-",
        "sk-",
        "xoxb-",
        "xoxp-",
        "glpat-",
        "AKIA",
    ];
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let mut best: Option<(usize, &str)> = None;
        for prefix in PREFIXES {
            if let Some(pos) = rest.find(prefix) {
                if best.is_none_or(|(b, _)| pos < b) {
                    best = Some((pos, prefix));
                }
            }
        }
        let Some((pos, prefix)) = best else {
            out.push_str(rest);
            return out;
        };
        let tail = &rest[pos + prefix.len()..];
        let token_len = tail
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            .map(|c| c.len_utf8())
            .sum::<usize>();
        if token_len < 8 {
            // Trop court pour un secret : laisser tel quel, avancer.
            out.push_str(&rest[..pos + prefix.len()]);
            rest = tail;
            continue;
        }
        out.push_str(&rest[..pos]);
        out.push_str("<redacted>");
        rest = &tail[token_len..];
    }
}

fn redact_jwt(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find("eyJ") {
        let tail = &rest[pos..];
        let token_len = tail
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            .map(|c| c.len_utf8())
            .sum::<usize>();
        let token = &tail[..token_len];
        if token.matches('.').count() == 2 && token_len >= 20 {
            out.push_str(&rest[..pos]);
            out.push_str("<redacted>");
            rest = &tail[token_len..];
        } else {
            out.push_str(&rest[..pos + 3]);
            rest = &tail[3..];
        }
    }
    out.push_str(rest);
    out
}

/// Passe clé/valeur sur les caractères : mot contenant un mot-clé
/// secret suivi de `=`/`:` (valeur quotée ou nue), flag `-Password
/// valeur`, `Bearer valeur`, `password is valeur`.
fn redact_key_values(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        // Mot : lettres/chiffres/_/-/., préfixé éventuellement de '-'.
        let start = i;
        while i < chars.len() && chars[i] == '-' && i - start < 2 {
            i += 1;
        }
        let word_start = i;
        while i < chars.len()
            && (chars[i].is_ascii_alphanumeric() || matches!(chars[i], '_' | '-' | '.'))
        {
            i += 1;
        }
        if i == word_start {
            if i >= chars.len() {
                out.extend(&chars[start..i]);
                break;
            }
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let word: String = chars[word_start..i].iter().collect();
        let lower = word.to_ascii_lowercase();
        let is_flag = start < word_start;
        let keyword = SECRET_KEYWORDS.iter().any(|k| lower.contains(k));
        if !keyword {
            out.extend(&chars[start..i]);
            continue;
        }
        // Chercher la valeur après le mot-clé.
        let mut j = i;
        let skip_spaces = |mut j: usize| {
            while j < chars.len() && (chars[j] == ' ' || chars[j] == '\t') {
                j += 1;
            }
            j
        };
        j = skip_spaces(j);
        let mut has_separator = false;
        if j < chars.len() && (chars[j] == '=' || chars[j] == ':') {
            has_separator = true;
            j += 1;
            j = skip_spaces(j);
        } else {
            // « password is valeur » / « password est valeur ».
            let rest: String = chars[j..]
                .iter()
                .take(4)
                .collect::<String>()
                .to_ascii_lowercase();
            if rest.starts_with("is ") || rest.starts_with("est ") {
                has_separator = true;
                j = skip_spaces(j + if rest.starts_with("is ") { 3 } else { 4 });
            }
        }
        let bare_value_ok = is_flag || lower == "bearer" || lower == "authorization";
        if !has_separator && !bare_value_ok {
            out.extend(&chars[start..i]);
            continue;
        }
        if j >= chars.len() {
            out.extend(&chars[start..i]);
            break;
        }
        // Valeur : quotée (contenu rédigé, quotes gardées) ou nue
        // jusqu'à blanc/;/|/&/, . Une valeur commençant par '-' est un
        // autre flag, pas un secret.
        if chars[j] == '-' && !has_separator {
            out.extend(&chars[start..i]);
            continue;
        }
        out.extend(&chars[start..j]);
        // « Authorization: Bearer <jeton> » : le schéma fait partie du
        // secret, consommer aussi le jeton qui suit.
        if lower == "authorization" {
            let scheme: String = chars[j..]
                .iter()
                .take_while(|c| c.is_ascii_alphabetic())
                .collect::<String>()
                .to_ascii_lowercase();
            if scheme == "bearer" || scheme == "basic" {
                j = skip_spaces(j + scheme.len());
            }
        }
        if j < chars.len() && (chars[j] == '"' || chars[j] == '\'') {
            let quote = chars[j];
            out.push(quote);
            out.push_str("<redacted>");
            j += 1;
            while j < chars.len() && chars[j] != quote {
                j += 1;
            }
            if j < chars.len() {
                out.push(quote);
                j += 1;
            }
        } else {
            let value_start = j;
            while j < chars.len()
                && !chars[j].is_whitespace()
                && !matches!(chars[j], ';' | '|' | '&' | ',' | ')' | ']' | '"' | '\'')
            {
                j += 1;
            }
            if j == value_start {
                out.extend(&chars[i..j]);
            } else {
                out.push_str("<redacted>");
            }
        }
        i = j;
    }
    out
}

// ---------------------------------------------------------------------
// Bornes + redaction des champs exposes (cwd/lane/tags/cmd miroir).
fn truncate_bytes(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

fn truncate_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// Borne avant redaction (travail borne), re-borne apres (la forme
/// redigee peut grandir, ex. token=a -> token=<redacted>).
fn exposed_bytes(text: &str, max: usize) -> String {
    truncate_bytes(&redact(&truncate_bytes(text, max)), max)
}

fn exposed_chars(text: &str, max: usize) -> String {
    truncate_chars(&redact(&truncate_chars(text, max)), max)
}

/// Label voie/tag expose : sans caracteres de controle, redige, borne.
fn clean_label(text: &str, max: usize) -> String {
    let cleaned: String = text.chars().filter(|c| !c.is_control()).collect();
    exposed_chars(cleaned.trim(), max)
}

/// Lecture queue bornee reelle : seek + take, jamais le fichier entier.
fn read_file_tail(path: &Path, max: u64) -> Option<(Vec<u8>, bool)> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(max);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    file.take(max).read_to_end(&mut buf).ok()?;
    Some((buf, start > 0))
}

fn read_capped_text(path: &Path, max: u64) -> Option<String> {
    read_file_tail(path, max).map(|(buf, _)| String::from_utf8_lossy(&buf).into_owned())
}

// Faits commande : heavy, gh, clés mutex git (miroir simplifié v5)
// ---------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct CommandFacts {
    pub heavy: bool,
    pub gh: bool,
    pub git_keys: Vec<String>,
}

/// Premier token exécutable de chaque segment (`;`, `|`, `&`, retours
/// ligne, accolades, hors quotes) : un mot dans une chaîne en argument
/// (`Write-Output 'git status'`) n'est jamais en tête.
fn segment_heads(cmd: &str) -> Vec<Vec<String>> {
    let mut segments = Vec::new();
    let mut segment = String::new();
    let mut quote: Option<char> = None;
    let mut chars = cmd.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                segment.push(c);
                if c == q {
                    if q == '\'' && chars.peek() == Some(&'\'') {
                        segment.push(chars.next().unwrap());
                    } else {
                        quote = None;
                    }
                }
            }
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    segment.push(c);
                }
                ';' | '|' | '&' | '\n' | '\r' | '{' | '}' => {
                    segments.push(std::mem::take(&mut segment));
                }
                _ => segment.push(c),
            },
        }
    }
    segments.push(segment);
    segments
        .iter()
        .map(|s| {
            s.split_whitespace()
                .map(|t| t.trim_matches(|c| c == '\'' || c == '"').to_string())
                .collect::<Vec<String>>()
        })
        .filter(|tokens| !tokens.is_empty())
        .collect()
}

fn exe_name(token: &str) -> String {
    let base = token.rsplit(['\\', '/']).next().unwrap_or(token);
    base.to_ascii_lowercase()
        .strip_suffix(".exe")
        .unwrap_or(base)
        .to_ascii_lowercase()
}

fn repo_key_from_path(path: &str) -> Option<(String, String)> {
    let normalized = path.trim().trim_end_matches(['\\', '/']).replace('\\', "/");
    if normalized.is_empty() {
        return None;
    }
    let base = normalized.rsplit('/').next().unwrap_or(&normalized);
    let base = base
        .strip_suffix(".git")
        .unwrap_or(base)
        .to_ascii_lowercase();
    if base.is_empty() {
        return None;
    }
    Some((normalized.to_ascii_lowercase(), base))
}

/// Faits d'une commande : `heavy` = tag explicite seul (comme v5, pas
/// d'heuristique) ; mutex git par tag `git:<repo>`, cible `git -C
/// <path>` ou `cwd` ; git sans cible ni tag = clé `global` (sérialise
/// contre tout git) ; `gh` en tête de segment = mutex gh global.
pub fn command_facts(cmd: &str, cwd: Option<&str>, tags: &[String]) -> CommandFacts {
    let heavy = tags.iter().any(|t| t.eq_ignore_ascii_case("heavy"));
    let heads = segment_heads(cmd);
    let mut gh = false;
    let mut git_targets: Vec<Option<String>> = Vec::new();
    for tokens in &heads {
        // `& 'C:\...\gh.exe' pr list` : le & a séparé, tête = chemin quoté.
        let first = tokens
            .iter()
            .find(|t| *t != "&")
            .map(|t| exe_name(t))
            .unwrap_or_default();
        if first == "gh" {
            gh = true;
        }
        if first == "git" {
            let mut target = None;
            let mut iter = tokens.iter();
            while let Some(t) = iter.next() {
                if t == "-C" {
                    target = iter.next().cloned();
                    break;
                }
            }
            git_targets.push(target);
        }
    }
    let tag_repo = tags.iter().find_map(|t| {
        let (prefix, repo) = t.split_once(':')?;
        if prefix.eq_ignore_ascii_case("git") && !repo.trim().is_empty() {
            Some(repo.trim().to_string())
        } else {
            None
        }
    });
    let mut git_keys: Vec<String> = Vec::new();
    let mut push = |key: String| {
        if !git_keys.contains(&key) {
            git_keys.push(key);
        }
    };
    if let Some(repo) = &tag_repo {
        if let Some((root, base)) = repo_key_from_path(repo) {
            push(format!("repo:{base}"));
            if repo.contains(['\\', '/']) {
                push(format!("path:{root}"));
            }
        }
    }
    if !git_targets.is_empty() {
        let mut paths: Vec<Option<String>> = git_targets;
        if cwd.is_some() {
            paths.push(cwd.map(|c| c.to_string()));
        }
        for path in paths {
            match path.as_deref().and_then(repo_key_from_path) {
                Some((root, base)) => {
                    push(format!("repo:{base}"));
                    push(format!("path:{root}"));
                }
                None if tag_repo.is_none() => push("global".to_string()),
                None => {}
            }
        }
    }
    CommandFacts {
        heavy,
        gh,
        git_keys,
    }
}

/// Conflit de clés git : intersection, ou `global` face à tout git.
pub fn git_keys_conflict(a: &[String], b: &[String]) -> bool {
    !a.is_empty()
        && !b.is_empty()
        && (a.iter().any(|k| k == "global" || b.contains(k)) || b.iter().any(|k| k == "global"))
}

// ---------------------------------------------------------------------
// Portes d'accès (scopes shadow, iPhone aucun)
// ---------------------------------------------------------------------

fn kind_gate(principal: &Principal, scope: &str) -> Result<(), ApiError> {
    if principal.kind == "iphone" {
        return Err(ApiError::forbidden_scope(scope).with_details(json!({
            "reason": "iphone_read_only", "client_kind": principal.kind,
            "required_scope": scope
        })));
    }
    if principal.kind != "dashboard-pc" && principal.kind != "agent-vm" {
        return Err(ApiError::forbidden_scope(scope).with_details(json!({
            "reason": "dashboard_agent_only_run", "client_kind": principal.kind
        })));
    }
    principal.require(scope)
}

/// Lecture run : dashboard/agent-vm/iphone `run:read` (vues rédigées
/// cmd/output, jamais la commande brute). Écriture : kind_gate ci-dessus,
/// iPhone refusé `iphone_read_only` même si `run:write` fuit.
pub fn read_gate(principal: &Principal) -> Result<(), ApiError> {
    if !matches!(
        principal.kind.as_str(),
        "dashboard-pc" | "agent-vm" | "iphone"
    ) {
        return Err(ApiError::forbidden_scope("run:read").with_details(json!({
            "reason": "dashboard_agent_iphone_only_run",
            "client_kind": principal.kind
        })));
    }
    principal.require("run:read")
}

/// Soumission/annulation : dashboard/agent-vm `run:write` ; sans TLS,
/// loopback uniquement (le texte de commande ne traverse pas le
/// tailnet en clair).
pub fn write_gate(principal: &Principal, peer: SocketAddr, tls: bool) -> Result<(), ApiError> {
    kind_gate(principal, "run:write")?;
    if !tls && !peer.ip().is_loopback() {
        return Err(ApiError::forbidden_scope("run:write").with_details(json!({
            "reason": "write_loopback_only_tls_pending", "peer": peer.ip().to_string()
        })));
    }
    Ok(())
}

// ---------------------------------------------------------------------
// Records et executor
// ---------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub id: String,
    /// Commande brute, interne uniquement (jamais exposée) ; écrasée
    /// par `cmd_redacted` à la fin de l'exécution.
    pub cmd: String,
    pub cmd_redacted: String,
    pub cwd: Option<String>,
    /// Affinité voie (label worker) : même label = ordre préservé.
    pub lane: Option<String>,
    pub tags: Vec<String>,
    pub heavy: bool,
    pub gh: bool,
    pub git_keys: Vec<String>,
    /// queued | running | finished | failed | cancelled | timeout | interrupted
    pub status: String,
    pub exit_code: Option<i32>,
    pub submitted_by: String,
    pub submitted_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    #[serde(default)]
    pub started_epoch: u64,
    pub timeout_s: u64,
    /// Sortie rédigée (plafonnée, queue gardée si tronquée).
    pub output: String,
    #[serde(default)]
    pub output_offset: u64,
    #[serde(default)]
    pub output_truncated: bool,
    pub deferred_reason: Option<String>,
    /// Dispatchée au pont (fichier déposé), pas encore démarrée.
    #[serde(default)]
    pub dispatched: bool,
    #[serde(default)]
    pub cancel_requested: bool,
}

impl RunRecord {
    pub fn is_final(&self) -> bool {
        matches!(
            self.status.as_str(),
            "finished" | "failed" | "cancelled" | "timeout" | "interrupted"
        )
    }
    /// Vue exposée API/WSS : jamais la commande brute.
    pub fn view(&self, detail: bool) -> Value {
        let output_tail: String = {
            let tail: Vec<char> = self.output.chars().rev().take(4096).collect();
            tail.into_iter().rev().collect()
        };
        let mut v = json!({
            "id": self.id,
            "cmd_redacted": truncate_bytes(&self.cmd_redacted, MAX_CMD_BYTES),
            "cwd": self.cwd.as_deref().map(|c| exposed_bytes(c, MAX_CWD_BYTES)),
            "lane": self.lane.as_deref().map(|l| clean_label(l, MAX_LANE_CHARS)),
            "tags": self.tags.iter().take(MAX_TAGS)
                .map(|t| clean_label(t, MAX_TAG_CHARS)).collect::<Vec<_>>(),
            "heavy": self.heavy,
            "gh": self.gh,
            "git_keys": self.git_keys,
            "status": self.status,
            "exit_code": self.exit_code,
            "submitted_by": self.submitted_by,
            "submitted_at": self.submitted_at,
            "started_at": self.started_at,
            "finished_at": self.finished_at,
            "timeout_s": self.timeout_s,
            "deferred_reason": self.deferred_reason,
            "dispatched": self.dispatched,
            "cancel_requested": self.cancel_requested,
            "output_tail": output_tail,
            "output_bytes": self.output.len(),
            "output_truncated": self.output_truncated,
            "shadow": true,
        });
        if detail {
            v["output"] = json!(self.output);
        }
        v
    }
}

/// Échantillonneur CPU système (porte heavy) : GetSystemTimes sous
/// Windows, /proc/stat sous Linux, inconnu ailleurs (fail-safe :
/// heavy différée, comme v5).
#[derive(Default)]
pub struct CpuSampler {
    prev: Option<(u64, u64)>, // idle, total
    last: Option<f64>,
    last_at: Option<Instant>,
}

impl CpuSampler {
    pub fn sample(&mut self) -> Option<f64> {
        if let Some(at) = self.last_at {
            if at.elapsed() < Duration::from_millis(500) {
                return self.last;
            }
        }
        self.last_at = Some(Instant::now());
        let Some((idle, total)) = cpu_times() else {
            self.last = None;
            return None;
        };
        if let Some((prev_idle, prev_total)) = self.prev {
            let d_total = total.saturating_sub(prev_total);
            let d_idle = idle.saturating_sub(prev_idle);
            if d_total > 0 && d_idle <= d_total {
                self.last = Some(((1.0 - d_idle as f64 / d_total as f64) * 1000.0).round() / 10.0);
            }
        }
        self.prev = Some((idle, total));
        self.last
    }
}

#[cfg(windows)]
fn cpu_times() -> Option<(u64, u64)> {
    // Échantillon partagé eve-system-times (audit Nice 9) ;
    // total = kernel + user (kernel inclut idle).
    eve_system_times::system_times().map(|(idle, kernel, user)| (idle, kernel + user))
}

#[cfg(unix)]
fn cpu_times() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/stat").ok()?;
    let line = text.lines().next()?;
    let fields: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|f| f.parse().ok())
        .collect();
    if fields.len() < 5 {
        return None;
    }
    let idle = fields[3] + fields[4]; // idle + iowait
    let total: u64 = fields.iter().sum();
    Some((idle, total))
}

#[cfg(not(any(windows, unix)))]
fn cpu_times() -> Option<(u64, u64)> {
    None
}

/// Ligne commands.jsonl v5 -> record miroir. Id borne (aucun acces
/// fichier hors results/), commande exposee redigee uniquement,
/// voie = label agent (send-command --lane), tags conserves.
fn parse_v5_command_line(line: &str) -> Option<RunRecord> {
    let raw: Value = serde_json::from_str(line.trim()).ok()?;
    let id = raw.get("id")?.as_str()?.trim().to_string();
    if id.is_empty()
        || id.len() > 64
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    let cmd = raw.get("cmd")?.as_str()?.trim().to_string();
    if cmd.is_empty() {
        return None;
    }
    // Memes bornes que submit Core, en troncature : la commande v5 a
    // deja tourne, le miroir borne l'exposition au lieu de la perdre.
    let lane = raw
        .get("lane")
        .and_then(|v| v.as_str())
        .map(|v| clean_label(v, MAX_LANE_CHARS))
        .filter(|v| !v.is_empty());
    let tags = raw
        .get("tags")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|t| t.as_str())
                .map(|t| clean_label(t, MAX_TAG_CHARS))
                .filter(|t| !t.is_empty())
                .take(MAX_TAGS)
                .collect()
        })
        .unwrap_or_default();
    let redacted = exposed_bytes(&cmd, MAX_CMD_BYTES);
    Some(RunRecord {
        id,
        cmd: redacted.clone(),
        cmd_redacted: redacted,
        cwd: raw
            .get("cwd")
            .and_then(|v| v.as_str())
            .map(|v| exposed_bytes(v.trim(), MAX_CWD_BYTES))
            .filter(|v| !v.is_empty()),
        lane,
        tags,
        heavy: raw.get("heavy").and_then(|v| v.as_bool()).unwrap_or(false),
        gh: false,
        git_keys: Vec::new(),
        status: "queued".into(),
        exit_code: None,
        submitted_by: "eve-run-v5".into(),
        submitted_at: raw
            .get("ts")
            .and_then(|v| v.as_str())
            .map(|v| truncate_chars(v.trim(), 64))
            .filter(|v| !v.is_empty())
            .unwrap_or_else(now_iso),
        started_at: None,
        finished_at: None,
        started_epoch: 0,
        timeout_s: 0,
        output: String::new(),
        output_offset: 0,
        output_truncated: false,
        deferred_reason: None,
        dispatched: false,
        cancel_requested: false,
    })
}

/// Statut miroir depuis results/ : .exit = termine, .claim = en cours,
/// sinon en file. Sortie relue bornee et redigee, meta pour les heures.
fn refresh_v5_record(record: &mut RunRecord, results: &Path) {
    if let Some((text, truncated)) = read_file_tail(
        &results.join(format!("{}.txt", record.id)),
        V5_OUTPUT_TAIL_BYTES,
    ) {
        record.output_truncated = truncated;
        record.output = truncate_bytes(
            &redact(&String::from_utf8_lossy(&text)),
            V5_OUTPUT_TAIL_BYTES as usize,
        );
    }
    if let Some(meta) = read_capped_text(&results.join(format!("{}.meta", record.id)), 16 * 1024) {
        if let Ok(meta) = serde_json::from_str::<Value>(&meta) {
            if record.started_at.is_none() {
                record.started_at = meta
                    .get("start_ts")
                    .and_then(|v| v.as_str())
                    .map(|v| truncate_chars(v.trim(), 64));
            }
            if record.finished_at.is_none() {
                record.finished_at = meta
                    .get("end_ts")
                    .and_then(|v| v.as_str())
                    .map(|v| truncate_chars(v.trim(), 64));
            }
        }
    }
    if let Some(exit) = read_capped_text(&results.join(format!("{}.exit", record.id)), 1024) {
        if let Ok(code) = exit.trim().parse::<i32>() {
            record.exit_code = Some(code);
            record.status = if code == 0 { "finished" } else { "failed" }.into();
            if record.finished_at.is_none() {
                record.finished_at = Some(now_iso());
            }
            if record.started_at.is_none() {
                record.started_at = record.finished_at.clone();
            }
            return;
        }
    }
    if results.join(format!("{}.claim", record.id)).exists() {
        record.status = "running".into();
        record.dispatched = true;
        if record.started_at.is_none() {
            record.started_at = Some(now_iso());
        }
    }
}

pub struct RunExecutor {
    dir: PathBuf,
    lanes: usize,
    records: Vec<RunRecord>,
    store: Arc<dyn Store>,
    cpu: CpuSampler,
    bridge_offline_since: Option<Instant>,
    /// Pont lecture seule vers la file Eve Run v5 (commands.jsonl +
    /// results/) : commandes agents deposees par send-command,
    /// republiees en push sur le canal run. Jamais d'ecriture v5 ici.
    v5_commands: Option<PathBuf>,
    v5_offset: u64,
    v5_records: Vec<RunRecord>,
}

impl RunExecutor {
    /// Charge la projection `run` et prépare la file shadow. La
    /// réconciliation reprise (adoption/interrupted) se fait au tick.
    pub fn new(dir: PathBuf, lanes: usize, store: Arc<dyn Store>) -> Self {
        for sub in ["dispatch", "results", "cancel", "running", "tmp"] {
            let _ = std::fs::create_dir_all(dir.join(sub));
        }
        let mut records: Vec<RunRecord> = store
            .load_projection("run")
            .and_then(|v| serde_json::from_value(v["records"].clone()).ok())
            .unwrap_or_default();
        // Dispatch déposé mais fichier disparu sans résultat (pont
        // mort avant pickup, nettoyage) : replanifiable, pas perdu.
        for record in records.iter_mut() {
            if record.status == "queued"
                && record.dispatched
                && !dir
                    .join("dispatch")
                    .join(format!("{}.json", record.id))
                    .exists()
                && !dir
                    .join("results")
                    .join(format!("{}.exit.json", record.id))
                    .exists()
                && !dir
                    .join("running")
                    .join(format!("{}.json", record.id))
                    .exists()
            {
                record.dispatched = false;
            }
        }
        Self {
            dir,
            lanes: lanes.clamp(1, MAX_LANES),
            records,
            store,
            cpu: CpuSampler::default(),
            bridge_offline_since: None,
            v5_commands: None,
            v5_offset: 0,
            v5_records: Vec::new(),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn persist(&self) {
        let value = json!({ "records": self.records, "shadow": true });
        if let Err(e) = self.store.save_projection("run", &value) {
            eprintln!("[eve-core run] projection run échouée : {e}");
        }
    }

    /// Pont en ligne : heartbeat `bridge.alive` frais (< 3 s).
    pub fn bridge_online(&self) -> bool {
        std::fs::metadata(self.dir.join("bridge.alive"))
            .and_then(|m| m.modified())
            .map(|t| t.elapsed().map(|age| age < BRIDGE_FRESH).unwrap_or(false))
            .unwrap_or(false)
    }

    pub fn bridge_pid(&self) -> Option<u32> {
        std::fs::read_to_string(self.dir.join("bridge.alive"))
            .ok()
            .and_then(|text| text.lines().next().and_then(|l| l.trim().parse().ok()))
    }

    fn find(&self, id: &str) -> Option<&RunRecord> {
        self.records
            .iter()
            .chain(self.v5_records.iter())
            .find(|r| r.id == id)
    }

    /// Branche le pont v5 : amorce depuis la queue de commands.jsonl
    /// (50 dernieres, lecture bornee), puis le tick suit les ajouts et
    /// les transitions claim/exit, publiees en push run.*.
    pub fn set_v5_commands_path(&mut self, path: PathBuf) {
        self.v5_commands = Some(path.clone());
        let Ok(mut file) = std::fs::File::open(&path) else {
            self.v5_offset = 0;
            return;
        };
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        let start = len.saturating_sub(V5_DELTA_MAX_BYTES);
        if file.seek(SeekFrom::Start(start)).is_err() {
            return;
        }
        let mut buf = Vec::new();
        if file.take(V5_DELTA_MAX_BYTES).read_to_end(&mut buf).is_err() {
            return;
        }
        self.v5_offset = len;
        let text = String::from_utf8_lossy(&buf);
        // Amorce au milieu d'une ligne : fragment ignore, pas parse.
        let body: &str = if start > 0 {
            text.split_once('\n').map(|(_, rest)| rest).unwrap_or("")
        } else {
            &text
        };
        let mut seeded: Vec<RunRecord> = body.lines().filter_map(parse_v5_command_line).collect();
        let excess = seeded.len().saturating_sub(50);
        seeded.drain(..excess);
        if let Some(results) = path.parent().map(|d| d.join("results")) {
            for record in seeded.iter_mut() {
                refresh_v5_record(record, &results);
            }
        }
        self.v5_records = seeded;
    }

    fn poll_v5(&mut self) -> Vec<RunEvent> {
        let mut events = Vec::new();
        let Some(path) = self.v5_commands.clone() else {
            return events;
        };
        let results = path.parent().map(|d| d.join("results")).unwrap_or_default();
        if let Ok(mut file) = std::fs::File::open(&path) {
            let len = file.metadata().map(|m| m.len()).unwrap_or(0);
            if len < self.v5_offset {
                self.v5_offset = 0;
            }
            if len > self.v5_offset && file.seek(SeekFrom::Start(self.v5_offset)).is_ok() {
                // Delta plafonne par tick : jamais le fichier entier.
                let window = (len - self.v5_offset).min(V5_DELTA_MAX_BYTES);
                let mut buf = Vec::new();
                if file.take(window).read_to_end(&mut buf).is_ok() {
                    // Lignes completes seulement : une ligne en cours
                    // d'ecriture est relue au tick suivant. Une ligne
                    // plus longue que la fenetre est ignoree par
                    // morceaux (jamais chargee entiere, pas de blocage).
                    let consumed = match buf.iter().rposition(|b| *b == b'\n') {
                        Some(i) => i + 1,
                        None if buf.len() as u64 >= V5_DELTA_MAX_BYTES => buf.len(),
                        None => 0,
                    };
                    self.v5_offset += consumed as u64;
                    let text = String::from_utf8_lossy(&buf[..consumed]).to_string();
                    for line in text.lines() {
                        let Some(mut record) = parse_v5_command_line(line) else {
                            continue;
                        };
                        if self.find(&record.id).is_some() {
                            continue;
                        }
                        refresh_v5_record(&mut record, &results);
                        let typ = if record.is_final() {
                            "run.finished"
                        } else if record.status == "running" {
                            "run.started"
                        } else {
                            "run.queued"
                        };
                        events.push((
                            typ.to_string(),
                            json!({ "run": record.view(false), "shadow": true }),
                        ));
                        self.v5_records.push(record);
                    }
                }
            }
        }
        for index in 0..self.v5_records.len() {
            if self.v5_records[index].is_final() {
                continue;
            }
            let before = self.v5_records[index].status.clone();
            refresh_v5_record(&mut self.v5_records[index], &results);
            if self.v5_records[index].status != before {
                let typ = if self.v5_records[index].is_final() {
                    "run.finished"
                } else {
                    "run.started"
                };
                events.push((
                    typ.to_string(),
                    json!({ "run": self.v5_records[index].view(false), "shadow": true }),
                ));
            }
        }
        while self.v5_records.len() > MAX_HISTORY {
            match self.v5_records.iter().position(|r| r.is_final()) {
                Some(index) => {
                    self.v5_records.remove(index);
                }
                None => break,
            }
        }
        events
    }

    /// Soumission idempotente : même id + même commande = replay du
    /// record existant, aucune ré-exécution ; même id + commande
    /// différente = conflit typé.
    pub fn submit(
        &mut self,
        principal: &Principal,
        peer: SocketAddr,
        tls: bool,
        payload: &Value,
        command_id: &str,
    ) -> Result<(Value, Vec<RunEvent>), ApiError> {
        write_gate(principal, peer, tls)?;
        let cmd = payload
            .get("cmd")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ApiError::new("validation_failed", "cmd requis (texte PowerShell)"))?;
        if cmd.len() > MAX_CMD_BYTES {
            return Err(ApiError::new(
                "content_too_large",
                "Commande supérieure à 32 Kio",
            ));
        }
        let cwd = payload
            .get("cwd")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if cwd.as_ref().is_some_and(|c| c.len() > MAX_CWD_BYTES) {
            return Err(ApiError::new("validation_failed", "cwd trop long"));
        }
        let lane = payload
            .get("lane")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if lane.as_ref().is_some_and(|l| {
            l.chars().count() > MAX_LANE_CHARS || l.chars().any(|c| c.is_control())
        }) {
            return Err(ApiError::new(
                "validation_failed",
                "lane invalide (64 caractères max, sans contrôle)",
            ));
        }
        let tags: Vec<String> = payload
            .get("tags")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        if tags.len() > MAX_TAGS || tags.iter().any(|t| t.chars().count() > MAX_TAG_CHARS) {
            return Err(ApiError::new(
                "validation_failed",
                "tags invalides (8 max, 64 caractères chacun)",
            ));
        }
        let timeout_s = payload
            .get("timeout_s")
            .and_then(|v| v.as_u64())
            .unwrap_or(DEFAULT_TIMEOUT_S)
            .clamp(1, MAX_TIMEOUT_S);
        let id = if command_id.trim().is_empty() {
            crate::protocol::new_ulid()
        } else {
            command_id.trim().to_string()
        };
        if id.len() > 128
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            return Err(ApiError::new(
                "validation_failed",
                "id invalide (alphanumérique, -, _, . ; 128 max)",
            ));
        }
        if let Some(existing) = self.find(&id) {
            if existing.cmd_redacted != redact(&cmd) && !existing.is_final() {
                return Err(ApiError::new(
                    "conflict",
                    "Id déjà utilisé pour une autre commande en cours",
                )
                .with_details(json!({ "id": id, "status": existing.status })));
            }
            let mut view = existing.view(true);
            view["replayed"] = json!(true);
            return Ok((
                json!({ "ok": true, "run": view, "shadow": true }),
                Vec::new(),
            ));
        }
        let facts = command_facts(&cmd, cwd.as_deref(), &tags);
        let record = RunRecord {
            id: id.clone(),
            cmd_redacted: redact(&cmd),
            cmd,
            cwd,
            lane,
            tags,
            heavy: facts.heavy,
            gh: facts.gh,
            git_keys: facts.git_keys,
            status: "queued".into(),
            exit_code: None,
            submitted_by: principal.client_id.clone(),
            submitted_at: now_iso(),
            started_at: None,
            finished_at: None,
            started_epoch: 0,
            timeout_s,
            output: String::new(),
            output_offset: 0,
            output_truncated: false,
            deferred_reason: None,
            dispatched: false,
            cancel_requested: false,
        };
        let view = record.view(true);
        self.records.push(record);
        self.trim_history();
        self.persist();
        let events = vec![(
            "run.queued".to_string(),
            json!({ "run": self.find(&id).unwrap().view(false), "shadow": true }),
        )];
        Ok((
            json!({ "ok": true, "run": view, "replayed": false, "shadow": true }),
            events,
        ))
    }

    /// Annulation : en file non dispatchée = immédiate ; dispatchée/en
    /// cours = drapeau lu par le pont (kill d'arbre) ; déjà finale =
    /// replay honnête du statut.
    pub fn cancel(
        &mut self,
        principal: &Principal,
        peer: SocketAddr,
        tls: bool,
        payload: &Value,
    ) -> Result<(Value, Vec<RunEvent>), ApiError> {
        write_gate(principal, peer, tls)?;
        let id = payload
            .get("id")
            .or_else(|| payload.get("run_id"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if self.v5_records.iter().any(|r| r.id == id) {
            return Err(ApiError::new(
                "validation_failed",
                "Commande Eve Run v5 en lecture seule (miroir Core) : annulation via l'executor v5",
            ));
        }
        let Some(index) = self.records.iter().position(|r| r.id == id) else {
            return Err(ApiError::new("not_found", "Run inconnu").with_details(json!({ "id": id })));
        };
        if self.records[index].is_final() {
            let view = self.records[index].view(true);
            return Ok((
                json!({ "ok": true, "run": view, "replayed": true, "shadow": true }),
                Vec::new(),
            ));
        }
        self.records[index].cancel_requested = true;
        let mut events = Vec::new();
        if self.records[index].status == "queued" && !self.records[index].dispatched {
            self.finalize(index, "cancelled", Some(130));
            events.push((
                "run.cancelled".to_string(),
                json!({ "run": self.records[index].view(false), "shadow": true }),
            ));
        } else {
            let flag = self.dir.join("cancel").join(&id);
            if let Err(e) = std::fs::write(&flag, now_iso()) {
                eprintln!("[eve-core run] drapeau annulation {id} échoué : {e}");
            }
        }
        self.persist();
        let view = self.records[index].view(true);
        Ok((json!({ "ok": true, "run": view, "shadow": true }), events))
    }

    pub fn get(&self, principal: &Principal, id: &str) -> Result<Value, ApiError> {
        read_gate(principal)?;
        self.find(id)
            .map(|r| json!({ "ok": true, "run": r.view(true), "shadow": true }))
            .ok_or_else(|| {
                ApiError::new("not_found", "Run inconnu").with_details(json!({ "id": id }))
            })
    }

    pub fn list(
        &self,
        principal: &Principal,
        status: &str,
        limit: usize,
    ) -> Result<Value, ApiError> {
        read_gate(principal)?;
        let mut all: Vec<&RunRecord> = self.records.iter().chain(self.v5_records.iter()).collect();
        all.sort_by(|a, b| b.submitted_at.cmp(&a.submitted_at));
        let runs: Vec<Value> = all
            .iter()
            .filter(|r| status.is_empty() || r.status == status)
            .take(limit.clamp(1, 200))
            .map(|r| r.view(false))
            .collect();
        Ok(json!({
            "ok": true, "runs": runs, "lanes": self.lanes,
            "bridge_online": self.bridge_online(), "bridge_pid": self.bridge_pid(),
            "executor": "core-shadow", "v5_executor": "prod-intacte", "shadow": true,
        }))
    }

    /// Sortie rédigée paginée (offset/limit en caractères).
    pub fn output(
        &self,
        principal: &Principal,
        id: &str,
        offset: usize,
        limit: usize,
    ) -> Result<Value, ApiError> {
        read_gate(principal)?;
        let record = self.find(id).ok_or_else(|| {
            ApiError::new("not_found", "Run inconnu").with_details(json!({ "id": id }))
        })?;
        let chars: Vec<char> = record.output.chars().collect();
        let start = offset.min(chars.len());
        let end = (start + limit.clamp(1, 65536)).min(chars.len());
        let chunk: String = chars[start..end].iter().collect();
        Ok(json!({
            "ok": true, "id": id, "status": record.status,
            "offset": start, "next_offset": end, "total_chars": chars.len(),
            "output": chunk, "output_truncated": record.output_truncated,
            "shadow": true,
        }))
    }

    pub fn snapshot(&self) -> Value {
        let mut all: Vec<&RunRecord> = self.records.iter().chain(self.v5_records.iter()).collect();
        all.sort_by(|a, b| b.submitted_at.cmp(&a.submitted_at));
        json!({
            "runs": all.iter().take(50).map(|r| r.view(false)).collect::<Vec<_>>(),
            "v5_bridge": self.v5_commands.is_some(),
            "lanes": self.lanes,
            "bridge_online": self.bridge_online(),
            "bridge_pid": self.bridge_pid(),
            "executor": "core-shadow",
            "v5_executor": "prod-intacte",
            "shadow": true,
        })
    }

    pub fn health(&self) -> Value {
        let count = |status: &str| {
            self.records
                .iter()
                .chain(self.v5_records.iter())
                .filter(|r| r.status == status)
                .count()
        };
        json!({
            "bridge_online": self.bridge_online(),
            "bridge_pid": self.bridge_pid(),
            "lanes": self.lanes,
            "queued": count("queued"),
            "running": count("running"),
            "history_total": self.records.len() + self.v5_records.len(),
            "v5_bridge": self.v5_commands.is_some(),
            "executor": "core-shadow",
            "v5_executor": "prod-intacte",
            "bascule": "preparee_non_appliquee",
            "shadow": true,
        })
    }

    fn trim_history(&mut self) {
        while self.records.len() > MAX_HISTORY {
            match self.records.iter().position(|r| r.is_final()) {
                Some(index) => {
                    self.records.remove(index);
                }
                None => break,
            }
        }
    }

    fn finalize(&mut self, index: usize, status: &str, exit_code: Option<i32>) {
        let record = &mut self.records[index];
        record.status = status.to_string();
        record.exit_code = exit_code;
        record.finished_at = Some(now_iso());
        record.deferred_reason = None;
        // La commande brute ne survit pas à l'exécution.
        record.cmd = record.cmd_redacted.clone();
    }

    /// Tick planificateur (appelé ~5x/s par le transport) : adoption
    /// des résultats du pont, flux de sortie, dispatch éligible.
    pub fn tick(&mut self) -> Vec<RunEvent> {
        let cpu = self.cpu.sample();
        self.tick_with_cpu(cpu)
    }

    /// Variante CPU injecté (tests déterministes de la porte 85 %).
    pub fn tick_with_cpu(&mut self, cpu_pct: Option<f64>) -> Vec<RunEvent> {
        // 0. Pont v5 : commandes agents en direct, push run.*.
        let mut events = self.poll_v5();
        let mut changed = false;
        let bridge_online = self.bridge_online();
        if bridge_online {
            self.bridge_offline_since = None;
        } else if self.bridge_offline_since.is_none() {
            self.bridge_offline_since = Some(Instant::now());
        }
        let bridge_dead = self
            .bridge_offline_since
            .is_some_and(|since| since.elapsed() > BRIDGE_DEAD_GRACE);

        // 1. Résultats et démarrages rapportés par le pont.
        for index in 0..self.records.len() {
            if self.records[index].is_final() {
                continue;
            }
            let id = self.records[index].id.clone();
            // Sortie incrémentale d'abord (même si finale ensuite).
            if self.read_output(index, &mut events) {
                changed = true;
            }
            let exit_path = self.dir.join("results").join(format!("{id}.exit.json"));
            if let Ok(text) = std::fs::read_to_string(&exit_path) {
                if let Ok(exit) = serde_json::from_str::<Value>(&text) {
                    // Dernière lecture de sortie avant finalisation.
                    self.read_output(index, &mut events);
                    let status = exit["status"].as_str().unwrap_or("failed").to_string();
                    let exit_code = exit["exit_code"].as_i64().map(|c| c as i32);
                    if self.records[index].started_at.is_none() {
                        self.records[index].started_at =
                            exit["started_at"].as_str().map(|s| s.to_string());
                    }
                    self.finalize(index, &status, exit_code);
                    changed = true;
                    let typ = if status == "cancelled" {
                        "run.cancelled"
                    } else {
                        "run.finished"
                    };
                    events.push((
                        typ.to_string(),
                        json!({ "run": self.records[index].view(false), "shadow": true }),
                    ));
                    continue;
                }
            }
            // Démarrage : marqueur du pont.
            if self.records[index].status == "queued" && self.records[index].dispatched {
                let marker = self.dir.join("running").join(format!("{id}.json"));
                if let Ok(text) = std::fs::read_to_string(&marker) {
                    let started = serde_json::from_str::<Value>(&text)
                        .ok()
                        .and_then(|v| v["started_at"].as_str().map(|s| s.to_string()));
                    self.records[index].status = "running".into();
                    self.records[index].started_at = Some(started.unwrap_or_else(now_iso));
                    self.records[index].started_epoch = epoch_s();
                    self.records[index].deferred_reason = None;
                    changed = true;
                    events.push((
                        "run.started".to_string(),
                        json!({ "run": self.records[index].view(false), "shadow": true }),
                    ));
                }
            }
            // Annulation d'une dispatchée jamais démarrée, pont mort :
            // retirer le dispatch et finaliser (le pont, à son retour,
            // voit le drapeau sans dispatch et ne lance rien).
            if self.records[index].cancel_requested
                && self.records[index].status == "queued"
                && bridge_dead
            {
                let _ = std::fs::remove_file(self.dir.join("dispatch").join(format!("{id}.json")));
                self.finalize(index, "cancelled", Some(130));
                changed = true;
                events.push((
                    "run.cancelled".to_string(),
                    json!({ "run": self.records[index].view(false), "shadow": true }),
                ));
                continue;
            }
            // En cours mais pont mort durablement : interrupted, jamais
            // ré-exécutée (le fils PowerShell a pu survivre en orphelin).
            if self.records[index].status == "running" && bridge_dead {
                self.finalize(index, "interrupted", None);
                changed = true;
                events.push((
                    "run.finished".to_string(),
                    json!({ "run": self.records[index].view(false), "shadow": true }),
                ));
                continue;
            }
            // Watchdog : le pont impose le timeout ; s'il ne rapporte
            // rien bien au-delà, demander l'annulation.
            if self.records[index].status == "running"
                && self.records[index].started_epoch > 0
                && epoch_s()
                    > self.records[index].started_epoch + self.records[index].timeout_s + 30
                && !self.records[index].cancel_requested
            {
                self.records[index].cancel_requested = true;
                let _ = std::fs::write(self.dir.join("cancel").join(&id), now_iso());
                changed = true;
            }
        }

        // 2. Dispatch des éligibles (FIFO, voies, mutex, CPU, pont).
        let mut occupied: Vec<usize> = self
            .records
            .iter()
            .enumerate()
            .filter(|(_, r)| r.status == "running" || (r.status == "queued" && r.dispatched))
            .map(|(i, _)| i)
            .collect();
        for index in 0..self.records.len() {
            if self.records[index].status != "queued" || self.records[index].dispatched {
                continue;
            }
            let reason = self.defer_reason(index, &occupied, cpu_pct, bridge_online);
            match reason {
                None => {
                    if self.dispatch(index) {
                        occupied.push(index);
                        changed = true;
                        if self.records[index].deferred_reason.take().is_some() {
                            // Raison effacée silencieusement : run.started suivra.
                        }
                    }
                }
                Some(reason) => {
                    if self.records[index].deferred_reason.as_deref() != Some(&reason) {
                        self.records[index].deferred_reason = Some(reason.clone());
                        changed = true;
                        events.push((
                            "run.deferred".to_string(),
                            json!({
                                "run": self.records[index].view(false),
                                "reason": reason, "shadow": true,
                            }),
                        ));
                    }
                }
            }
        }
        if changed {
            self.trim_history();
            self.persist();
        }
        events
    }

    fn defer_reason(
        &self,
        index: usize,
        occupied: &[usize],
        cpu_pct: Option<f64>,
        bridge_online: bool,
    ) -> Option<String> {
        let record = &self.records[index];
        if !bridge_online {
            return Some("bridge_offline".to_string());
        }
        if record.heavy {
            match cpu_pct {
                None => return Some("cpu_inconnu_heavy_differee".to_string()),
                Some(pct) if pct >= CPU_HEAVY_THRESHOLD => {
                    return Some(format!("cpu_{pct:.0}_heavy_differee"));
                }
                _ => {}
            }
        }
        for &other in occupied {
            let running = &self.records[other];
            if record.lane.is_some() && record.lane == running.lane {
                return Some(format!(
                    "voie_{}_occupee",
                    record.lane.as_deref().unwrap_or("")
                ));
            }
            if git_keys_conflict(&record.git_keys, &running.git_keys) {
                return Some(format!("mutex_git_{}", record.git_keys.join(",")));
            }
            if record.gh && running.gh {
                return Some("mutex_gh".to_string());
            }
        }
        if occupied.len() >= self.lanes {
            return Some("voies_pleines".to_string());
        }
        None
    }

    fn dispatch(&mut self, index: usize) -> bool {
        let record = &self.records[index];
        let payload = json!({
            "id": record.id,
            "cmd": record.cmd,
            "cwd": record.cwd,
            "timeout_s": record.timeout_s,
            "submitted_at": record.submitted_at,
            "submitted_by": record.submitted_by,
        });
        let tmp = self
            .dir
            .join("dispatch")
            .join(format!("{}.json.tmp", record.id));
        let dst = self
            .dir
            .join("dispatch")
            .join(format!("{}.json", record.id));
        let written =
            std::fs::write(&tmp, payload.to_string()).and_then(|_| std::fs::rename(&tmp, &dst));
        match written {
            Ok(()) => {
                self.records[index].dispatched = true;
                true
            }
            Err(e) => {
                eprintln!(
                    "[eve-core run] dispatch {} échoué : {e}",
                    self.records[index].id
                );
                false
            }
        }
    }

    /// Lit la sortie nouvelle du fichier résultat (déjà rédigée par le
    /// pont, re-rédigée ici), plafonnée, événement `run.output`.
    fn read_output(&mut self, index: usize, events: &mut Vec<RunEvent>) -> bool {
        let id = self.records[index].id.clone();
        let path = self.dir.join("results").join(format!("{id}.txt"));
        let Ok(mut file) = std::fs::File::open(&path) else {
            return false;
        };
        let offset = self.records[index].output_offset;
        if file.seek(SeekFrom::Start(offset)).is_err() {
            return false;
        }
        let mut buf = vec![0u8; OUTPUT_CHUNK_BYTES as usize];
        let Ok(n) = file.read(&mut buf) else {
            return false;
        };
        if n == 0 {
            return false;
        }
        buf.truncate(n);
        let chunk = redact(&String::from_utf8_lossy(&buf));
        self.records[index].output_offset = offset + n as u64;
        self.records[index].output.push_str(&chunk);
        if self.records[index].output.len() > MAX_OUTPUT_BYTES {
            let excess = self.records[index].output.len() - MAX_OUTPUT_BYTES;
            let mut cut = excess;
            while cut < self.records[index].output.len()
                && !self.records[index].output.is_char_boundary(cut)
            {
                cut += 1;
            }
            self.records[index].output.drain(..cut);
            self.records[index].output_truncated = true;
        }
        events.push((
            "run.output".to_string(),
            json!({
                "id": id, "chunk": chunk,
                "offset": self.records[index].output_offset, "shadow": true,
            }),
        ));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::MemoryStore;

    fn principal(kind: &str, scopes: &[&str]) -> Principal {
        Principal {
            client_id: kind.into(),
            kind: kind.into(),
            scopes: scopes.iter().map(|s| s.to_string()).collect(),
        }
    }
    fn peer() -> SocketAddr {
        "127.0.0.1:40000".parse().unwrap()
    }
    fn executor() -> (RunExecutor, PathBuf) {
        static FIXTURE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "eve-core-run-{}-{}-{}",
            std::process::id(),
            FIXTURE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let store = Arc::new(MemoryStore::default());
        (RunExecutor::new(dir.clone(), 3, store), dir)
    }
    fn bridge_alive(dir: &Path) {
        std::fs::write(dir.join("bridge.alive"), "4242\n").unwrap();
    }

    #[test]
    fn redaction_formes_plausibles() {
        assert_eq!(
            redact("echo token=abc123secret fin"),
            "echo token=<redacted> fin"
        );
        assert_eq!(
            redact("$env:MY_TOKEN = \"s3cr3t-value\""),
            "$env:MY_TOKEN = \"<redacted>\""
        );
        assert_eq!(
            redact("curl -H \"Authorization: Bearer abc.def.ghi\""),
            "curl -H \"Authorization: <redacted>\""
        );
        assert_eq!(
            redact(&format!("gh auth token ghp_{}", "a".repeat(20))),
            "gh auth token <redacted>"
        );
        assert_eq!(
            redact("https://user:pass123@example.com/x"),
            "https://<redacted>@example.com/x"
        );
        assert_eq!(
            redact("password is hunter2 ok"),
            "password is <redacted> ok"
        );
        assert_eq!(
            redact("powershell -Password MonSecret1 -File x.ps1"),
            "powershell -Password <redacted> -File x.ps1"
        );
        // Lisibles : hash git, mot token sans valeur, sortie normale.
        assert_eq!(
            redact("commit e85a4d4 token expired"),
            "commit e85a4d4 token expired"
        );
        assert_eq!(redact("bonjour café"), "bonjour café");
    }

    #[test]
    fn faits_mutex_git_gh_heavy() {
        let f = command_facts("git -C C:\\DEV\\Eve status", None, &[]);
        assert!(f.git_keys.contains(&"repo:eve".to_string()), "{f:?}");
        assert!(!f.gh && !f.heavy);
        let tagged = command_facts("Write-Output x", None, &["git:Eve".into(), "heavy".into()]);
        assert!(tagged.heavy);
        assert!(git_keys_conflict(&f.git_keys, &tagged.git_keys));
        let gh = command_facts("gh pr list; Write-Output 'git status'", None, &[]);
        assert!(gh.gh);
        assert!(gh.git_keys.is_empty(), "git en chaîne = pas de mutex");
        let global = command_facts("git status", None, &[]);
        assert_eq!(global.git_keys, vec!["global".to_string()]);
        assert!(git_keys_conflict(&global.git_keys, &f.git_keys));
        let plain = command_facts("Write-Output bonjour", Some("C:\\DEV\\Eve"), &[]);
        assert!(plain.git_keys.is_empty() && !plain.gh);
    }

    #[test]
    fn portes_scopes_iphone_tls() {
        let dash = principal("dashboard-pc", &["run:read", "run:write"]);
        let vm = principal("agent-vm", &["run:read", "run:write"]);
        let iphone = principal("iphone", &["run:read", "run:write"]);
        let none = principal("dashboard-pc", &[]);
        assert!(write_gate(&dash, peer(), true).is_ok());
        assert!(write_gate(&vm, peer(), true).is_ok());
        assert_eq!(
            write_gate(&iphone, peer(), true).unwrap_err().details["reason"],
            "iphone_read_only"
        );
        // Lecture run iPhone : vues redigees seulement, scope run:read requis.
        assert!(read_gate(&iphone).is_ok());
        let iphone_sans_scope = principal("iphone", &[]);
        assert_eq!(
            read_gate(&iphone_sans_scope).unwrap_err().code,
            "forbidden_scope"
        );
        assert_eq!(read_gate(&none).unwrap_err().code, "forbidden_scope");
        let tailnet: SocketAddr = std::net::SocketAddr::from(([100, 100, 1, 1], 40000));
        assert_eq!(
            write_gate(&vm, tailnet, false).unwrap_err().details["reason"],
            "write_loopback_only_tls_pending"
        );
        assert!(write_gate(&vm, tailnet, true).is_ok());
    }

    #[test]
    fn soumission_idempotente_et_conflit() {
        let (mut exec, dir) = executor();
        let dash = principal("dashboard-pc", &["run:read", "run:write"]);
        let payload = json!({ "cmd": "Write-Output bonjour token=abc123" });
        let (body, events) = exec.submit(&dash, peer(), true, &payload, "run-1").unwrap();
        assert_eq!(body["run"]["status"], "queued");
        assert_eq!(
            body["run"]["cmd_redacted"],
            "Write-Output bonjour token=<redacted>"
        );
        assert_eq!(events[0].0, "run.queued");
        let (replay, events) = exec.submit(&dash, peer(), true, &payload, "run-1").unwrap();
        assert_eq!(replay["run"]["replayed"], true);
        assert!(events.is_empty());
        assert_eq!(exec.records.len(), 1);
        let conflict = exec.submit(
            &dash,
            peer(),
            true,
            &json!({ "cmd": "Write-Output autre" }),
            "run-1",
        );
        assert_eq!(conflict.unwrap_err().code, "conflict");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dispatch_voies_mutex_cpu_pont() {
        let (mut exec, dir) = executor();
        let dash = principal("dashboard-pc", &["run:read", "run:write"]);
        // Pont hors ligne : différée typée, aucun dispatch.
        exec.submit(&dash, peer(), true, &json!({ "cmd": "echo a" }), "r-a")
            .unwrap();
        let events = exec.tick_with_cpu(Some(10.0));
        assert!(events
            .iter()
            .any(|(t, p)| t == "run.deferred" && p["reason"] == "bridge_offline"));
        assert!(!dir.join("dispatch/r-a.json").exists());

        bridge_alive(&dir);
        // Deux git même repo + une libre + une heavy CPU 90 %.
        exec.submit(
            &dash,
            peer(),
            true,
            &json!({ "cmd": "git status", "cwd": "C:\\DEV\\Eve" }),
            "r-git1",
        )
        .unwrap();
        exec.submit(
            &dash,
            peer(),
            true,
            &json!({ "cmd": "git log", "cwd": "C:\\DEV\\Eve" }),
            "r-git2",
        )
        .unwrap();
        exec.submit(
            &dash,
            peer(),
            true,
            &json!({ "cmd": "echo lourd", "tags": ["heavy"] }),
            "r-heavy",
        )
        .unwrap();
        exec.tick_with_cpu(Some(90.0));
        assert!(dir.join("dispatch/r-a.json").exists(), "libre dispatchée");
        assert!(
            dir.join("dispatch/r-git1.json").exists(),
            "premier git dispatché"
        );
        assert!(!dir.join("dispatch/r-git2.json").exists(), "mutex git");
        assert!(!dir.join("dispatch/r-heavy.json").exists(), "porte CPU");
        let git2 = exec.find("r-git2").unwrap();
        assert!(
            git2.deferred_reason
                .as_deref()
                .unwrap_or("")
                .starts_with("mutex_git"),
            "{:?}",
            git2.deferred_reason
        );
        assert_eq!(
            exec.find("r-heavy").unwrap().deferred_reason.as_deref(),
            Some("cpu_90_heavy_differee")
        );
        // CPU retombé : heavy dispatchée (3 voies : a, git1, heavy).
        exec.tick_with_cpu(Some(10.0));
        assert!(dir.join("dispatch/r-heavy.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reprise_resultat_et_annulation_file() {
        let (mut exec, dir) = executor();
        let dash = principal("dashboard-pc", &["run:read", "run:write"]);
        bridge_alive(&dir);
        exec.submit(&dash, peer(), true, &json!({ "cmd": "echo x" }), "r-x")
            .unwrap();
        exec.tick_with_cpu(Some(10.0));
        // Le pont rapporte démarrage + sortie + fin.
        std::fs::write(
            dir.join("running/r-x.json"),
            json!({ "id": "r-x", "started_at": now_iso() }).to_string(),
        )
        .unwrap();
        std::fs::write(dir.join("results/r-x.txt"), "bonjour token=<redacted>\n").unwrap();
        std::fs::write(
            dir.join("results/r-x.exit.json"),
            json!({ "id": "r-x", "status": "finished", "exit_code": 0 }).to_string(),
        )
        .unwrap();
        let events = exec.tick_with_cpu(Some(10.0));
        assert!(events.iter().any(|(t, _)| t == "run.finished"));
        let record = exec.find("r-x").unwrap();
        assert_eq!(record.status, "finished");
        assert_eq!(record.exit_code, Some(0));
        assert!(record.output.contains("bonjour"));
        assert_eq!(record.cmd, record.cmd_redacted, "brute écrasée");
        // Annulation en file non dispatchée : immédiate.
        exec.submit(&dash, peer(), true, &json!({ "cmd": "echo y" }), "r-y")
            .unwrap();
        let (body, events) = exec
            .cancel(&dash, peer(), true, &json!({ "id": "r-y" }))
            .unwrap();
        assert_eq!(body["run"]["status"], "cancelled");
        assert_eq!(events[0].0, "run.cancelled");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn redaction_tiret_final_sans_panique() {
        assert_eq!(redact("git diff --"), "git diff --");
        assert_eq!(redact("echo token=abc -"), "echo token=<redacted> -");
    }

    #[test]
    fn pont_v5_commandes_agents_en_direct() {
        let (mut exec, dir) = executor();
        let v5 = dir.join("v5");
        std::fs::create_dir_all(v5.join("results")).unwrap();
        let commands = v5.join("commands.jsonl");
        std::fs::write(&commands, "").unwrap();
        exec.set_v5_commands_path(commands.clone());
        // Commande agent deposee dans la file Eve Run v5 (send-command).
        std::fs::write(
            &commands,
            json!({
                "id": "cmd-jade-1", "ts": "2026-12-26T10:40:00.000Z",
                "cmd": "Write-Output token=secret-jade-123", "lane": "Jade",
                "tags": ["agent:19"], "cwd": "C:/repo"
            })
            .to_string()
                + "
",
        )
        .unwrap();
        let events = exec.tick_with_cpu(Some(10.0));
        assert!(events.iter().any(|(t, _)| t == "run.queued"), "{events:?}");
        let snap = exec.snapshot();
        let run = snap["runs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == "cmd-jade-1")
            .expect("run v5 au snapshot");
        assert_eq!(run["submitted_by"], "eve-run-v5");
        assert_eq!(run["lane"], "Jade");
        assert_eq!(run["status"], "queued");
        assert!(!run["cmd_redacted"]
            .as_str()
            .unwrap()
            .contains("secret-jade-123"));
        // Executor v5 claim + sortie partielle.
        std::fs::write(v5.join("results/cmd-jade-1.claim"), "x").unwrap();
        std::fs::write(
            v5.join("results/cmd-jade-1.txt"),
            "en cours
",
        )
        .unwrap();
        let events = exec.tick_with_cpu(Some(10.0));
        assert!(events.iter().any(|(t, _)| t == "run.started"), "{events:?}");
        // Fin : exit + meta.
        std::fs::write(
            v5.join("results/cmd-jade-1.txt"),
            "en cours
ok-live
",
        )
        .unwrap();
        std::fs::write(
            v5.join("results/cmd-jade-1.exit"),
            "0
",
        )
        .unwrap();
        std::fs::write(
            v5.join("results/cmd-jade-1.meta"),
            json!({ "enqueue_ts": "2026-12-26T10:40:00.000Z",
                    "start_ts": "2026-12-26T10:40:01.000Z",
                    "end_ts": "2026-12-26T10:40:02.000Z" })
            .to_string(),
        )
        .unwrap();
        let events = exec.tick_with_cpu(Some(10.0));
        assert!(
            events.iter().any(|(t, _)| t == "run.finished"),
            "{events:?}"
        );
        let dash = principal("dashboard-pc", &["run:read"]);
        let got = exec.get(&dash, "cmd-jade-1").unwrap();
        assert_eq!(got["run"]["status"], "finished");
        assert_eq!(got["run"]["exit_code"], 0);
        assert!(got["run"]["output"].as_str().unwrap().contains("ok-live"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pont_v5_bornes_redaction_annulation_refusee_et_non_ecriture() {
        let (mut exec, dir) = executor();
        let v5 = dir.join("v5");
        std::fs::create_dir_all(v5.join("results")).unwrap();
        let commands = v5.join("commands.jsonl");
        std::fs::write(&commands, "").unwrap();
        exec.set_v5_commands_path(commands.clone());
        let tags: Vec<String> = std::iter::once("token=secret-tag-xyz".to_string())
            .chain((0..10).map(|i| format!("tag-{i}-{}", "d".repeat(100))))
            .collect();
        std::fs::write(
            &commands,
            json!({
                "id": "cmd-borne-1", "ts": "2026-12-26T11:30:00.000Z",
                "cmd": format!("Write-Output token=secret-v5-xyz {}", "a".repeat(40_000)),
                "lane": format!("Jade token=secret-lane-xyz {}", "c".repeat(100)),
                "tags": tags,
                "cwd": format!("C:/repo/token=secret-cwd-xyz/{}", "b".repeat(2_000))
            })
            .to_string()
                + "\n",
        )
        .unwrap();
        std::fs::write(v5.join("results/cmd-borne-1.claim"), "x").unwrap();
        std::fs::write(
            v5.join("results/cmd-borne-1.txt"),
            format!(
                "DEBUT-INTROUVABLE {} token=secret-out-xyz fin\n",
                "x".repeat(200_000)
            ),
        )
        .unwrap();
        let stamp = |path: &Path| {
            (
                std::fs::read(path).unwrap(),
                std::fs::metadata(path).unwrap().modified().unwrap(),
            )
        };
        let listing = |root: &Path| {
            let mut names: Vec<String> = std::fs::read_dir(root)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        let before = (
            stamp(&commands),
            stamp(&v5.join("results/cmd-borne-1.txt")),
            stamp(&v5.join("results/cmd-borne-1.claim")),
            listing(&v5),
            listing(&v5.join("results")),
        );
        exec.tick_with_cpu(Some(10.0));
        let dash = principal("dashboard-pc", &["run:read", "run:write"]);
        let got = exec.get(&dash, "cmd-borne-1").unwrap();
        let run = &got["run"];
        assert_eq!(run["status"], "running");
        let cmd = run["cmd_redacted"].as_str().unwrap();
        assert!(cmd.len() <= 32 * 1024, "cmd v5 borne: {}", cmd.len());
        assert!(!cmd.contains("secret-v5-xyz") && cmd.contains("<redacted>"));
        let cwd = run["cwd"].as_str().unwrap();
        assert!(cwd.len() <= 1024, "cwd v5 borne: {}", cwd.len());
        assert!(!cwd.contains("secret-cwd-xyz") && cwd.contains("<redacted>"));
        let lane = run["lane"].as_str().unwrap();
        assert!(lane.chars().count() <= 64, "lane v5 bornee: {lane}");
        assert!(!lane.contains("secret-lane-xyz") && lane.contains("<redacted>"));
        let tags = run["tags"].as_array().unwrap();
        assert!(tags.len() <= 8, "tags v5 bornes: {}", tags.len());
        assert!(tags
            .iter()
            .all(|t| t.as_str().unwrap().chars().count() <= 64));
        assert!(!tags
            .iter()
            .any(|t| t.as_str().unwrap().contains("secret-tag-xyz")));
        let output = run["output"].as_str().unwrap();
        assert!(
            output.len() <= 64 * 1024,
            "sortie v5 bornee: {}",
            output.len()
        );
        assert!(!output.contains("secret-out-xyz") && output.contains("<redacted>"));
        assert!(!output.contains("DEBUT-INTROUVABLE"), "queue seule lue");
        assert_eq!(run["output_truncated"], true);
        let err = exec
            .cancel(&dash, peer(), true, &json!({ "id": "cmd-borne-1" }))
            .unwrap_err();
        assert_eq!(err.code, "validation_failed");
        assert!(err.message.contains("lecture seule"), "{}", err.message);
        exec.tick_with_cpu(Some(10.0));
        assert_eq!(exec.find("cmd-borne-1").unwrap().status, "running");
        let after = (
            stamp(&commands),
            stamp(&v5.join("results/cmd-borne-1.txt")),
            stamp(&v5.join("results/cmd-borne-1.claim")),
            listing(&v5),
            listing(&v5.join("results")),
        );
        assert_eq!(before, after, "le pont v5 ne doit rien ecrire cote v5");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn pont_v5_delta_plafonne_ligne_geante_ignoree() {
        let (mut exec, dir) = executor();
        let v5 = dir.join("v5");
        std::fs::create_dir_all(v5.join("results")).unwrap();
        let commands = v5.join("commands.jsonl");
        std::fs::write(&commands, "").unwrap();
        exec.set_v5_commands_path(commands.clone());
        let giant = json!({
            "id": "cmd-geant", "cmd": "a".repeat(700_000), "lane": "Jade"
        })
        .to_string();
        let small = json!({
            "id": "cmd-petit", "cmd": "Write-Output ok", "lane": "Jade"
        })
        .to_string();
        std::fs::write(&commands, format!("{giant}\n{small}\n")).unwrap();
        for _ in 0..6 {
            exec.tick_with_cpu(Some(10.0));
        }
        assert!(
            exec.find("cmd-petit").is_some(),
            "delta relu par fenetres bornees"
        );
        assert!(
            exec.find("cmd-geant").is_none(),
            "ligne geante ignoree, pas chargee"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn vue_core_cwd_lane_tags_rediges() {
        let (mut exec, dir) = executor();
        let dash = principal("dashboard-pc", &["run:read", "run:write"]);
        let (body, _) = exec
            .submit(
                &dash,
                peer(),
                true,
                &json!({
                    "cmd": "Write-Output ok",
                    "cwd": "C:/repo/token=secret-cwd-core",
                    "lane": "Jade token=secret-lane-core",
                    "tags": ["token=secret-tag-core"]
                }),
                "r-champs-secret",
            )
            .unwrap();
        let run = &body["run"];
        assert!(!run["cwd"].as_str().unwrap().contains("secret-cwd-core"));
        assert!(!run["lane"].as_str().unwrap().contains("secret-lane-core"));
        assert!(!run["tags"][0].as_str().unwrap().contains("secret-tag-core"));
        let record = exec.find("r-champs-secret").unwrap();
        assert!(record.cwd.as_deref().unwrap().contains("secret-cwd-core"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
