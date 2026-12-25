//! Panneau Eve fichiers (étape 6) : allowlist exacte des 7 fichiers de
//! configuration vivant sur la VM, CAS sha256, `.bak` daté, journal,
//! UTF-8 explicite vérifié octet par octet.
//!
//! Lieu d'exécution tranché (plan §6.1) : Eve Core orchestre et autorise
//! (scopes dashboard `panel:read`/`panel:write`, iPhone aucun accès même
//! si un scope fuit), l'agent VM est le seul exécutant lecture/écriture
//! des fichiers VM (scope `panel:execute`, kind `agent-vm` uniquement).
//! Aucun fichier VM n'est écrit directement depuis le PC. Le canal
//! write-queue v5 reste en place comme fallback tant que la preuve
//! n'est pas complète (point 6.3 non appliqué ici).
//!
//! Écriture en place (truncate + write + sync, même inode) : le rename
//! direct sur les 7 fichiers est refusé EPERM par le runtime VM (prouvé
//! 21/12/2026, règle panneau AGENTS.md). Le `.bak` daté + la relecture
//! de vérification + le rollback couvrent l'absence d'atomicité rename.
//! Symlink refusé en lecture comme en écriture, aucun chemin libre ne
//! traverse le protocole : seul `path_key` (énumération fermée) ou le
//! `display_path` exact sont acceptés, tout le reste (traversal inclus)
//! est refusé avant tout accès disque.
use crate::auth::Principal;
use crate::protocol::{ApiError, Envelope};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tokio::sync::{mpsc, oneshot};

