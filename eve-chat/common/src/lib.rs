//! Protocole partagé Eve Chat v2 (serveur PC + client TUI + bridge Eve).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Un message de chat.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Msg {
    #[serde(rename = "type")]
    pub kind: String, // toujours "msg"
    pub id: String,
    pub ts: String,   // RFC3339
    pub from: String, // nom configure (EVE_USER_NAME / EVE_AGENT_NAME)
    pub text: String,
}

impl Msg {
    pub fn new(from: &str, text: String) -> Self {
        Msg {
            kind: "msg".to_string(),
            id: uuid::Uuid::new_v4().to_string(),
            ts: chrono::Local::now().to_rfc3339(),
            from: from.to_string(),
            text,
        }
    }
}

/// Statut `pending` d'un `eve_file_write_result` : demande en
/// file cote bridge, application par Eve en attente.
pub const STATUS_PENDING: &str = "pending";

/// Enveloppes échangées sur le WebSocket.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Envelope {
    History {
        messages: Vec<Msg>,
    },
    Msg(MsgBody),
    Typing {
        from: String,
    },
    Presence {
        eve: bool,
        client: bool,
    },
    /// Snapshot d'état publié par le bridge (Eve Console), persisté
    /// par le serveur dans status.json.
    Status {
        snapshot: serde_json::Value,
    },
    /// Snapshot systeme VM publie par le bridge (F1), persiste par le
    /// serveur dans eve-system.json. Type filaire "eve_system" (spec).
    #[serde(rename = "eve_system")]
    EveSystem {
        system: serde_json::Value,
    },
    /// Snapshot infos Eve publie par le bridge (F3a), persiste par le
    /// serveur dans eve-info.json. Type filaire "eve_info" (spec).
    #[serde(rename = "eve_info")]
    EveInfo {
        info: serde_json::Value,
    },
    /// Demande d'ecriture d'un fichier de configuration (F3a) : emise
    /// par l'app (role client), relayee aux bridges seuls. path_key est
    /// une enumeration fermee cote bridge (allowlist des 7 fichiers).
    #[serde(rename = "eve_file_write")]
    EveFileWrite {
        id: String,
        path_key: String,
        content: String,
        base_sha256: String,
    },
    /// Resultat d'une ecriture F3a, emis par le bridge, relaye a
    /// l'app emettrice. status : "pending" | "ok" | "conflict" | "error".
    /// "pending" : demande en file cote bridge, application par Eve
    /// en attente ; le bridge joint queued_at sur le fil, ignore
    /// au parse des deux cotes (champ additif).
    #[serde(rename = "eve_file_write_result")]
    EveFileWriteResult {
        id: String,
        status: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_sha256: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mtime: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        backup_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current_content: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current_sha256: Option<String>,
        /// Le contenu actuel joint (conflit) a ete tronque par le bridge.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current_truncated: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Commande bash sur la VM d'Eve (F3b) : emise par l'app (role
    /// client), relayee aux bridges seuls, suivie par id cote serveur.
    #[serde(rename = "eve_command")]
    EveCommand {
        id: String,
        cmd: String,
    },
    /// Annulation d'une commande F3b en cours : emise par l'app (role
    /// client), relayee aux bridges seuls si l'id est en attente,
    /// depuis la connexion de la commande ou une reconnexion (le
    /// serveur rebind alors le suivi sur la connexion vivante).
    /// L'accuse est le eve_command_result arrete (exit null, error
    /// explicite), relaye a cette connexion et historise.
    #[serde(rename = "eve_command_cancel")]
    EveCommandCancel {
        id: String,
    },
    /// Resultat d'une commande F3b, emis par le bridge, relaye a
    /// l'app emettrice et historise (eve-commands.jsonl). exit est
    /// null si le processus n'a pas produit de code (commande arretee
    /// par l'utilisateur ou refus) ; error porte alors le message ;
    /// truncated signale des sorties plafonnees par le bridge.
    #[serde(rename = "eve_command_result")]
    EveCommandResult {
        id: String,
        #[serde(default)]
        exit: Option<i32>,
        #[serde(default)]
        stdout: String,
        #[serde(default)]
        stderr: String,
        #[serde(default)]
        duration_ms: u64,
        #[serde(default)]
        truncated: bool,
        #[serde(default)]
        error: Option<String>,
    },
}

/// Corps d'un message sans le champ "type" (porté par le tag de l'enveloppe).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MsgBody {
    pub id: String,
    pub ts: String,
    pub from: String,
    pub text: String,
}

impl From<Msg> for MsgBody {
    fn from(m: Msg) -> Self {
        MsgBody {
            id: m.id,
            ts: m.ts,
            from: m.from,
            text: m.text,
        }
    }
}

impl From<MsgBody> for Msg {
    fn from(b: MsgBody) -> Self {
        Msg {
            kind: "msg".to_string(),
            id: b.id,
            ts: b.ts,
            from: b.from,
            text: b.text,
        }
    }
}

/// Dossier historique Eve Chat (canal exécuteur Eve Run + données
/// avant migration T16) : dossier Windows partagé, sinon
/// ./eve-chat-data (tests Linux).
pub fn default_dir() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(r"C:\Users\Public\eve-chat")
    } else {
        PathBuf::from("./eve-chat-data")
    }
}

/// Noms d'expediteur par defaut (configuration publique generique).
/// La production peut poser EVE_USER_NAME / EVE_AGENT_NAME pour
/// conserver ses noms historiques ; les anciens `from` de
/// l'historique sont relus tels quels (voir is_agent_sender).
pub const DEFAULT_USER_NAME: &str = "user";
pub const DEFAULT_AGENT_NAME: &str = "agent";

/// Parsing pur d'un nom d'expediteur : trim, 1 a 32 caracteres
/// alphanumeriques, `-`, `_` ou `.` ; sinon le defaut.
pub fn parse_sender_name(raw: Option<&str>, default: &str) -> String {
    match raw.map(str::trim) {
        Some(name)
            if !name.is_empty()
                && name.chars().count() <= 32
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) =>
        {
            name.to_string()
        }
        _ => default.to_string(),
    }
}

/// Paire (utilisateur, agent) validee ensemble, partagee PC/bridge :
/// format par role (parse_sender_name), `system` reserve au protocole
/// (ce nom retombe sur son defaut, l'autre est conserve), et si les
/// deux noms finissent egaux l'attribution devient ambigue : la paire
/// par defaut est forcee.
pub fn sender_names(user: Option<&str>, agent: Option<&str>) -> (String, String) {
    let mut user = parse_sender_name(user, DEFAULT_USER_NAME);
    let mut agent = parse_sender_name(agent, DEFAULT_AGENT_NAME);
    if user == "system" {
        user = DEFAULT_USER_NAME.to_string();
    }
    if agent == "system" {
        agent = DEFAULT_AGENT_NAME.to_string();
    }
    if user == agent {
        user = DEFAULT_USER_NAME.to_string();
        agent = DEFAULT_AGENT_NAME.to_string();
    }
    (user, agent)
}

