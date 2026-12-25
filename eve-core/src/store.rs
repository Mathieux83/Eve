//! Store : journal append-only + projections (spec §9).
//! ÉCART DOCUMENTÉ étape 1 : rusqlite n'est pas une dépendance déjà disponible
//! dans le repo ; journal JSONL atomique + interface `Store` (même seam que le
//! futur SQLite WAL, §4). Le disque fait foi, la mémoire sert le push.
use crate::protocol::Envelope;
use serde_json::Value;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub trait Store: Send + Sync {
    /// Ajoute un événement, retourne son seq monotone global.
    fn append(&self, env: &mut Envelope) -> Result<u64, String>;
    fn head_seq(&self) -> u64;
    /// Événements de seq > since, ordre croissant, borné par limit.
    fn replay(&self, since: u64, limit: usize) -> Vec<Envelope>;
    /// Plus petit seq encore rejouable (fenêtre de replay).
    fn oldest_seq(&self) -> u64;
    fn save_projection(&self, name: &str, value: &Value) -> Result<(), String>;
    fn load_projection(&self, name: &str) -> Option<Value>;
}

const REPLAY_WINDOW: usize = 10_000;

struct Inner {
    head: u64,
    ring: Vec<Envelope>,
}

pub struct JsonlStore {
    dir: PathBuf,
    inner: Mutex<Inner>,
}

impl JsonlStore {
    pub fn open(dir: PathBuf) -> Result<Self, String> {
        std::fs::create_dir_all(&dir).map_err(|e| format!("data dir: {e}"))?;
        let journal = dir.join("events.jsonl");
        let mut ring = Vec::new();
        let mut head = 0u64;
        if journal.exists() {
            let text = std::fs::read_to_string(&journal).map_err(|e| format!("journal: {e}"))?;
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                if let Ok(env) = serde_json::from_str::<Envelope>(line) {
                    if let Some(seq) = env.seq {
                        head = head.max(seq);
                        ring.push(env);
                    }
                }
            }
            if ring.len() > REPLAY_WINDOW {
                ring.drain(..ring.len() - REPLAY_WINDOW);
            }
        }
        Ok(Self {
            dir,
            inner: Mutex::new(Inner { head, ring }),
        })
    }
    fn journal_path(&self) -> PathBuf {
        self.dir.join("events.jsonl")
    }
}

impl Store for JsonlStore {
    fn append(&self, env: &mut Envelope) -> Result<u64, String> {
        let mut inner = self.inner.lock().unwrap();
        let seq = inner.head + 1;
        env.seq = Some(seq);
        let line = serde_json::to_string(env).map_err(|e| e.to_string())?;
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.journal_path())
            .map_err(|e| format!("journal open: {e}"))?;
        writeln!(f, "{line}").map_err(|e| format!("journal write: {e}"))?;
        f.sync_data().map_err(|e| format!("journal sync: {e}"))?;
        inner.head = seq;
        inner.ring.push(env.clone());
        if inner.ring.len() > REPLAY_WINDOW {
            let excess = inner.ring.len() - REPLAY_WINDOW;
            inner.ring.drain(..excess);
        }
        Ok(seq)
    }
    fn head_seq(&self) -> u64 {
        self.inner.lock().unwrap().head
    }
    fn replay(&self, since: u64, limit: usize) -> Vec<Envelope> {
        let inner = self.inner.lock().unwrap();
        inner
            .ring
            .iter()
            .filter(|e| e.seq.unwrap_or(0) > since)
            .take(limit)
            .cloned()
            .collect()
    }
    fn oldest_seq(&self) -> u64 {
        let inner = self.inner.lock().unwrap();
        inner
            .ring
            .first()
            .and_then(|e| e.seq)
            .unwrap_or(inner.head + 1)
    }
    fn save_projection(&self, name: &str, value: &Value) -> Result<(), String> {
        // Écriture atomique tmp + rename, jamais de projection tronquée.
        let tmp = self.dir.join(format!("{name}.json.tmp"));
        let dst = self.dir.join(format!("{name}.json"));
        std::fs::write(
            &tmp,
            serde_json::to_string(value).map_err(|e| e.to_string())?,
        )
        .map_err(|e| format!("projection write: {e}"))?;
        std::fs::rename(&tmp, &dst).map_err(|e| format!("projection rename: {e}"))
    }
    fn load_projection(&self, name: &str) -> Option<Value> {
        let text = std::fs::read_to_string(self.dir.join(format!("{name}.json"))).ok()?;
        serde_json::from_str(&text).ok()
    }
}

