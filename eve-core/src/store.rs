//! Store : journal append-only + projections (spec §9).
//! ÉCART DOCUMENTÉ étape 1 : rusqlite n'est pas une dépendance déjà disponible
//! dans le repo ; journal JSONL atomique + interface `Store` (même seam que le
//! futur SQLite WAL, §4). Le disque fait foi, la mémoire sert le push.
use crate::protocol::Envelope;
use serde_json::Value;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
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