fn sender_names_from_env() -> (String, String) {
    sender_names(
        std::env::var("EVE_USER_NAME").ok().as_deref(),
        std::env::var("EVE_AGENT_NAME").ok().as_deref(),
    )
}

/// Nom de l'utilisateur (role client) : EVE_USER_NAME, defaut `user`,
/// valide en paire avec le nom de l'agent (voir sender_names).
pub fn user_name() -> String {
    sender_names_from_env().0
}

/// Nom de l'agent (role bridge) : EVE_AGENT_NAME, defaut `agent`,
/// valide en paire avec le nom de l'utilisateur (voir sender_names).
pub fn agent_name() -> String {
    sender_names_from_env().1
}

/// Nom d'affichage : premiere lettre en majuscule.
pub fn display_name(name: &str) -> String {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// `from` designe-t-il l'utilisateur ? Nom configure ou defaut
/// generique (messages emis avant une configuration personnalisee).
pub fn is_user_sender(from: &str, user: &str) -> bool {
    from == user || from == DEFAULT_USER_NAME
}

/// `from` designe-t-il l'agent ? Tout expediteur connu autre que
/// l'utilisateur et `system` : un ancien nom d'agent de
/// l'historique reste donc cote agent, relu tel quel. Le serveur
/// reecrit de toute facon `from` selon le role authentifie.
pub fn is_agent_sender(from: &str, user: &str) -> bool {
    !from.is_empty() && from != "system" && !is_user_sender(from, user)
}

/// Resolution pure d'un hote `hote:port` (bind ou cible client) :
/// defaut local `127.0.0.1:<port>` ; un hote sans port recoit le
/// port par defaut ; schema `ws://`/`http://` et `/` final toleres ;
/// toute valeur invalide retombe sur le defaut local (jamais
/// d'exposition reseau par accident de configuration).
pub fn resolve_host(raw: Option<&str>, default_port: u16) -> String {
    let fallback = format!("127.0.0.1:{default_port}");
    let Some(raw) = raw.map(str::trim).filter(|h| !h.is_empty()) else {
        return fallback;
    };
    let host = raw
        .strip_prefix("ws://")
        .or_else(|| raw.strip_prefix("http://"))
        .unwrap_or(raw)
        .trim_end_matches('/');
    if host.is_empty()
        || host
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '/' | '?' | '@' | '#' | '[' | ']'))
    {
        return fallback;
    }
    match host.rsplit_once(':') {
        Some((h, p)) => match p.parse::<u16>() {
            Ok(port) if port > 0 && !h.is_empty() => format!("{h}:{port}"),
            _ => fallback,
        },
        None => format!("{host}:{default_port}"),
    }
}

/// Adresse de bind : resolve_host puis parse IP ; un nom d'hote
/// non-IP retombe sur le defaut local. Une IP non specifiee
/// (`0.0.0.0`, `[::]`, toutes interfaces) est rejetee au profit du
/// loopback, port configure preserve : jamais d'ecoute sur toutes
/// les interfaces par accident de configuration.
pub fn resolve_bind(raw: Option<&str>, default_port: u16) -> std::net::SocketAddr {
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    let fallback = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), default_port);
    // Forme IPv6 entre crochets, rejetee par resolve_host : la parser
    // ici pour appliquer le meme rejet (port preserve) a `[::]:port`.
    if let Some(raw) = raw.map(str::trim) {
        let candidate = raw
            .strip_prefix("ws://")
            .or_else(|| raw.strip_prefix("http://"))
            .unwrap_or(raw)
            .trim_end_matches('/');
        if let Ok(addr) = candidate.parse::<SocketAddr>() {
            if addr.ip().is_unspecified() && addr.port() > 0 {
                return SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), addr.port());
            }
            if addr.is_ipv6() {
                return fallback;
            }
        }
    }
    match resolve_host(raw, default_port).parse::<SocketAddr>() {
        Ok(addr) if addr.ip().is_unspecified() => {
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), addr.port())
        }
        Ok(addr) => addr,
        Err(_) => fallback,
    }
}

/// Comparaison en temps constant (la longueur fuit, pas le contenu),
/// meme forme que eve-pty/src/protocol.rs et eve-chat/console.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = (a.len() ^ b.len()) as u32;
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).copied().unwrap_or(0) as u32;
        let y = b.get(i).copied().unwrap_or(0) as u32;
        diff |= x ^ y;
    }
    diff == 0
}

/// Token presente en valeur de header `Authorization: Bearer <token>`
/// (schema insensible a la casse, exactement deux parties).
/// Jamais en query string : historique du navigateur et logs de proxy.
pub fn bearer_token_value(value: &str) -> Option<&str> {
    let mut parts = value.split_whitespace();
    match (parts.next(), parts.next(), parts.next()) {
        (Some(scheme), Some(token), None) if scheme.eq_ignore_ascii_case("bearer") => Some(token),
        _ => None,
    }
}

/// Le header Authorization presente-t-il le token attendu (ct_eq) ?
/// Token attendu vide = ferme, meme avec un header present.
pub fn bearer_token_ok(authorization: Option<&str>, expected: &str) -> bool {
    !expected.is_empty()
        && authorization
            .and_then(bearer_token_value)
            .map(|t| ct_eq(t.as_bytes(), expected.as_bytes()))
            .unwrap_or(false)
}