/// Store mémoire pour les tests (second adapter du seam, §4).
pub struct MemoryStore {
    inner: Mutex<Inner>,
    projections: Mutex<std::collections::HashMap<String, Value>>,
}
impl Default for MemoryStore {
    fn default() -> Self {
        Self {
            inner: Mutex::new(Inner {
                head: 0,
                ring: Vec::new(),
            }),
            projections: Mutex::default(),
        }
    }
}
impl Store for MemoryStore {
    fn append(&self, env: &mut Envelope) -> Result<u64, String> {
        let mut inner = self.inner.lock().unwrap();
        let seq = inner.head + 1;
        env.seq = Some(seq);
        inner.head = seq;
        inner.ring.push(env.clone());
        Ok(seq)
    }
    fn head_seq(&self) -> u64 {
        self.inner.lock().unwrap().head
    }
    fn replay(&self, since: u64, limit: usize) -> Vec<Envelope> {
        self.inner
            .lock()
            .unwrap()
            .ring
            .iter()
            .filter(|e| e.seq.unwrap_or(0) > since)
            .take(limit)
            .cloned()
            .collect()
    }
    fn oldest_seq(&self) -> u64 {
        let inner = self.inner.lock().unwrap();
        inner
            .ring
            .first()
            .and_then(|e| e.seq)
            .unwrap_or(inner.head + 1)
    }
    fn save_projection(&self, name: &str, value: &Value) -> Result<(), String> {
        self.projections
            .lock()
            .unwrap()
            .insert(name.into(), value.clone());
        Ok(())
    }
    fn load_projection(&self, name: &str) -> Option<Value> {
        self.projections.lock().unwrap().get(name).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Kind;
    fn env() -> Envelope {
        Envelope::new(
            Kind::Event,
            "sys.shadow_delta",
            "sys",
            "eve-core",
            serde_json::json!({}),
        )
    }
    #[test]
    fn seq_monotone_replay_projection() {
        let dir = std::env::temp_dir().join(format!("eve-core-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = JsonlStore::open(dir.clone()).unwrap();
        let (mut a, mut b) = (env(), env());
        assert_eq!(store.append(&mut a).unwrap(), 1);
        assert_eq!(store.append(&mut b).unwrap(), 2);
        assert_eq!(store.replay(1, 10).len(), 1);
        assert_eq!(store.oldest_seq(), 1);
        store
            .save_projection("shadow", &serde_json::json!({"n": 2}))
            .unwrap();
        // Réouverture : journal relu, seq repris, projection relue.
        let store2 = JsonlStore::open(dir.clone()).unwrap();
        assert_eq!(store2.head_seq(), 2);
        assert_eq!(store2.load_projection("shadow").unwrap()["n"], 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Étape 9 — seam migration SQLite WAL PRÉPARÉE, non branchée : rusqlite
/// n'est toujours pas une dépendance du repo (ajout = chantier séparé).
/// Schéma/pragmas figés ici pour que la migration future soit un adapter
/// derrière le trait `Store`, sans changement de protocole. La bascule
/// store fera partie de la bascule production (courte liste).
pub const SQLITE_WAL_PRAGMAS: &[&str] = &[
    "PRAGMA journal_mode=WAL;",
    "PRAGMA synchronous=NORMAL;",
    "PRAGMA foreign_keys=ON;",
    "PRAGMA busy_timeout=5000;",
];
pub const SQLITE_WAL_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS events (
  seq INTEGER PRIMARY KEY,
  ts TEXT NOT NULL,
  kind TEXT NOT NULL,
  type TEXT NOT NULL,
  channel TEXT NOT NULL,
  source TEXT NOT NULL,
  envelope_json TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS events_channel_seq ON events(channel, seq);
CREATE TABLE IF NOT EXISTS projections (
  name TEXT PRIMARY KEY,
  value_json TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
";

#[derive(Debug, Clone, PartialEq)]
pub struct JournalReport {
    pub events: u64,
    pub head_seq: u64,
    pub corrupt_lines: u64,
    pub bytes: u64,
    pub sha256_hex: String,
}

/// Vérifie le journal JSONL et en écrit une copie de sauvegarde SANS
/// écraser une cible existante, puis re-vérifie la copie (même sha256).
/// C'est l'étape « sans perte » avant toute migration SQLite : la source
/// n'est jamais modifiée. Refuse une cible dans le dossier source.
/// Chemin absolu resolu sans exiger l existence de la cible : plus profond
/// ancetre existant canonicalise (liens/jonctions suivis), puis composants
/// restants appliques lexicalement (. ignore, .. remonte).
fn resolved_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    let mut ancestor: &Path = &absolute;
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    while !ancestor.exists() {
        // components(), pas file_name() : un ancetre finissant par ..
        // (composant inexistant traverse, ex. src/nouveau/../copie.jsonl)
        // n'a pas de file_name ; le .. doit entrer dans le reste pour
        // etre resolu lexicalement plus bas, pas casser la remontee.
        match ancestor.components().next_back() {
            Some(Component::Normal(name)) => rest.push(name.to_os_string()),
            Some(Component::ParentDir) => rest.push("..".into()),
            Some(Component::CurDir) => rest.push(".".into()),
            _ => break,
        }
        match ancestor.parent() {
            Some(parent) => ancestor = parent,
            None => break,
        }
    }
    let mut resolved = ancestor
        .canonicalize()
        .unwrap_or_else(|_| ancestor.to_path_buf());
    for name in rest.iter().rev() {
        match Path::new(name).components().next() {
            Some(Component::ParentDir) => {
                resolved.pop();
            }
            Some(Component::CurDir) | None => {}
            _ => resolved.push(name),
        }
    }
    resolved
}

pub fn verify_and_backup_journal(src_dir: &Path, dst_file: &Path) -> Result<JournalReport, String> {
    use sha2::{Digest, Sha256};
    let src = src_dir.join("events.jsonl");
    let data = std::fs::read(&src).map_err(|e| format!("journal lecture: {e}"))?;
    let report = |bytes: &[u8]| -> JournalReport {
        let text = String::from_utf8_lossy(bytes);
        let (mut events, mut head, mut corrupt) = (0u64, 0u64, 0u64);
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            match serde_json::from_str::<Envelope>(line) {
                Ok(env) => {
                    events += 1;
                    head = head.max(env.seq.unwrap_or(0));
                }
                Err(_) => corrupt += 1,
            }
        }
        JournalReport {
            events,
            head_seq: head,
            corrupt_lines: corrupt,
            bytes: bytes.len() as u64,
            sha256_hex: format!("{:x}", Sha256::digest(bytes)),
        }
    };
    let before = report(&data);
    if before.corrupt_lines > 0 {
        return Err(format!(
            "journal corrompu: {} ligne(s) illisible(s), sauvegarde refusée avant analyse",
            before.corrupt_lines
        ));
    }
    let src_canon = src_dir.canonicalize().map_err(|e| e.to_string())?;
    // Cible resolue (ancetre canonicalise + reste lexical, .. compris) : la
    // source, ses sous-dossiers (crees ou non) et toute traversee qui y
    // retombe sont refuses avant la moindre creation.
    if resolved_path(dst_file).starts_with(&src_canon) {
        return Err("sauvegarde refusee dans le dossier source du journal".into());
    }
    if let Some(parent) = dst_file.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    // create_new : anti-ecrasement atomique (pas de fenetre exists -> write).
    use std::io::Write;
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dst_file)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                format!(
                    "sauvegarde refusee, cible existante: {}",
                    dst_file.display()
                )
            } else {
                format!("sauvegarde ecriture: {e}")
            }
        })?;
    out.write_all(&data)
        .map_err(|e| format!("sauvegarde ecriture: {e}"))?;
    drop(out);
    let copied = std::fs::read(dst_file).map_err(|e| e.to_string())?;
    let after = report(&copied);
    if after != before {
        return Err("sauvegarde non conforme: sha256/compteurs différents après copie".into());
    }
    Ok(before)
}

#[cfg(test)]
mod migration_tests {
    use super::*;
    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("eve-core-etape9-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    #[test]
    fn backup_journal_sans_perte_et_refus_ecrasement() {
        let src = tmp("src");
        let store = JsonlStore::open(src.clone()).unwrap();
        for i in 0..3 {
            let mut env = Envelope::new(
                crate::protocol::Kind::Event,
                "test.etape9",
                "sys",
                "test",
                serde_json::json!({"i": i}),
            );
            store.append(&mut env).unwrap();
        }
        drop(store);
        let dst = tmp("dst").join("events.backup.jsonl");
        let r = verify_and_backup_journal(&src, &dst).unwrap();
        assert_eq!((r.events, r.head_seq, r.corrupt_lines), (3, 3, 0));
        assert!(verify_and_backup_journal(&src, &dst).is_err()); // pas d'écrasement
        assert!(verify_and_backup_journal(&src, &src.join("copie.jsonl")).is_err());
        assert!(SQLITE_WAL_PRAGMAS
            .iter()
            .any(|p| p.contains("journal_mode=WAL")));
        assert!(SQLITE_WAL_SCHEMA.contains("CREATE TABLE IF NOT EXISTS events"));
    }
    fn src_valide(tag: &str) -> PathBuf {
        let src = tmp(tag);
        let store = JsonlStore::open(src.clone()).unwrap();
        let mut env = Envelope::new(
            crate::protocol::Kind::Event,
            "test.etape9",
            "sys",
            "test",
            serde_json::json!({"i": 1}),
        );
        store.append(&mut env).unwrap();
        drop(store);
        src
    }
    #[test]
    fn backup_refuse_sous_dossier_source_et_traversee() {
        let src = src_valide("src-sub");
        // Sous-dossier existant de la source.
        let sub = src.join("archive");
        std::fs::create_dir_all(&sub).unwrap();
        assert!(verify_and_backup_journal(&src, &sub.join("copie.jsonl")).is_err());
        assert!(!sub.join("copie.jsonl").exists());
        // Sous-dossier pas encore cree : refuse avant creation.
        let deep = src.join("nouveau").join("profond").join("copie.jsonl");
        assert!(verify_and_backup_journal(&src, &deep).is_err());
        assert!(!src.join("nouveau").exists());
        // Traversee .. qui retombe dans la source.
        let via = src
            .join("..")
            .join(src.file_name().unwrap())
            .join("copie.jsonl");
        assert!(verify_and_backup_journal(&src, &via).is_err());
        assert!(!src.join("copie.jsonl").exists());
    }
    #[test]
    fn backup_refuse_traversee_composant_inexistant() {
        let src = src_valide("src-traversee-inexistant");
        // src/nouveau inexistant : le .. doit quand meme etre resolu
        // lexicalement, cible refusee avant toute creation.
        let via = src.join("nouveau").join("..").join("copie.jsonl");
        assert!(verify_and_backup_journal(&src, &via).is_err());
        assert!(!src.join("nouveau").exists());
        assert!(!src.join("copie.jsonl").exists());
        // Meme traversee sous un ancetre absent : resolution lexicale du
        // .. (sur Windows, canonicalize masque le cas src existant).
        let absent = src.parent().unwrap().join("absent-traversee");
        let attendu = src
            .canonicalize()
            .unwrap()
            .parent()
            .unwrap()
            .join("absent-traversee")
            .join("copie.jsonl");
        assert_eq!(
            resolved_path(&absent.join("nouveau").join("..").join("copie.jsonl")),
            attendu
        );
        assert!(!absent.exists());
    }
    #[test]
    fn backup_cible_existante_contenu_preserve() {
        let src = src_valide("src-keep");
        let dst = tmp("dst-keep").join("events.backup.jsonl");
        std::fs::write(&dst, "ancien contenu\n").unwrap();
        assert!(verify_and_backup_journal(&src, &dst).is_err());
        assert_eq!(std::fs::read_to_string(&dst).unwrap(), "ancien contenu\n");
    }
    #[test]
    fn backup_refuse_journal_corrompu() {
        let src = tmp("corrupt");
        std::fs::write(src.join("events.jsonl"), "{pas du json\n").unwrap();
        assert!(verify_and_backup_journal(&src, &tmp("dst2").join("b.jsonl")).is_err());
    }
}