pub const CHANNEL: &str = "panel";
/// Plafond de contenu, aligné sur le bridge v5 (`MAX_CONTENT_BYTES`).
pub const MAX_CONTENT_BYTES: usize = 512 * 1024;
/// Plafond d'une trame WSS panneau : contenu 512 Kio, pire cas échappé
/// JSON `\uXXXX` (6 octets/caractère) = ~3 Mio + enveloppe ; 4 Mio
/// couvre ce pire cas légal, comme le bridge v5.
pub const MAX_PANEL_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// Les 7 fichiers de configuration éditables (allowlist stricte, même
/// énumération que le bridge v5 `info.rs`).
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
    /// Résolution fermée : `path_key` exact ou `display_path` exact.
    /// Traversal (`../`), chemin absolu, nom libre : refusés.
    pub fn resolve(raw: &str) -> Result<Self, ApiError> {
        Self::all()
            .into_iter()
            .find(|k| k.path_key() == raw || k.display_path() == raw)
            .ok_or_else(|| {
                ApiError::new("validation_failed", "Fichier hors allowlist panneau").with_details(
                    json!({ "reason": "hors_allowlist", "allowlist": Self::all().iter().map(|k| k.path_key()).collect::<Vec<_>>() }),
                )
            })
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn valid_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Validation partagée Core (avant forwarding) et agent (avant disque) :
/// même refus des deux côtés, l'agent ne fait jamais confiance au Core.
pub fn validate_write(content: &str, base_sha256: &str) -> Result<(), ApiError> {
    if content.is_empty() {
        return Err(ApiError::new(
            "validation_failed",
            "Contenu vide refusé (panneau)",
        ));
    }
    if content.len() > MAX_CONTENT_BYTES {
        return Err(
            ApiError::new("content_too_large", "Contenu panneau supérieur à 512 Kio")
                .with_details(json!({ "max_bytes": MAX_CONTENT_BYTES, "size": content.len() })),
        );
    }
    if !valid_sha256(base_sha256) {
        return Err(ApiError::new(
            "validation_failed",
            "base_sha256 requis (64 hex minuscules, CAS)",
        ));
    }
    Ok(())
}

/// Porte demandeur (Core) : dashboard-pc uniquement, scope panel:read ou
/// panel:write, iPhone aucun accès même si le scope fuit dans sa config,
/// agent-vm jamais demandeur (il exécute). Sans TLS, loopback seul :
/// le contenu de configuration ne traverse pas le tailnet en clair.
pub fn requester_gate(
    principal: &Principal,
    peer: std::net::SocketAddr,
    tls: bool,
    write: bool,
) -> Result<(), ApiError> {
    let scope = if write { "panel:write" } else { "panel:read" };
    // Kind d'abord : iPhone/agent refusés avec raison typée même sans scope.
    if principal.kind != "dashboard-pc" {
        let reason = if principal.kind == "iphone" {
            "iphone_aucun_acces_panel"
        } else {
            "dashboard_only_panel"
        };
        return Err(ApiError::forbidden_scope(scope).with_details(json!({
            "reason": reason, "client_kind": principal.kind
        })));
    }
    principal.require(scope)?;
    if !tls && !peer.ip().is_loopback() {
        return Err(ApiError::forbidden_scope(scope).with_details(json!({
            "reason": "write_loopback_only_tls_pending", "peer": peer.ip().to_string()
        })));
    }
    Ok(())
}

/// Porte exécutant (Core, enregistrement + résultat) : kind agent-vm
/// uniquement + scope panel:execute. Un dashboard/iPhone qui envoie un
/// `panel.result` est refusé, jamais pris pour l'agent.
pub fn executor_gate(principal: &Principal) -> Result<(), ApiError> {
    // Kind d'abord : un panel.result dashboard/iPhone est un spoof typé.
    if principal.kind != "agent-vm" {
        return Err(
            ApiError::forbidden_scope("panel:execute").with_details(json!({
                "reason": "agent_vm_seul_executant", "client_kind": principal.kind
            })),
        );
    }
    principal.require("panel:execute")?;
    Ok(())
}

/// Demande panneau en vol : (request_id, envoi agent, réponse corrélée).
pub type PanelRequest = (
    String,
    mpsc::UnboundedSender<Envelope>,
    oneshot::Receiver<Result<Value, ApiError>>,
);

/// Broker Core -> agent-vm : demande unicast WSS, réponse corrélée,
/// idempotence des écritures par command_id (cache Core + journal agent).
#[derive(Default)]
pub struct PanelBroker {
    agent: Option<(String, u64, mpsc::UnboundedSender<Envelope>)>,
    pending: HashMap<String, oneshot::Sender<Result<Value, ApiError>>>,
    processed: HashMap<String, Value>,
    next_session: u64,
}

impl PanelBroker {
    pub fn register(&mut self, client_id: &str) -> (u64, mpsc::UnboundedReceiver<Envelope>) {
        let (tx, rx) = mpsc::unbounded_channel();
        self.next_session += 1;
        let session = self.next_session;
        // Une seule connexion agent fait foi : la plus récente remplace.
        self.agent = Some((client_id.to_string(), session, tx));
        (session, rx)
    }
    pub fn unregister(&mut self, session: u64) {
        if matches!(&self.agent, Some((_, s, _)) if *s == session) {
            self.agent = None;
        }
    }
    pub fn agent_online(&self) -> bool {
        self.agent.is_some()
    }
    pub fn agent_client_id(&self) -> Option<String> {
        self.agent.as_ref().map(|(id, _, _)| id.clone())
    }
    /// Prépare une demande : retourne (request_id, récepteur) ou l'erreur
    /// typée si l'agent est hors ligne. L'envoi effectif est fait par
    /// l'appelant via `send`.
    pub fn begin(&mut self) -> Result<PanelRequest, ApiError> {
        let (_, _, tx) = self.agent.as_ref().ok_or_else(|| {
            ApiError::new(
                "panel_agent_offline",
                "Agent VM hors ligne : panneau indisponible, write-queue v5 inchangée",
            )
        })?;
        let tx = tx.clone();
        let request_id = crate::protocol::new_ulid();
        let (resp_tx, resp_rx) = oneshot::channel();
        self.pending.insert(request_id.clone(), resp_tx);
        Ok((request_id, tx, resp_rx))
    }
    pub fn cancel(&mut self, request_id: &str) {
        self.pending.remove(request_id);
    }
    /// Résout une demande depuis un `panel.result` agent authentifié.
    /// Retourne false si corrélation inconnue (réponse tardive ignorée).
    pub fn resolve(&mut self, request_id: &str, result: Result<Value, ApiError>) -> bool {
        match self.pending.remove(request_id) {
            Some(tx) => tx.send(result).is_ok(),
            None => false,
        }
    }
    pub fn processed_get(&self, command_id: &str) -> Option<Value> {
        if command_id.is_empty() {
            return None;
        }
        self.processed.get(command_id).cloned()
    }
    pub fn processed_put(&mut self, command_id: &str, response: Value) {
        if command_id.is_empty() {
            return;
        }
        if self.processed.len() > 512 {
            self.processed.clear();
        }
        self.processed.insert(command_id.to_string(), response);
    }
}

/// Exécutant agent VM : racines injectées (tests sur répertoire
/// temporaire, production = home VM). Seul code qui touche les fichiers.
pub struct PanelExecutor {
    home: PathBuf,
    journal_path: PathBuf,
    lock: Mutex<()>,
}

impl PanelExecutor {
    pub fn new(home: PathBuf, journal_path: PathBuf) -> Self {
        Self {
            home,
            journal_path,
            lock: Mutex::new(()),
        }
    }
    /// Production agent : `EVE_VM_AGENT_PANEL_HOME` (preuve sur copie
    /// temporaire) sinon `$HOME` ; journal `EVE_VM_AGENT_PANEL_JOURNAL`
    /// sinon le journal panneau existant `eve-file-writes.jsonl`.
    pub fn from_env() -> Result<Self, String> {
        let home = std::env::var("EVE_VM_AGENT_PANEL_HOME")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .ok_or("HOME absent : exécutant panneau refusé")?;
        if !home.is_absolute() {
            return Err("home panneau non absolu refusé".into());
        }
        let journal_path = std::env::var("EVE_VM_AGENT_PANEL_JOURNAL")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                home.join("workspace")
                    .join("eve-chat-v2")
                    .join("eve-file-writes.jsonl")
            });
        Ok(Self::new(home, journal_path))
    }
    pub fn home(&self) -> &Path {
        &self.home
    }
    fn path(&self, key: ConfigKey) -> PathBuf {
        self.home.join(key.file_name())
    }
    fn refuse_symlink(&self, key: ConfigKey) -> Result<Option<Vec<u8>>, ApiError> {
        let path = self.path(key);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_file() {
                    return Err(ApiError::new(
                        "validation_failed",
                        "Fichier panneau symlink ou non régulier refusé",
                    )
                    .with_details(
                        json!({ "reason": "symlink_refuse", "path_key": key.path_key() }),
                    ));
                }
                if meta.len() > (MAX_CONTENT_BYTES as u64) * 4 {
                    return Err(ApiError::new(
                        "content_too_large",
                        "Fichier panneau existant trop gros",
                    ));
                }
                std::fs::read(&path).map(Some).map_err(|e| {
                    ApiError::new("internal", "Lecture fichier panneau échouée")
                        .with_details(json!({ "cause": e.to_string() }))
                })
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(ApiError::new("internal", "Stat fichier panneau échoué")
                .with_details(json!({ "cause": e.to_string() }))),
        }
    }
    pub fn list(&self) -> Value {
        let files: Vec<Value> = ConfigKey::all()
            .iter()
            .map(|key| match self.refuse_symlink(*key) {
                Ok(Some(bytes)) => json!({
                    "path_key": key.path_key(), "file_name": key.file_name(),
                    "display_path": key.display_path(), "exists": true,
                    "size": bytes.len(), "sha256": sha256_hex(&bytes),
                }),
                Ok(None) => json!({
                    "path_key": key.path_key(), "file_name": key.file_name(),
                    "display_path": key.display_path(), "exists": false,
                    "size": 0, "sha256": sha256_hex(b""),
                }),
                Err(e) => json!({
                    "path_key": key.path_key(), "file_name": key.file_name(),
                    "display_path": key.display_path(), "exists": true,
                    "size": Value::Null, "sha256": Value::Null, "error": e.code,
                }),
            })
            .collect();
        json!({ "files": files, "executor": "agent-vm", "shadow": true })
    }
    pub fn read(&self, raw_key: &str) -> Result<Value, ApiError> {
        let key = ConfigKey::resolve(raw_key)?;
        let bytes = self.refuse_symlink(key)?.ok_or_else(|| {
            ApiError::new("not_found", "Fichier panneau absent")
                .with_details(json!({ "path_key": key.path_key() }))
        })?;
        if bytes.len() > MAX_CONTENT_BYTES {
            return Err(
                ApiError::new("content_too_large", "Fichier panneau supérieur à 512 Kio")
                    .with_details(json!({ "path_key": key.path_key(), "size": bytes.len() })),
            );
        }
        let content = String::from_utf8(bytes.clone()).map_err(|_| {
            ApiError::new("validation_failed", "Fichier panneau non UTF-8")
                .with_details(json!({ "path_key": key.path_key() }))
        })?;
        Ok(json!({
            "path_key": key.path_key(), "file_name": key.file_name(),
            "display_path": key.display_path(), "content": content,
            "sha256": sha256_hex(&bytes), "size": bytes.len(),
            "executor": "agent-vm", "shadow": true,
        }))
    }
    fn journal_append(&self, entry: &Value) -> Result<(), ApiError> {
        if let Some(parent) = self.journal_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                ApiError::new("internal", "Journal panneau inaccessible")
                    .with_details(json!({ "cause": e.to_string() }))
            })?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.journal_path)
            .map_err(|e| {
                ApiError::new("internal", "Journal panneau inaccessible")
                    .with_details(json!({ "cause": e.to_string() }))
            })?;
        let line = format!("{entry}\n");
        file.write_all(line.as_bytes())
            .and_then(|_| file.sync_all())
            .map_err(|e| {
                ApiError::new("internal", "Écriture journal panneau échouée")
                    .with_details(json!({ "cause": e.to_string() }))
            })
    }
    /// Idempotence durable : un command_id déjà appliqué (journal) est
    /// rejoué sans réécriture, même après redémarrage de l'agent.
    fn journal_replay(&self, command_id: &str) -> Option<Value> {
        if command_id.is_empty() {
            return None;
        }
        let text = std::fs::read_to_string(&self.journal_path).ok()?;
        for line in text.lines().rev() {
            let Ok(entry) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if entry["id"] == command_id && entry["result"] == "ok" {
                return Some(json!({
                    "path_key": entry["path_key"], "base_sha256": entry["base_sha256"],
                    "new_sha256": entry["new_sha256"], "backup_name": entry["backup_name"],
                    "size": entry["size"], "replayed": true,
                    "executor": "agent-vm", "shadow": true,
                }));
            }
        }
        None
    }
    fn write_in_place(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .create(true)
            .open(path)?;
        file.write_all(bytes)?;
        file.sync_all()
    }
    pub fn write(
        &self,
        raw_key: &str,
        content: &str,
        base_sha256: &str,
        command_id: &str,
        actor: &str,
    ) -> Result<Value, ApiError> {
        let key = ConfigKey::resolve(raw_key)?;
        validate_write(content, base_sha256)?;
        let _guard = self.lock.lock().unwrap();
        if let Some(replayed) = self.journal_replay(command_id) {
            return Ok(replayed);
        }
        let current = self.refuse_symlink(key)?;
        let current_sha = current
            .as_ref()
            .map(|b| sha256_hex(b))
            .unwrap_or_else(|| sha256_hex(b""));
        if current_sha != base_sha256 {
            // Conflit CAS : aucune écriture, journalisé, signalé.
            let _ = self.journal_append(&json!({
                "ts": crate::protocol::now_iso(), "id": command_id,
                "path_key": key.path_key(), "base_sha256": base_sha256,
                "current_sha256": current_sha, "status": "conflict",
                "source": "panneau Eve (Mathieux) via Eve Core shadow",
                "applied_by": "agent-vm (conflit CAS, rien écrit)", "actor": actor,
            }));
            return Err(ApiError::new(
                "conflict",
                "Conflit CAS panneau : le fichier a changé depuis la lecture",
            )
            .with_details(json!({
                "path_key": key.path_key(), "base_sha256": base_sha256,
                "current_sha256": current_sha,
            })));
        }
        // .bak daté avant toute écriture (fichier existant seulement).
        let mut backup_name = Value::Null;
        let mut backup_path: Option<PathBuf> = None;
        if let Some(bytes) = &current {
            let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
            let mut name = format!("{}.bak-{stamp}", key.file_name());
            let mut n = 1;
            while self.home.join(&name).exists() {
                n += 1;
                name = format!("{}.bak-{stamp}-{n}", key.file_name());
            }
            let path = self.home.join(&name);
            let mut bak = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .map_err(|e| {
                    ApiError::new("internal", "Sauvegarde .bak panneau échouée")
                        .with_details(json!({ "cause": e.to_string() }))
                })?;
            bak.write_all(bytes)
                .and_then(|_| bak.sync_all())
                .map_err(|e| {
                    ApiError::new("internal", "Sauvegarde .bak panneau échouée")
                        .with_details(json!({ "cause": e.to_string() }))
                })?;
            backup_name = json!(name);
            backup_path = Some(path);
        }
        let new_bytes = content.as_bytes();
        let new_sha = sha256_hex(new_bytes);
        let rollback = |executor: &Self| {
            if let Some(bytes) = &current {
                let _ = Self::write_in_place(&executor.path(key), bytes);
            } else {
                let _ = std::fs::remove_file(executor.path(key));
            }
        };
        if let Err(e) = Self::write_in_place(&self.path(key), new_bytes) {
            rollback(self);
            return Err(
                ApiError::new("internal", "Écriture panneau échouée, rollback")
                    .with_details(json!({ "cause": e.to_string(), "backup_name": backup_name })),
            );
        }
        // Vérification octet par octet (accents UTF-8 inclus) + sha final.
        let verified = std::fs::read(self.path(key))
            .map(|bytes| bytes == new_bytes && sha256_hex(&bytes) == new_sha)
            .unwrap_or(false);
        if !verified {
            rollback(self);
            let _ = self.journal_append(&json!({
                "ts": crate::protocol::now_iso(), "id": command_id,
                "path_key": key.path_key(), "base_sha256": base_sha256,
                "status": "rollback", "backup_name": backup_name,
                "source": "panneau Eve (Mathieux) via Eve Core shadow",
                "applied_by": "agent-vm (vérification échouée, rollback .bak)",
                "actor": actor,
            }));
            return Err(ApiError::new(
                "internal",
                "Vérification panneau échouée, rollback depuis .bak",
            )
            .with_details(json!({ "path_key": key.path_key(), "backup_name": backup_name })));
        }
        let entry = json!({
            "ts": crate::protocol::now_iso(), "id": command_id,
            "path_key": key.path_key(), "base_sha256": base_sha256,
            "new_sha256": new_sha, "backup_name": backup_name,
            "size": new_bytes.len(), "result": "ok",
            "source": "panneau Eve (Mathieux) via Eve Core shadow",
            "applied_by": "agent-vm", "actor": actor,
        });
        if let Err(e) = self.journal_append(&entry) {
            rollback(self);
            return Err(e);
        }
        let _ = backup_path;
        Ok(json!({
            "path_key": key.path_key(), "file_name": key.file_name(),
            "display_path": key.display_path(), "base_sha256": base_sha256,
            "new_sha256": new_sha, "sha256": new_sha, "backup_name": backup_name,
            "size": new_bytes.len(), "replayed": false,
            "executor": "agent-vm", "shadow": true,
        }))
    }
    /// Dispatch agent : seuls panel.list/read/write, rien d'autre.
    pub fn execute(
        &self,
        typ: &str,
        payload: &Value,
        command_id: &str,
        actor: &str,
    ) -> Result<Value, ApiError> {
        match typ {
            "panel.list" => Ok(self.list()),
            "panel.read" => {
                let raw = payload
                    .get("path_key")
                    .or_else(|| payload.get("path"))
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| ApiError::new("validation_failed", "path_key requis"))?;
                self.read(raw)
            }
            "panel.write" => {
                let raw = payload
                    .get("path_key")
                    .or_else(|| payload.get("path"))
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| ApiError::new("validation_failed", "path_key requis"))?;
                let content = payload
                    .get("content")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| ApiError::new("validation_failed", "content requis (UTF-8)"))?;
                let base = payload
                    .get("base_sha256")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                self.write(raw, content, base, command_id, actor)
            }
            _ => Err(ApiError::new(
                "validation_failed",
                "Type panneau inconnu pour l'exécutant",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn temp_executor(tag: &str) -> (PanelExecutor, PathBuf) {
        static FIXTURE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "eve-panel-{tag}-{}-{}-{}",
            std::process::id(),
            FIXTURE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        for key in ConfigKey::all() {
            std::fs::write(
                dir.join(key.file_name()),
                format!("# {} café\n", key.path_key()),
            )
            .unwrap();
        }
        let journal = dir.join("journal.jsonl");
        (PanelExecutor::new(dir.clone(), journal), dir)
    }
    #[test]
    fn allowlist_exacte_traversal_refuse() {
        for ok in [
            "agents",
            "soul",
            "identity",
            "user",
            "memory",
            "tools",
            "proactive",
            "~/AGENTS.md",
        ] {
            assert!(ConfigKey::resolve(ok).is_ok(), "{ok}");
        }
        for ko in [
            "../AGENTS.md",
            "..\\AGENTS.md",
            "/etc/passwd",
            "AGENTS.md",
            "",
            "agents ",
            "AGENTS",
            "~/../AGENTS.md",
            "memory.md",
        ] {
            let e = ConfigKey::resolve(ko).unwrap_err();
            assert_eq!(e.details["reason"], "hors_allowlist", "{ko}");
        }
    }
    #[test]
    fn lecture_ecriture_cas_bak_journal_utf8() {
        let (exec, dir) = temp_executor("cas");
        let read = exec.read("tools").unwrap();
        assert_eq!(read["content"], "# tools café\n");
        let base = read["sha256"].as_str().unwrap().to_string();
        let out = exec
            .write(
                "tools",
                "# outils café — été\n",
                &base,
                "cmd-1",
                "dashboard-pc",
            )
            .unwrap();
        assert_eq!(out["replayed"], false);
        let bytes = std::fs::read(dir.join("TOOLS.md")).unwrap();
        assert_eq!(bytes, "# outils café — été\n".as_bytes());
        // é = C3 A9, aucun double-encodage C3 83.
        assert!(bytes.windows(2).any(|w| w == [0xC3, 0xA9]));
        assert!(!bytes.windows(2).any(|w| w == [0xC3, 0x83]));
        let bak = out["backup_name"].as_str().unwrap();
        assert!(bak.starts_with("TOOLS.md.bak-"));
        assert_eq!(
            std::fs::read_to_string(dir.join(bak)).unwrap(),
            "# tools café\n"
        );
        let journal = std::fs::read_to_string(dir.join("journal.jsonl")).unwrap();
        assert!(journal.contains("\"result\":\"ok\""));
        assert!(journal.contains("cmd-1"));
        // Idempotence : même command_id, aucune réécriture (bak inchangé).
        let replay = exec
            .write("tools", "autre contenu", &base, "cmd-1", "dashboard-pc")
            .unwrap();
        assert_eq!(replay["replayed"], true);
        assert_eq!(
            std::fs::read_to_string(dir.join("TOOLS.md")).unwrap(),
            "# outils café — été\n"
        );
    }
    #[test]
    fn conflit_cas_sans_ecriture() {
        let (exec, dir) = temp_executor("conflit");
        let faux = sha256_hex(b"autre");
        let e = exec
            .write("soul", "nouveau", &faux, "cmd-2", "dashboard-pc")
            .unwrap_err();
        assert_eq!(e.code, "conflict");
        assert_eq!(e.http_status(), 409);
        assert_eq!(
            std::fs::read_to_string(dir.join("SOUL.md")).unwrap(),
            "# soul café\n"
        );
        assert!(!dir.read_dir().unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(".bak-")));
    }
    #[test]
    fn refus_vide_trop_gros_base_invalide() {
        let (exec, _dir) = temp_executor("bornes");
        let base = exec.read("user").unwrap()["sha256"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(
            exec.write("user", "", &base, "c", "d").unwrap_err().code,
            "validation_failed"
        );
        let gros = "x".repeat(MAX_CONTENT_BYTES + 1);
        assert_eq!(
            exec.write("user", &gros, &base, "c", "d").unwrap_err().code,
            "content_too_large"
        );
        assert_eq!(
            exec.write("user", "ok", "pas-un-sha", "c", "d")
                .unwrap_err()
                .code,
            "validation_failed"
        );
        assert_eq!(
            exec.write("../user", "ok", &base, "c", "d")
                .unwrap_err()
                .code,
            "validation_failed"
        );
    }
    #[cfg(unix)]
    #[test]
    fn symlink_refuse_lecture_ecriture() {
        let (exec, dir) = temp_executor("symlink");
        std::fs::remove_file(dir.join("USER.md")).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", dir.join("USER.md")).unwrap();
        assert_eq!(
            exec.read("user").unwrap_err().details["reason"],
            "symlink_refuse"
        );
        let base = sha256_hex(b"x");
        assert_eq!(
            exec.write("user", "ok", &base, "c", "d")
                .unwrap_err()
                .details["reason"],
            "symlink_refuse"
        );
    }
    #[test]
    fn portes_scopes_et_kinds() {
        let mk = |kind: &str, scopes: &[&str]| Principal {
            client_id: kind.into(),
            kind: kind.into(),
            scopes: scopes.iter().map(|s| s.to_string()).collect(),
        };
        let loopback: std::net::SocketAddr = "127.0.0.1:1".parse().unwrap();
        let tailnet: std::net::SocketAddr = std::net::SocketAddr::from(([100, 100, 1, 1], 1));
        let dash = mk("dashboard-pc", &["panel:read", "panel:write"]);
        assert!(requester_gate(&dash, tailnet, true, true).is_ok());
        assert!(requester_gate(&dash, tailnet, false, true).is_err());
        assert!(requester_gate(&dash, loopback, false, true).is_ok());
        // iPhone aucun accès, même scopes fuités.
        let iphone = mk("iphone", &["panel:read", "panel:write", "admin"]);
        assert_eq!(
            requester_gate(&iphone, loopback, true, false)
                .unwrap_err()
                .details["reason"],
            "iphone_aucun_acces_panel"
        );
        // Agent jamais demandeur, dashboard jamais exécutant.
        let agent = mk("agent-vm", &["panel:read", "panel:write", "panel:execute"]);
        assert!(requester_gate(&agent, loopback, true, false).is_err());
        assert!(executor_gate(&agent).is_ok());
        let dash_exec = mk("dashboard-pc", &["panel:execute"]);
        assert_eq!(
            executor_gate(&dash_exec).unwrap_err().details["reason"],
            "agent_vm_seul_executant"
        );
        let sans_scope = mk("dashboard-pc", &[]);
        assert_eq!(
            requester_gate(&sans_scope, loopback, true, false)
                .unwrap_err()
                .code,
            "forbidden_scope"
        );
    }
    #[tokio::test]
    async fn broker_offline_puis_resolution() {
        let mut broker = PanelBroker::default();
        assert_eq!(broker.begin().unwrap_err().code, "panel_agent_offline");
        let (session, mut rx) = broker.register("agent-vm");
        let (request_id, tx, resp_rx) = broker.begin().unwrap();
        tx.send(Envelope::new(
            crate::protocol::Kind::Command,
            "panel.read",
            CHANNEL,
            "eve-core",
            json!({}),
        ))
        .unwrap();
        assert_eq!(rx.recv().await.unwrap().typ, "panel.read");
        assert!(broker.resolve(&request_id, Ok(json!({ "ok": true }))));
        assert_eq!(resp_rx.await.unwrap().unwrap()["ok"], true);
        assert!(!broker.resolve(&request_id, Ok(json!({}))));
        broker.unregister(session);
        assert!(!broker.agent_online());
    }
}