/// Parsing pur du token d'environnement EVE_CHAT_TOKEN.
pub fn env_token(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

fn env_dir(raw: Option<&str>) -> Option<PathBuf> {
    raw.map(str::trim)
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
}

/// Résolution pure du dossier de données migrantes (T16 §2.1 :
/// chat.jsonl, status.json, eve-system.json, eve-info.json,
/// eve-commands.jsonl, token.txt). Priorité : EVE_DATA_DIR (config
/// service, ex. C:\ProgramData\Eve\data), sinon EVE_CHAT_DIR
/// historique, sinon le dossier par défaut (zéro régression).
pub fn resolve_data_dir(data_env: Option<&str>, legacy_env: Option<&str>) -> PathBuf {
    env_dir(data_env)
        .or_else(|| env_dir(legacy_env))
        .unwrap_or_else(default_dir)
}

/// Dossier des données migrantes : EVE_DATA_DIR, sinon EVE_CHAT_DIR
/// historique, sinon le dossier Windows partagé.
pub fn data_dir() -> PathBuf {
    resolve_data_dir(
        std::env::var("EVE_DATA_DIR").ok().as_deref(),
        std::env::var("EVE_CHAT_DIR").ok().as_deref(),
    )
}

/// Résolution pure du canal exécuteur non migrant (T16 §2.1 :
/// commands.jsonl, results/, executor.lock, eve-run.alive) : il reste
/// dans le dossier historique, EVE_DATA_DIR ne le déplace jamais.
pub fn resolve_runtime_dir(legacy_env: Option<&str>) -> PathBuf {
    env_dir(legacy_env).unwrap_or_else(default_dir)
}

/// Dossier du canal exécuteur Eve Run (non migrant).
pub fn runtime_dir() -> PathBuf {
    resolve_runtime_dir(std::env::var("EVE_CHAT_DIR").ok().as_deref())
}

/// Résolution pure du dossier de journaux (T16 : server.log vers
/// C:\ProgramData\Eve\logs). Priorité : EVE_LOG_DIR, sinon le
/// dossier `logs` frère du dossier de données (...\data -> ...\logs),
/// sinon le dossier runtime historique.
pub fn resolve_log_dir(log_env: Option<&str>, data_env: Option<&str>, runtime: &Path) -> PathBuf {
    if let Some(d) = env_dir(log_env) {
        return d;
    }
    if let Some(data) = env_dir(data_env) {
        if let Some(parent) = data.parent().filter(|p| !p.as_os_str().is_empty()) {
            return parent.join("logs");
        }
        return data.join("logs");
    }
    runtime.to_path_buf()
}

/// Dossier de journaux des serveurs (server.log).
pub fn log_dir() -> PathBuf {
    resolve_log_dir(
        std::env::var("EVE_LOG_DIR").ok().as_deref(),
        std::env::var("EVE_DATA_DIR").ok().as_deref(),
        &runtime_dir(),
    )
}

pub fn server_log_path() -> PathBuf {
    log_dir().join("server.log")
}

/// Le journal fichier n'est alimenté que si la configuration service
/// est explicite (EVE_LOG_DIR ou EVE_DATA_DIR) : sans elle, les
/// serveurs journalisent sur stderr comme avant (zéro régression,
/// aucun nouveau fichier dans le dossier historique).
pub fn log_file_configured_from(log_env: Option<&str>, data_env: Option<&str>) -> bool {
    env_dir(log_env).is_some() || env_dir(data_env).is_some()
}

pub fn log_file_configured() -> bool {
    log_file_configured_from(
        std::env::var("EVE_LOG_DIR").ok().as_deref(),
        std::env::var("EVE_DATA_DIR").ok().as_deref(),
    )
}

/// Backoff du bind retry (T16 §4.6) : 1 s, 2 s, 4 s, 8 s, 16 s, puis
/// 30 s plafond. `failure` = nombre d'échecs déjà subis (0 = premier).
pub fn bind_backoff(failure: u32) -> Duration {
    Duration::from_secs((1u64 << failure.min(5)).min(30))
}

/// État du bind retry : tentatives numérotées à partir de 1, délai
/// d'attente après chaque échec. L'appelant ne boucle que sur les
/// erreurs réessayables (IP absente, voir bind_retryable) ; le reste
/// sort et laisse NSSM AppExit Restart trancher.
#[derive(Debug, Default)]
pub struct BindRetry {
    failures: u32,
}

impl BindRetry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Numéro de la prochaine tentative (1 = première).
    pub fn attempt(&self) -> u32 {
        self.failures + 1
    }

    /// Enregistre un échec et retourne l'attente avant la tentative
    /// suivante (backoff 1 s -> 30 s).
    pub fn record_failure(&mut self) -> Duration {
        let delay = bind_backoff(self.failures);
        self.failures = self.failures.saturating_add(1);
        delay
    }
}

/// Classification pure d'une erreur de bind (T16 §4.6) : réessayer
/// seulement si l'adresse IP est absente (Tailscale pas encore là au
/// boot). AddrInUse (port déjà pris, ex. ancienne instance) et tout
/// le reste sortent : boucler masquerait le vrai problème, NSSM
/// AppExit Restart décide du redémarrage. Codes Windows bruts en
/// filet si le kind est générique : 10049 WSAEADDRNOTAVAIL,
/// 10051 WSAENETUNREACH, 10065 WSAEHOSTUNREACH.
pub fn bind_retryable(kind: std::io::ErrorKind, raw_os_error: Option<i32>) -> bool {
    use std::io::ErrorKind;
    match kind {
        ErrorKind::AddrNotAvailable
        | ErrorKind::NetworkUnreachable
        | ErrorKind::HostUnreachable => true,
        ErrorKind::AddrInUse | ErrorKind::PermissionDenied => false,
        _ => matches!(raw_os_error, Some(10049 | 10051 | 10065)),
    }
}

/// bind_retryable sur l'erreur io réelle d'un TcpListener::bind.
pub fn bind_error_retryable(e: &std::io::Error) -> bool {
    bind_retryable(e.kind(), e.raw_os_error())
}

pub fn chat_log_path() -> PathBuf {
    data_dir().join("chat.jsonl")
}

pub fn token_path() -> PathBuf {
    data_dir().join("token.txt")
}

pub fn status_path() -> PathBuf {
    data_dir().join("status.json")
}

/// Fichier systeme VM (F1) persiste par le serveur.
pub fn eve_system_path() -> PathBuf {
    data_dir().join("eve-system.json")
}

/// Fichier infos Eve (F3a) persiste par le serveur.
pub fn eve_info_path() -> PathBuf {
    data_dir().join("eve-info.json")
}

/// Historique des commandes VM (F3b) persiste par le serveur.
pub fn eve_commands_path() -> PathBuf {
    data_dir().join("eve-commands.jsonl")
}

/// Dossier de données migré T16 sous Windows (cible service).
pub fn program_data_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        Some(PathBuf::from(r"C:\ProgramData\Eve\data"))
    } else {
        None
    }
}

/// Candidats token.txt, par priorité — même logique en lecture
/// (read_token) et en création (serveur : ne jamais créer un nouveau
/// token si un candidat en contient déjà un, sinon tous les clients
/// sont rejetés après une migration mal ordonnée).
/// - EVE_CHAT_DIR explicite seul = instance isolée (test/dev) :
///   ce dossier uniquement, jamais le token prod ProgramData.
/// - EVE_DATA_DIR + EVE_CHAT_DIR explicites : data puis runtime
///   (service : ProgramData puis historique avant copie ; test :
///   les deux dossiers de test, aucun repli prod).
/// - EVE_DATA_DIR explicite seul : data, puis ProgramData, puis
///   historique (replis migration).
/// - Aucune configuration : ProgramData gagne sur l'historique,
///   un vieux token resté sur place ne masque pas le token migré.
///
/// Sans doublon si des dossiers coïncident.
pub fn token_candidates(
    data: &Path,
    runtime: &Path,
    program_data: Option<&Path>,
    data_explicit: bool,
    chat_explicit: bool,
) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push = |dir: &Path| {
        let candidate = dir.join("token.txt");
        if !out.contains(&candidate) {
            out.push(candidate);
        }
    };
    match (data_explicit, chat_explicit) {
        (false, true) => push(data),
        (true, true) => {
            push(data);
            push(runtime);
        }
        (true, false) => {
            push(data);
            if let Some(prog) = program_data {
                push(prog);
            }
            push(runtime);
        }
        (false, false) => {
            if let Some(prog) = program_data {
                push(prog);
            }
            push(data);
        }
    }
    out
}

