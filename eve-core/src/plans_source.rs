//! Fichiers source des plans (point 4.2) : allowlist exacte =
//! `EVE_CORE_PLANS_FILES`, aucun chemin libre. Meme discipline que le
//! Panneau Eve (panel.rs reutilise) : cle opaque (hash du chemin
//! declare), CAS base_sha256, `.bak` date, journal, UTF-8 verifie,
//! symlink refuse, idempotence command_id. Fichiers sur le PC :
//! executant = Core local (pas l'agent VM). Porte demandeur =
//! `panel::requester_gate` (dashboard-pc panel:read/write, iPhone
//! aucun acces, loopback seul sans TLS).
use crate::panel::{sha256_hex, validate_write, MAX_CONTENT_BYTES};
use crate::protocol::ApiError;
use serde_json::{json, Value};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Clone)]
struct Entry {
    key: String,
    path: PathBuf,
    project: Option<String>,
}

pub struct PlanSourceFiles {
    entries: Vec<Entry>,
    journal_path: PathBuf,
    lock: Mutex<()>,
}

impl PlanSourceFiles {
    pub fn new(files: Vec<(PathBuf, Option<String>)>, journal_path: PathBuf) -> Self {
        let entries = files
            .into_iter()
            .map(|(path, project)| Entry {
                key: sha256_hex(path.to_string_lossy().as_bytes())[..16].to_string(),
                path,
                project,
            })
            .collect();
        Self {
            entries,
            journal_path,
            lock: Mutex::new(()),
        }
    }
    fn resolve(&self, raw: &str) -> Result<&Entry, ApiError> {
        self.entries.iter().find(|e| e.key == raw).ok_or_else(|| {
            ApiError::new("validation_failed", "Fichier source hors allowlist plans")
                .with_details(json!({ "reason": "hors_allowlist",
                    "allowlist": self.entries.iter().map(|e| e.key.clone()).collect::<Vec<_>>() }))
        })
    }
    fn file_name(entry: &Entry) -> String {
        entry
            .path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| entry.path.display().to_string())
    }

    fn read_bytes(entry: &Entry) -> Result<Option<Vec<u8>>, ApiError> {
        let meta = match std::fs::symlink_metadata(&entry.path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(ApiError::new("internal", "Fichier source illisible")
                    .with_details(json!({ "cause": e.to_string() })))
            }
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(ApiError::new(
                "validation_failed",
                "Fichier source symlink ou non regulier refuse",
            )
            .with_details(json!({ "reason": "symlink_refuse", "source_key": entry.key })));
        }
        if meta.len() as usize > MAX_CONTENT_BYTES {
            return Err(
                ApiError::new("content_too_large", "Fichier source superieur a 512 Kio")
                    .with_details(json!({ "source_key": entry.key, "size": meta.len() })),
            );
        }
        std::fs::read(&entry.path).map(Some).map_err(|e| {
            ApiError::new("internal", "Fichier source illisible")
                .with_details(json!({ "cause": e.to_string() }))
        })
    }
    fn meta(entry: &Entry, bytes: &Option<Vec<u8>>, error: Option<String>) -> Value {
        json!({ "source_key": entry.key, "file_name": Self::file_name(entry),
            "display_path": entry.path.display().to_string(),
            "project_id": entry.project, "exists": bytes.is_some(),
            "size": bytes.as_ref().map(|b| b.len()),
            "sha256": bytes.as_ref().map(|b| sha256_hex(b)), "error": error })
    }
    pub fn list(&self) -> Value {
        let files: Vec<Value> = self
            .entries
            .iter()
            .map(|e| match Self::read_bytes(e) {
                Ok(bytes) => Self::meta(e, &bytes, None),
                Err(err) => Self::meta(e, &None, Some(err.code.clone())),
            })
            .collect();
        json!({ "files": files, "allowlist_source": "EVE_CORE_PLANS_FILES" })
    }
    pub fn read(&self, raw_key: &str) -> Result<Value, ApiError> {
        let entry = self.resolve(raw_key)?;
        let bytes = Self::read_bytes(entry)?.ok_or_else(|| {
            ApiError::new("not_found", "Fichier source declare absent sur le PC")
                .with_details(json!({ "source_key": entry.key }))
        })?;
        let content = String::from_utf8(bytes.clone()).map_err(|_| {
            ApiError::new("validation_failed", "Fichier source non UTF-8")
                .with_details(json!({ "source_key": entry.key }))
        })?;
        let mut value = Self::meta(entry, &Some(bytes), None);
        value["content"] = json!(content);
        Ok(value)
    }

    fn journal_append(&self, entry: &Value) -> Result<(), ApiError> {
        if let Some(parent) = self.journal_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                ApiError::new("internal", "Journal plans source inaccessible")
                    .with_details(json!({ "cause": e.to_string() }))
            })?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.journal_path)
            .map_err(|e| {
                ApiError::new("internal", "Journal plans source inaccessible")
                    .with_details(json!({ "cause": e.to_string() }))
            })?;
        file.write_all(format!("{entry}\n").as_bytes())
            .and_then(|_| file.sync_all())
            .map_err(|e| {
                ApiError::new("internal", "Ecriture journal plans source echouee")
                    .with_details(json!({ "cause": e.to_string() }))
            })
    }
    fn journal_replay(&self, command_id: &str, key: &str) -> Option<Value> {
        if command_id.is_empty() {
            return None;
        }
        let text = std::fs::read_to_string(&self.journal_path).ok()?;
        for line in text.lines().rev() {
            let Ok(e) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if e["id"] == command_id && e["source_key"] == key && e["result"] == "ok" {
                return Some(json!({ "source_key": e["source_key"],
                    "file_name": e["file_name"], "project_id": e["project_id"],
                    "base_sha256": e["base_sha256"], "new_sha256": e["new_sha256"],
                    "backup_name": e["backup_name"], "size": e["size"],
                    "replayed": true, "executor": "eve-core-pc" }));
            }
        }
        None
    }
    fn write_in_place(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .create(true)
            .open(path)?;
        f.write_all(bytes)?;
        f.sync_all()
    }

    pub fn write(
        &self,
        raw_key: &str,
        content: &str,
        base_sha256: &str,
        command_id: &str,
        actor: &str,
    ) -> Result<Value, ApiError> {
        let entry = self.resolve(raw_key)?.clone();
        validate_write(content, base_sha256)?;
        let _guard = self.lock.lock().unwrap();
        if let Some(replayed) = self.journal_replay(command_id, &entry.key) {
            return Ok(replayed);
        }
        let current = Self::read_bytes(&entry)?;
        let current_sha = current
            .as_ref()
            .map(|b| sha256_hex(b))
            .unwrap_or_else(|| sha256_hex(b""));
        if current_sha != base_sha256 {
            let _ = self.journal_append(&json!({
                "ts": crate::protocol::now_iso(), "id": command_id,
                "source_key": entry.key, "file_name": Self::file_name(&entry),
                "base_sha256": base_sha256, "current_sha256": current_sha,
                "status": "conflict", "actor": actor }));
            return Err(ApiError::new(
                "conflict",
                "Conflit CAS fichier source : change depuis la lecture",
            )
            .with_details(json!({ "source_key": entry.key,
                    "base_sha256": base_sha256, "current_sha256": current_sha })));
        }
        // .bak date avant toute ecriture (fichier existant seulement).
        let mut backup_name = Value::Null;
        if let Some(bytes) = &current {
            let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
            let parent = entry.path.parent().unwrap_or_else(|| Path::new("."));
            let mut name = format!("{}.bak-{stamp}", Self::file_name(&entry));
            let mut n = 1;
            while parent.join(&name).exists() {
                n += 1;
                name = format!("{}.bak-{stamp}-{n}", Self::file_name(&entry));
            }
            let mut bak = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(parent.join(&name))
                .map_err(|e| {
                    ApiError::new("internal", "Sauvegarde .bak fichier source echouee")
                        .with_details(json!({ "cause": e.to_string() }))
                })?;
            bak.write_all(bytes)
                .and_then(|_| bak.sync_all())
                .map_err(|e| {
                    ApiError::new("internal", "Sauvegarde .bak fichier source echouee")
                        .with_details(json!({ "cause": e.to_string() }))
                })?;
            backup_name = json!(name);
        }
        let new_bytes = content.as_bytes();
        let new_sha = sha256_hex(new_bytes);
        let rollback = |entry: &Entry, current: &Option<Vec<u8>>| match current {
            Some(bytes) => {
                let _ = Self::write_in_place(&entry.path, bytes);
            }
            None => {
                let _ = std::fs::remove_file(&entry.path);
            }
        };
        if let Err(e) = Self::write_in_place(&entry.path, new_bytes) {
            rollback(&entry, &current);
            return Err(
                ApiError::new("internal", "Ecriture fichier source echouee, rollback")
                    .with_details(json!({ "cause": e.to_string(), "backup_name": backup_name })),
            );
        }
        let verified = std::fs::read(&entry.path)
            .map(|b| b == new_bytes && sha256_hex(&b) == new_sha)
            .unwrap_or(false);
        if !verified {
            rollback(&entry, &current);
            return Err(ApiError::new(
                "internal",
                "Verification fichier source echouee, rollback depuis .bak",
            )
            .with_details(json!({ "source_key": entry.key, "backup_name": backup_name })));
        }
        let entry_json = json!({
            "ts": crate::protocol::now_iso(), "id": command_id,
            "source_key": entry.key, "file_name": Self::file_name(&entry),
            "project_id": entry.project, "base_sha256": base_sha256,
            "new_sha256": new_sha, "backup_name": backup_name,
            "size": new_bytes.len(), "result": "ok",
            "source": "section Plans (Mathieux) via Eve Core",
            "applied_by": "eve-core-pc", "actor": actor });
        if let Err(e) = self.journal_append(&entry_json) {
            rollback(&entry, &current);
            return Err(e);
        }
        Ok(
            json!({ "source_key": entry.key, "file_name": Self::file_name(&entry),
            "display_path": entry.path.display().to_string(),
            "project_id": entry.project, "base_sha256": base_sha256,
            "new_sha256": new_sha, "sha256": new_sha, "backup_name": backup_name,
            "size": new_bytes.len(), "replayed": false, "executor": "eve-core-pc" }),
        )
    }
}