/// Candidats token.txt selon l'environnement courant.
pub fn token_candidate_paths() -> Vec<PathBuf> {
    token_candidates(
        &data_dir(),
        &runtime_dir(),
        program_data_dir().as_deref(),
        env_dir(std::env::var("EVE_DATA_DIR").ok().as_deref()).is_some(),
        env_dir(std::env::var("EVE_CHAT_DIR").ok().as_deref()).is_some(),
    )
}

/// Résolution pure d'un fichier migrant, par fichier (même règle
/// qu'eve-console-app) : EVE_DATA_DIR s'il est défini, sinon
/// EVE_CHAT_DIR explicite seul (isolation, jamais ProgramData),
/// sinon ProgramData si le fichier y existe déjà (migration
/// faite), sinon le dossier historique. Évite la demi-migration :
/// token migré mais status/chat lus périmés dans l'historique.
pub fn resolve_migrant_path(
    name: &str,
    data_env: Option<&str>,
    chat_env: Option<&str>,
    program_data: &Path,
    exists: &dyn Fn(&Path) -> bool,
) -> PathBuf {
    if let Some(dir) = env_dir(data_env) {
        return dir.join(name);
    }
    if let Some(dir) = env_dir(chat_env) {
        return dir.join(name);
    }
    let migrated = program_data.join(name);
    if exists(&migrated) {
        return migrated;
    }
    default_dir().join(name)
}

/// Chemin courant d'un fichier migrant (status.json, chat.jsonl…).
pub fn migrant_file_path(name: &str) -> PathBuf {
    let prog = program_data_dir().unwrap_or_else(default_dir);
    resolve_migrant_path(
        name,
        std::env::var("EVE_DATA_DIR").ok().as_deref(),
        std::env::var("EVE_CHAT_DIR").ok().as_deref(),
        &prog,
        &|p| p.exists(),
    )
}

/// Lit le token depuis EVE_CHAT_TOKEN, sinon depuis le premier
/// candidat token.txt non vide (voir token_candidates).
pub fn read_token() -> Option<String> {
    if let Some(t) = env_token(std::env::var("EVE_CHAT_TOKEN").ok().as_deref()) {
        return Some(t);
    }
    token_candidate_paths().iter().find_map(|path| {
        std::fs::read_to_string(path)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    })
}

/// Parse un timestamp RFC3339 et le formate en HH:MM local.
pub fn hhmm(ts: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(ts) {
        Ok(dt) => dt.with_timezone(&chrono::Local).format("%H:%M").to_string(),
        Err(_) => "--:--".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn msg_envelope_roundtrip() {
        let msg = Msg::new("agent", "Salut « user » !".to_string());
        let env = Envelope::Msg(msg.clone().into());
        let json = serde_json::to_string(&env).unwrap();
        assert!(json.contains("\"type\":\"msg\""));
        let back: Envelope = serde_json::from_str(&json).unwrap();
        match back {
            Envelope::Msg(b) => {
                assert_eq!(b.id, msg.id);
                assert_eq!(b.from, "agent");
                assert_eq!(b.text, "Salut « user » !");
            }
            _ => panic!("mauvaise variante"),
        }
    }

    #[test]
    fn history_and_presence_shapes() {
        let h = Envelope::History {
            messages: vec![Msg::new("user", "yo".to_string())],
        };
        let json = serde_json::to_string(&h).unwrap();
        assert!(json.starts_with("{\"type\":\"history\""));
        let p: Envelope =
            serde_json::from_str("{\"type\":\"presence\",\"eve\":true,\"client\":false}").unwrap();
        match p {
            Envelope::Presence { eve, client } => assert!(eve && !client),
            _ => panic!("mauvaise variante"),
        }
    }

    #[test]
    fn status_envelope_roundtrip() {
        let env = Envelope::Status {
            snapshot: serde_json::json!({"generated_at": "2026-12-20T22:30:00+01:00", "agents": []}),
        };
        let json = serde_json::to_string(&env).unwrap();
        assert!(json.contains("\"type\":\"status\""));
        let back: Envelope = serde_json::from_str(&json).unwrap();
        match back {
            Envelope::Status { snapshot } => {
                assert_eq!(snapshot["generated_at"], "2026-12-20T22:30:00+01:00")
            }
            _ => panic!("mauvaise variante"),
        }
    }

    #[test]
    fn enveloppe_eve_system_roundtrip() {
        let env = Envelope::EveSystem {
            system: serde_json::json!({"schema": 1, "generated_at": "2026-12-21T03:20:00+01:00", "gpu": null}),
        };
        let json = serde_json::to_string(&env).unwrap();
        assert!(json.contains("\"type\":\"eve_system\""), "json={json}");
        let back: Envelope = serde_json::from_str(&json).unwrap();
        match back {
            Envelope::EveSystem { system } => {
                assert_eq!(system["schema"], 1);
                assert!(system["gpu"].is_null());
            }
            _ => panic!("mauvaise variante"),
        }
        // Retrocompatibilite : enveloppe inconnue = erreur de parsing
        // (le serveur ignore la trame, aucun crash).
        let unknown: Result<Envelope, _> =
            serde_json::from_str("{\"type\":\"futur_inconnu\",\"x\":1}");
        assert!(unknown.is_err());
        assert!(eve_system_path().ends_with("eve-system.json"));
    }

    #[test]
    fn enveloppes_eve_info_roundtrip() {
        // eve_info : bridge -> serveur, info libre (Value).
        let env = Envelope::EveInfo {
            info: serde_json::json!({"schema": 1, "settings": {"agent_name": "Eve"}, "config_files": []}),
        };
        let json = serde_json::to_string(&env).unwrap();
        assert!(json.contains("\"type\":\"eve_info\""), "json={json}");
        let back: Envelope = serde_json::from_str(&json).unwrap();
        match back {
            Envelope::EveInfo { info } => assert_eq!(info["settings"]["agent_name"], "Eve"),
            _ => panic!("mauvaise variante"),
        }

        // eve_file_write : app -> bridge (forme filaire exacte de la spec).
        let wire = "{\"type\":\"eve_file_write\",\"id\":\"3f6b2c1e-0000-4000-8000-000000000001\",\"path_key\":\"tools\",\"content\":\"nouveau contenu\",\"base_sha256\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"}";
        let parsed: Envelope = serde_json::from_str(wire).unwrap();
        match &parsed {
            Envelope::EveFileWrite {
                id,
                path_key,
                content,
                base_sha256,
            } => {
                assert_eq!(id, "3f6b2c1e-0000-4000-8000-000000000001");
                assert_eq!(path_key, "tools");
                assert_eq!(content, "nouveau contenu");
                assert_eq!(base_sha256.len(), 64);
            }
            _ => panic!("mauvaise variante"),
        }
        let reser = serde_json::to_string(&parsed).unwrap();
        assert!(
            reser.contains("\"type\":\"eve_file_write\""),
            "json={reser}"
        );
        assert!(reser.contains("\"path_key\":\"tools\""));

        // eve_file_write_result ok : champs optionnels presents/absents.
        let ok_wire = "{\"type\":\"eve_file_write_result\",\"id\":\"3f6b2c1e-0000-4000-8000-000000000001\",\"status\":\"ok\",\"new_sha256\":\"bbbb\",\"mtime\":\"2026-12-21T11:00:00+01:00\",\"backup_name\":\"TOOLS.md.bak-20261221-110000\"}";
        let ok: Envelope = serde_json::from_str(ok_wire).unwrap();
        match &ok {
            Envelope::EveFileWriteResult {
                status,
                new_sha256,
                backup_name,
                current_content,
                error,
                ..
            } => {
                assert_eq!(status, "ok");
                assert_eq!(new_sha256.as_deref(), Some("bbbb"));
                assert_eq!(backup_name.as_deref(), Some("TOOLS.md.bak-20261221-110000"));
                assert!(current_content.is_none());
                assert!(error.is_none());
            }
            _ => panic!("mauvaise variante"),
        }
        // Les champs absents ne sont pas reserialises (formes spec).
        let ok_reser = serde_json::to_string(&ok).unwrap();
        assert!(!ok_reser.contains("current_content"), "json={ok_reser}");
        assert!(!ok_reser.contains("\"error\""), "json={ok_reser}");

        // eve_file_write_result conflict : contenu actuel joint, tronque.
        let conflict_wire = "{\"type\":\"eve_file_write_result\",\"id\":\"x\",\"status\":\"conflict\",\"current_content\":\"actuel\",\"current_sha256\":\"cccc\",\"current_truncated\":true}";
        let conflict: Envelope = serde_json::from_str(conflict_wire).unwrap();
        match &conflict {
            Envelope::EveFileWriteResult {
                status,
                current_content,
                current_sha256,
                current_truncated,
                ..
            } => {
                assert_eq!(status, "conflict");
                assert_eq!(current_content.as_deref(), Some("actuel"));
                assert_eq!(current_sha256.as_deref(), Some("cccc"));
                assert_eq!(*current_truncated, Some(true));
            }
            _ => panic!("mauvaise variante"),
        }
        let conflict_reser = serde_json::to_string(&conflict).unwrap();
        assert!(
            conflict_reser.contains("\"current_truncated\":true"),
            "json={conflict_reser}"
        );

        // eve_file_write_result error : forme serialisee relue puis reemise.
        let error_wire = "{\"type\":\"eve_file_write_result\",\"id\":\"y\",\"status\":\"error\",\"error\":\"ecriture refusee\"}";
        let err_env: Envelope = serde_json::from_str(error_wire).unwrap();
        match &err_env {
            Envelope::EveFileWriteResult {
                status,
                error,
                new_sha256,
                current_content,
                current_truncated,
                ..
            } => {
                assert_eq!(status, "error");
                assert_eq!(error.as_deref(), Some("ecriture refusee"));
                assert!(new_sha256.is_none());
                assert!(current_content.is_none());
                assert!(current_truncated.is_none());
            }
            _ => panic!("mauvaise variante"),
        }
        let err_reser = serde_json::to_string(&err_env).unwrap();
        assert!(
            err_reser.contains("\"status\":\"error\""),
            "json={err_reser}"
        );
        assert!(
            err_reser.contains("\"error\":\"ecriture refusee\""),
            "json={err_reser}"
        );
        assert!(!err_reser.contains("current_content"), "json={err_reser}");
        assert!(!err_reser.contains("current_truncated"), "json={err_reser}");
        assert!(!err_reser.contains("new_sha256"), "json={err_reser}");

        // eve_file_write_result pending : demande en file, application
        // par Eve en attente ; aucun champ supplementaire.
        let pending_wire =
            "{\"type\":\"eve_file_write_result\",\"id\":\"p1\",\"status\":\"pending\"}";
        let pending_env: Envelope = serde_json::from_str(pending_wire).unwrap();
        match &pending_env {
            Envelope::EveFileWriteResult {
                id,
                status,
                new_sha256,
                current_content,
                error,
                ..
            } => {
                assert_eq!(id, "p1");
                assert_eq!(status, "pending");
                assert!(new_sha256.is_none());
                assert!(current_content.is_none());
                assert!(error.is_none());
            }
            _ => panic!("mauvaise variante"),
        }
        let pending_reser = serde_json::to_string(&pending_env).unwrap();
        assert!(
            pending_reser.contains("\"status\":\"pending\""),
            "json={pending_reser}"
        );
        assert!(
            !pending_reser.contains("new_sha256"),
            "json={pending_reser}"
        );
        assert!(!pending_reser.contains("\"error\""), "json={pending_reser}");
        // Format reel du bridge : queued_at additif sur le fil,
        // ignore au parse et absent de la reserialisation.
        let pending_queued = r#"{"type":"eve_file_write_result","id":"p2","status":"pending","queued_at":"2026-12-21T21:40:00+01:00"}"#;
        let env: Envelope = serde_json::from_str(pending_queued).expect("pending queued_at");
        match &env {
            Envelope::EveFileWriteResult { id, status, .. } => {
                assert_eq!(id, "p2");
                assert_eq!(status.as_str(), STATUS_PENDING);
            }
            other => panic!("attendu EveFileWriteResult, recu {other:?}"),
        }
        let reser = serde_json::to_string(&env).expect("reser pending queued_at");
        assert!(!reser.contains("queued_at"));

        assert!(eve_info_path().ends_with("eve-info.json"));
    }

    #[test]
    fn enveloppes_eve_command_roundtrip() {
        // eve_command : app -> bridge (forme filaire exacte de la spec F3b).
        let wire = "{\"type\":\"eve_command\",\"id\":\"3f6b2c1e-0000-4000-8000-000000000002\",\"cmd\":\"echo ok\"}";
        let parsed: Envelope = serde_json::from_str(wire).unwrap();
        match &parsed {
            Envelope::EveCommand { id, cmd } => {
                assert_eq!(id, "3f6b2c1e-0000-4000-8000-000000000002");
                assert_eq!(cmd, "echo ok");
            }
            _ => panic!("mauvaise variante"),
        }
        let reser = serde_json::to_string(&parsed).unwrap();
        assert!(reser.contains("\"type\":\"eve_command\""), "json={reser}");
        assert!(reser.contains("\"cmd\":\"echo ok\""), "json={reser}");

        // eve_command_cancel : app -> serveur -> bridge, forme filaire
        // exacte du contrat (type + id, rien d'autre).
        let cancel_wire =
            "{\"type\":\"eve_command_cancel\",\"id\":\"3f6b2c1e-0000-4000-8000-000000000002\"}";
        let cancel: Envelope = serde_json::from_str(cancel_wire).unwrap();
        match &cancel {
            Envelope::EveCommandCancel { id } => {
                assert_eq!(id, "3f6b2c1e-0000-4000-8000-000000000002");
            }
            _ => panic!("mauvaise variante"),
        }
        assert_eq!(serde_json::to_string(&cancel).unwrap(), cancel_wire);

        // eve_command_result succes : forme spec complete.
        let ok_wire = "{\"type\":\"eve_command_result\",\"id\":\"3f6b2c1e-0000-4000-8000-000000000002\",\"exit\":0,\"stdout\":\"ok\\n\",\"stderr\":\"\",\"duration_ms\":123,\"truncated\":false,\"error\":null}";
        let ok: Envelope = serde_json::from_str(ok_wire).unwrap();
        match &ok {
            Envelope::EveCommandResult {
                id,
                exit,
                stdout,
                stderr,
                duration_ms,
                truncated,
                error,
            } => {
                assert_eq!(id, "3f6b2c1e-0000-4000-8000-000000000002");
                assert_eq!(*exit, Some(0));
                assert_eq!(stdout, "ok\n");
                assert_eq!(stderr, "");
                assert_eq!(*duration_ms, 123);
                assert!(!truncated);
                assert!(error.is_none());
            }
            _ => panic!("mauvaise variante"),
        }
        let ok_reser = serde_json::to_string(&ok).unwrap();
        assert!(
            ok_reser.contains("\"type\":\"eve_command_result\""),
            "json={ok_reser}"
        );
        assert!(ok_reser.contains("\"exit\":0"), "json={ok_reser}");
        assert!(ok_reser.contains("\"duration_ms\":123"), "json={ok_reser}");
        assert!(ok_reser.contains("\"truncated\":false"), "json={ok_reser}");

        // Timeout bridge : exit null + error explicite.
        let timeout_wire = "{\"type\":\"eve_command_result\",\"id\":\"t\",\"exit\":null,\"stdout\":\"\",\"stderr\":\"\",\"duration_ms\":30000,\"truncated\":false,\"error\":\"timeout 30 s\"}";
        let timeout: Envelope = serde_json::from_str(timeout_wire).unwrap();
        match &timeout {
            Envelope::EveCommandResult {
                exit,
                duration_ms,
                error,
                ..
            } => {
                assert!(exit.is_none());
                assert_eq!(*duration_ms, 30000);
                assert_eq!(error.as_deref(), Some("timeout 30 s"));
            }
            _ => panic!("mauvaise variante"),
        }

        // Sortie tronquee + code d'echec conserve.
        let trunc_wire = "{\"type\":\"eve_command_result\",\"id\":\"u\",\"exit\":3,\"stdout\":\"partiel\",\"stderr\":\"boom\",\"duration_ms\":7,\"truncated\":true,\"error\":null}";
        let trunc: Envelope = serde_json::from_str(trunc_wire).unwrap();
        match &trunc {
            Envelope::EveCommandResult {
                exit,
                stdout,
                stderr,
                truncated,
                ..
            } => {
                assert_eq!(*exit, Some(3));
                assert_eq!(stdout, "partiel");
                assert_eq!(stderr, "boom");
                assert!(*truncated);
            }
            _ => panic!("mauvaise variante"),
        }

        // Forme minimale (champs optionnels absents) : defauts, aucun crash.
        let minimal: Envelope =
            serde_json::from_str("{\"type\":\"eve_command_result\",\"id\":\"m\"}").unwrap();
        match &minimal {
            Envelope::EveCommandResult {
                exit,
                stdout,
                stderr,
                duration_ms,
                truncated,
                error,
                ..
            } => {
                assert!(exit.is_none());
                assert_eq!(stdout, "");
                assert_eq!(stderr, "");
                assert_eq!(*duration_ms, 0);
                assert!(!truncated);
                assert!(error.is_none());
            }
            _ => panic!("mauvaise variante"),
        }

        // Retrocompatibilite : un ancien binaire echoue a parser ces
        // types (Err -> trame ignoree, aucun crash) ; un type inconnu
        // reste une erreur de parsing propre.
        let unknown: Result<Envelope, _> =
            serde_json::from_str("{\"type\":\"eve_command_futur\",\"x\":1}");
        assert!(unknown.is_err());

        assert!(eve_commands_path().ends_with("eve-commands.jsonl"));
    }

    #[test]
    fn t16_resolution_data_dir_priorites() {
        // EVE_DATA_DIR (service) > EVE_CHAT_DIR (historique) > défaut.
        assert_eq!(
            resolve_data_dir(Some(r"C:\ProgramData\Eve\data"), Some(r"C:\ancien")),
            PathBuf::from(r"C:\ProgramData\Eve\data")
        );
        assert_eq!(
            resolve_data_dir(None, Some(r"C:\ancien")),
            PathBuf::from(r"C:\ancien")
        );
        // Vide / blanc = non défini (zéro régression).
        assert_eq!(resolve_data_dir(Some("  "), Some("")), default_dir());
        assert_eq!(resolve_data_dir(None, None), default_dir());
        #[cfg(windows)]
        assert_eq!(default_dir(), PathBuf::from(r"C:\Users\Public\eve-chat"));
        // Canal exécuteur non migrant : EVE_CHAT_DIR historique, jamais
        // déplacé par EVE_DATA_DIR.
        assert_eq!(
            resolve_runtime_dir(Some(r"C:\ancien")),
            PathBuf::from(r"C:\ancien")
        );
        assert_eq!(resolve_runtime_dir(None), default_dir());
        assert_eq!(resolve_runtime_dir(Some(" ")), default_dir());
    }

    #[test]
    fn t16_resolution_log_dir() {
        let runtime = PathBuf::from(r"C:\Users\Public\eve-chat");
        // EVE_LOG_DIR explicite gagne.
        assert_eq!(
            resolve_log_dir(
                Some(r"C:\ProgramData\Eve\logs"),
                Some(r"C:\ProgramData\Eve\data"),
                &runtime
            ),
            PathBuf::from(r"C:\ProgramData\Eve\logs")
        );
        // Sinon, data = ...\data -> logs frère : ...\logs.
        assert_eq!(
            resolve_log_dir(None, Some(r"C:\ProgramData\Eve\data"), &runtime),
            PathBuf::from(r"C:\ProgramData\Eve\logs")
        );
        // Sans configuration service : dossier runtime historique.
        assert_eq!(resolve_log_dir(None, None, &runtime), runtime);
        assert_eq!(resolve_log_dir(Some(""), Some(" "), &runtime), runtime);
        // Fichier journal seulement si configuration explicite.
        assert!(log_file_configured_from(Some(r"C:\logs"), None));
        assert!(log_file_configured_from(None, Some(r"C:\data")));
        assert!(!log_file_configured_from(None, None));
        assert!(!log_file_configured_from(Some(" "), Some("")));
    }

    #[test]
    fn t16_token_candidats_repli_programdata() {
        let legacy = PathBuf::from(r"C:\Users\Public\eve-chat");
        let prog = PathBuf::from(r"C:\ProgramData\Eve\data");
        // Sans configuration explicite, ProgramData gagne : après
        // migration, un vieux token resté dans le dossier historique
        // ne doit pas masquer le token migré (rotation).
        assert_eq!(
            token_candidates(&legacy, &legacy, Some(&prog), false, false),
            vec![prog.join("token.txt"), legacy.join("token.txt")]
        );
        // EVE_DATA_DIR explicite seul : il gagne, replis migration
        // ProgramData puis historique (token pas encore copié).
        let data = PathBuf::from(r"D:\eve-data");
        assert_eq!(
            token_candidates(&data, &legacy, Some(&prog), true, false),
            vec![
                data.join("token.txt"),
                prog.join("token.txt"),
                legacy.join("token.txt")
            ]
        );
        // Service configuré (data = ProgramData, runtime historique) :
        // pas de doublon, repli historique avant copie du token.
        assert_eq!(
            token_candidates(&prog, &legacy, Some(&prog), true, true),
            vec![prog.join("token.txt"), legacy.join("token.txt")]
        );
        // EVE_CHAT_DIR explicite seul = instance isolée (test/dev) :
        // jamais le token de production ProgramData.
        let iso = PathBuf::from(r"D:\eve-test");
        assert_eq!(
            token_candidates(&iso, &iso, Some(&prog), false, true),
            vec![iso.join("token.txt")]
        );
        // Les deux explicites (instance de test complète) : data puis
        // runtime de test, aucun repli ProgramData.
        let iso_data = PathBuf::from(r"D:\eve-test-data");
        assert_eq!(
            token_candidates(&iso_data, &iso, Some(&prog), true, true),
            vec![iso_data.join("token.txt"), iso.join("token.txt")]
        );
        assert_eq!(
            token_candidates(&legacy, &legacy, None, false, false),
            vec![legacy.join("token.txt")]
        );
    }

    #[test]
    fn t16_migrant_par_fichier_programdata_si_existe() {
        let prog = PathBuf::from(r"C:\ProgramData\Eve\data");
        // Sans configuration : ProgramData si le fichier y existe
        // (migration faite), sinon dossier historique — par fichier,
        // comme eve-console-app (pas de demi-migration console web).
        assert_eq!(
            resolve_migrant_path("status.json", None, None, &prog, &|_| true),
            prog.join("status.json")
        );
        assert_eq!(
            resolve_migrant_path("chat.jsonl", None, None, &prog, &|_| false),
            default_dir().join("chat.jsonl")
        );
        // EVE_DATA_DIR explicite gagne, fichier présent ou non.
        assert_eq!(
            resolve_migrant_path("status.json", Some(r"D:\data"), None, &prog, &|_| true),
            PathBuf::from(r"D:\data").join("status.json")
        );
        // EVE_CHAT_DIR explicite seul = isolation : jamais ProgramData.
        assert_eq!(
            resolve_migrant_path("status.json", None, Some(r"D:\test"), &prog, &|_| true),
            PathBuf::from(r"D:\test").join("status.json")
        );
    }

    #[test]
    fn t16_bind_retry_seulement_ip_absente() {
        use std::io::ErrorKind;
        // IP absente (Tailscale pas encore là) : réessayer.
        assert!(bind_retryable(ErrorKind::AddrNotAvailable, None));
        assert!(bind_retryable(ErrorKind::NetworkUnreachable, None));
        assert!(bind_retryable(ErrorKind::HostUnreachable, None));
        // Équivalent Windows WSAEADDRNOTAVAIL si le kind est générique.
        assert!(bind_retryable(ErrorKind::Other, Some(10049)));
        // Port déjà pris : sortir, NSSM AppExit Restart tranche.
        assert!(!bind_retryable(ErrorKind::AddrInUse, None));
        assert!(!bind_retryable(ErrorKind::AddrInUse, Some(10048)));
        // Le reste ne se répare pas en réessayant.
        assert!(!bind_retryable(ErrorKind::PermissionDenied, None));
        assert!(!bind_retryable(ErrorKind::Other, None));
        assert!(!bind_retryable(ErrorKind::Other, Some(10013)));
    }

    #[test]
    fn t16_bind_backoff_1_a_30() {
        use std::time::Duration;
        let seq: Vec<u64> = (0..8).map(|i| bind_backoff(i).as_secs()).collect();
        assert_eq!(seq, vec![1, 2, 4, 8, 16, 30, 30, 30]);
        assert_eq!(bind_backoff(1000), Duration::from_secs(30));
        // État de retry : tentatives numérotées, délais enchaînés, jamais d'arrêt.
        let mut retry = BindRetry::new();
        assert_eq!(retry.attempt(), 1);
        assert_eq!(retry.record_failure(), Duration::from_secs(1));
        assert_eq!(retry.attempt(), 2);
        assert_eq!(retry.record_failure(), Duration::from_secs(2));
        for _ in 0..10 {
            retry.record_failure();
        }
        assert_eq!(retry.record_failure(), Duration::from_secs(30));
        assert!(retry.attempt() > 10);
    }

    #[test]
    fn hhmm_parses_rfc3339() {
        assert_eq!(hhmm("pas-une-date"), "--:--");
        assert_eq!(hhmm("2026-12-20T21:05:00+01:00").len(), 5);
    }
    #[test]
    fn noms_expediteurs_generiques() {
        assert_eq!(parse_sender_name(None, DEFAULT_USER_NAME), "user");
        assert_eq!(parse_sender_name(Some("  "), DEFAULT_AGENT_NAME), "agent");
        assert_eq!(
            parse_sender_name(Some(" alice "), DEFAULT_USER_NAME),
            "alice"
        );
        assert_eq!(parse_sender_name(Some("a b"), DEFAULT_USER_NAME), "user");
        assert_eq!(
            parse_sender_name(Some(&"x".repeat(33)), DEFAULT_USER_NAME),
            "user"
        );
        assert_eq!(display_name("alice"), "Alice");
        // Historique : un ancien nom d'agent reste cote agent, tel quel.
        assert!(is_user_sender("user", "alice"));
        assert!(is_user_sender("alice", "alice"));
        assert!(is_agent_sender("ancien-agent", "alice"));
        assert!(!is_agent_sender("alice", "alice"));
        assert!(!is_agent_sender("system", "alice"));
    }

    #[test]
    fn paire_noms_system_ou_egaux() {
        // `system` est reserve, dans chaque position : ce nom retombe
        // sur son defaut, l'autre (valide et distinct) est conserve.
        assert_eq!(
            sender_names(Some("system"), Some("nova")),
            ("user".to_string(), "nova".to_string())
        );
        assert_eq!(
            sender_names(Some("alice"), Some("system")),
            ("alice".to_string(), "agent".to_string())
        );
        assert_eq!(
            sender_names(Some("system"), Some("system")),
            ("user".to_string(), "agent".to_string())
        );
        // Egalite, y compris apres repli `system` : paire par defaut.
        for (user, agent) in [
            ("alice", "alice"),
            ("agent", "agent"),
            ("user", "user"),
            ("system", "user"),
            ("agent", "system"),
        ] {
            assert_eq!(
                sender_names(Some(user), Some(agent)),
                ("user".to_string(), "agent".to_string()),
                "user={user} agent={agent}"
            );
        }
        // Paire valide et format invalide par role : inchanges.
        assert_eq!(
            sender_names(Some("alice"), Some("nova")),
            ("alice".to_string(), "nova".to_string())
        );
        assert_eq!(
            sender_names(Some("a b"), Some("nova")),
            ("user".to_string(), "nova".to_string())
        );
        assert_eq!(
            sender_names(None, None),
            ("user".to_string(), "agent".to_string())
        );
    }

    #[test]
    fn bind_non_specifie_rejete_repli_local() {
        // IP non specifiee (toutes interfaces) : repli loopback, port
        // configure preserve ; sans port, port par defaut.
        assert_eq!(
            resolve_bind(Some("0.0.0.0:8765"), 8765).to_string(),
            "127.0.0.1:8765"
        );
        assert_eq!(
            resolve_bind(Some("0.0.0.0:9000"), 8765).to_string(),
            "127.0.0.1:9000"
        );
        assert_eq!(
            resolve_bind(Some("0.0.0.0"), 8765).to_string(),
            "127.0.0.1:8765"
        );
        assert_eq!(
            resolve_bind(Some("[::]:8766"), 8766).to_string(),
            "127.0.0.1:8766"
        );
        assert_eq!(
            resolve_bind(Some("[::]:9000"), 8766).to_string(),
            "127.0.0.1:9000"
        );
        assert_eq!(
            resolve_bind(Some("[::]"), 8766).to_string(),
            "127.0.0.1:8766"
        );
        assert_eq!(
            resolve_bind(Some("[::]:0"), 8766).to_string(),
            "127.0.0.1:8766"
        );
    }

    #[test]
    fn hotes_generiques_defaut_local() {
        assert_eq!(resolve_host(None, 8765), "127.0.0.1:8765");
        assert_eq!(resolve_host(Some(""), 8766), "127.0.0.1:8766");
        assert_eq!(resolve_host(Some("192.0.2.10"), 8765), "192.0.2.10:8765");
        assert_eq!(
            resolve_host(Some("192.0.2.10:9000"), 8765),
            "192.0.2.10:9000"
        );
        assert_eq!(
            resolve_host(Some("ws://192.0.2.10:9000/"), 8765),
            "192.0.2.10:9000"
        );
        assert_eq!(resolve_host(Some("hote invalide"), 8765), "127.0.0.1:8765");
        assert_eq!(resolve_host(Some("192.0.2.10:0"), 8765), "127.0.0.1:8765");
        assert_eq!(resolve_bind(None, 8765).to_string(), "127.0.0.1:8765");
        assert_eq!(
            resolve_bind(Some("192.0.2.10:9000"), 8765).to_string(),
            "192.0.2.10:9000"
        );
        assert_eq!(
            resolve_bind(Some("pas-une-ip:9000"), 8765).to_string(),
            "127.0.0.1:8765"
        );
    }

    #[test]
    fn ct_eq_compare_tout() {
        assert!(ct_eq(b"tok", b"tok"));
        assert!(!ct_eq(b"tok", b"toK"));
        assert!(!ct_eq(b"tok", b"tok2"));
        assert!(!ct_eq(b"", b"tok"));
        assert!(ct_eq(b"", b""));
    }

    #[test]
    fn bearer_header_parse_et_refus() {
        assert_eq!(bearer_token_value("Bearer tok"), Some("tok"));
        assert_eq!(bearer_token_value("bearer tok"), Some("tok"));
        assert_eq!(bearer_token_value("BEARER  tok"), Some("tok"));
        // Negatifs : mauvais schema, absent, surnumeraire, vide.
        assert_eq!(bearer_token_value("Basic tok"), None);
        assert_eq!(bearer_token_value("Bearer"), None);
        assert_eq!(bearer_token_value("Bearer tok extra"), None);
        assert_eq!(bearer_token_value("tok"), None);
        assert_eq!(bearer_token_value(""), None);
    }

    #[test]
    fn bearer_token_ok_ferme_si_vide_ou_faux() {
        assert!(bearer_token_ok(Some("Bearer tok"), "tok"));
        assert!(!bearer_token_ok(Some("Bearer faux"), "tok"));
        assert!(!bearer_token_ok(Some("Bearer tok2"), "tok"));
        assert!(!bearer_token_ok(None, "tok"));
        assert!(!bearer_token_ok(Some("Basic tok"), "tok"));
        // Token configure vide = ferme, meme header present.
        assert!(!bearer_token_ok(Some("Bearer tok"), ""));
        assert!(!bearer_token_ok(Some("Bearer "), ""));
    }

    #[test]
    fn token_env_parse() {
        assert_eq!(env_token(None), None);
        assert_eq!(env_token(Some("  ")), None);
        assert_eq!(env_token(Some(" abc ")).as_deref(), Some("abc"));
    }
}
