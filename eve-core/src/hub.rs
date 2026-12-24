//! Hub (§4, §5.3) : séquençage global, journal, replay, backpressure,
//! coalescing 150 ms dernier-état-gagne (état final et statuts jamais perdus :
//! un événement non coalescé flush d'abord le pending de sa clé).
use crate::protocol::{Envelope, Kind};
use crate::store::Store;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

pub const COALESCE_MS: u64 = 150;
const CLIENT_QUEUE: usize = 256;

pub struct Subscription {
    pub id: u64,
    pub rx: mpsc::Receiver<Envelope>,
}

struct Sub {
    channels: Vec<String>,
    tx: mpsc::Sender<Envelope>,
}

pub struct Hub {
    store: Arc<dyn Store>,
    subs: Mutex<HashMap<u64, Sub>>,
    next_sub: Mutex<u64>,
    pending: Mutex<HashMap<String, Envelope>>,
    /// Snapshots éphémères coalescés (monitoring) : jamais journalisés,
    /// seq reste None, aucun replay possible ni souhaité.
    pending_ephemeral: Mutex<HashMap<String, Envelope>>,
}

impl Hub {
    pub fn new(store: Arc<dyn Store>) -> Arc<Self> {
        Arc::new(Self {
            store,
            subs: Mutex::new(HashMap::new()),
            next_sub: Mutex::new(1),
            pending: Mutex::new(HashMap::new()),
            pending_ephemeral: Mutex::new(HashMap::new()),
        })
    }
    pub fn head_seq(&self) -> u64 {
        self.store.head_seq()
    }
    pub fn oldest_seq(&self) -> u64 {
        self.store.oldest_seq()
    }
    pub fn store(&self) -> &Arc<dyn Store> {
        &self.store
    }

    pub fn subscribe(&self, channels: Vec<String>) -> Subscription {
        let (tx, rx) = mpsc::channel(CLIENT_QUEUE);
        let mut next = self.next_sub.lock().unwrap();
        let id = *next;
        *next += 1;
        self.subs.lock().unwrap().insert(id, Sub { channels, tx });
        Subscription { id, rx }
    }
    pub fn unsubscribe(&self, id: u64) {
        self.subs.lock().unwrap().remove(&id);
    }
    pub fn subscriber_count(&self) -> usize {
        self.subs.lock().unwrap().len()
    }
    /// Au moins un abonné sur ce canal (collecte monitoring à la demande).
    pub fn has_channel_subscribers(&self, channel: &str) -> bool {
        self.subs
            .lock()
            .unwrap()
            .values()
            .any(|sub| sub.channels.iter().any(|c| c == channel))
    }

    fn fanout(&self, env: &Envelope) {
        let mut subs = self.subs.lock().unwrap();
        // File pleine = slow_consumer : on retire l'abonné, il resynchronisera (§5.3).
        subs.retain(|_, sub| {
            if !sub.channels.iter().any(|c| c == &env.channel) {
                return true;
            }
            sub.tx.try_send(env.clone()).is_ok()
        });
    }

    /// Publie un événement : journal d'abord (seq), puis push immédiat.
    pub fn publish(&self, mut env: Envelope) -> Result<u64, String> {
        // Un état final/statut ne doit jamais être doublé par un pending plus vieux.
        self.pending.lock().unwrap().remove(&coalesce_key(&env));
        let seq = self.store.append(&mut env)?;
        self.fanout(&env);
        Ok(seq)
    }

    /// Publie en coalescing 150 ms : dernier état gagne par clé, flush périodique.
    pub fn publish_coalesced(&self, env: Envelope) {
        self.pending.lock().unwrap().insert(coalesce_key(&env), env);
    }

    /// Snapshot éphémère coalescé 150 ms (dernier état gagne) : push aux
    /// abonnés du canal sans journalisation ni seq (monitoring point 3.1).
    pub fn publish_coalesced_ephemeral(&self, env: Envelope) {
        self.pending_ephemeral
            .lock()
            .unwrap()
            .insert(coalesce_key(&env), env);
    }

    /// Flush des pending journalisés et éphémères (tâche coalescer 150 ms).
    /// Retourne le nombre d'événements poussés.
    pub fn flush_coalesced(&self) -> usize {
        let pending: Vec<Envelope> = self
            .pending
            .lock()
            .unwrap()
            .drain()
            .map(|(_, v)| v)
            .collect();
        let ephemeral: Vec<Envelope> = self
            .pending_ephemeral
            .lock()
            .unwrap()
            .drain()
            .map(|(_, v)| v)
            .collect();
        let mut n = 0;
        for mut env in pending {
            match self.store.append(&mut env) {
                Ok(_) => {
                    self.fanout(&env);
                    n += 1;
                }
                // Jamais avalée : événement perdu dit dans le log Core
                // (type/canal seulement, jamais le payload).
                Err(e) => eprintln!(
                    "[eve-core hub] append {} ({}) échoué, événement non poussé : {e}",
                    env.typ, env.channel
                ),
            }
        }
        for env in ephemeral {
            self.fanout(&env);
            n += 1;
        }
        n
    }

    /// Replay depuis last_seq ; `None` si hors fenêtre -> snapshot imposé (§5.3).
    pub fn replay(&self, since: u64) -> Option<Vec<Envelope>> {
        if since == 0 || since >= self.head_seq() {
            return Some(Vec::new());
        }
        if since + 1 < self.oldest_seq() {
            return None;
        }
        Some(self.store.replay(since, 1000))
    }

    pub fn event(&self, typ: &str, channel: &str, payload: Value) -> Envelope {
        Envelope::new(Kind::Event, typ, channel, "eve-core", payload)
    }
}

fn coalesce_key(env: &Envelope) -> String {
    // Clé par entité si payload.coalesce_key présent (carte agent) : un événement
    // immédiat (statut, état final) purge le pending progression de la même
    // entité, donc aucun état vieux ne peut écraser l'état final (§10.4).
    if let Some(k) = env.payload.get("coalesce_key").and_then(|v| v.as_str()) {
        if !k.is_empty() {
            return format!("{}:{}", env.channel, k);
        }
    }
    format!("{}:{}", env.channel, env.typ)
}

/// Tâche coalescer : flush toutes les 150 ms (§10.4).
pub fn spawn_coalescer(hub: Arc<Hub>) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_millis(COALESCE_MS));
        loop {
            tick.tick().await;
            hub.flush_coalesced();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::MemoryStore;
    #[tokio::test]
    async fn publish_seq_push_et_canal() {
        let hub = Hub::new(Arc::new(MemoryStore::default()));
        let mut sub = hub.subscribe(vec!["sys".into()]);
        let seq = hub
            .publish(hub.event("sys.presence_changed", "sys", serde_json::json!({})))
            .unwrap();
        assert_eq!(seq, 1);
        let got = sub.rx.recv().await.unwrap();
        assert_eq!(got.seq, Some(1));
        // Canal non abonné : rien reçu.
        hub.publish(hub.event("agents.updated", "agents", serde_json::json!({})))
            .unwrap();
        assert!(sub.rx.try_recv().is_err());
    }
    #[tokio::test]
    async fn coalescing_dernier_etat_gagne() {
        let hub = Hub::new(Arc::new(MemoryStore::default()));
        let mut sub = hub.subscribe(vec!["sys".into()]);
        for n in 1..=5 {
            hub.publish_coalesced(hub.event(
                "sys.shadow_delta",
                "sys",
                serde_json::json!({"n": n}),
            ));
        }
        assert_eq!(hub.flush_coalesced(), 1);
        let got = sub.rx.recv().await.unwrap();
        assert_eq!(got.payload["n"], 5);
        assert!(sub.rx.try_recv().is_err());
    }
    #[tokio::test]
    async fn statut_immediat_purge_pending_progression_meme_entite() {
        let hub = Hub::new(Arc::new(MemoryStore::default()));
        let mut sub = hub.subscribe(vec!["agents".into()]);
        hub.publish_coalesced(hub.event(
            "agents.progress_changed",
            "agents",
            serde_json::json!({"coalesce_key": "agent-1", "pct": 40}),
        ));
        hub.publish(hub.event(
            "agents.status_changed",
            "agents",
            serde_json::json!({"coalesce_key": "agent-1", "status": "blocked", "pct": 40}),
        ))
        .unwrap();
        assert_eq!(hub.flush_coalesced(), 0); // rien de vieux après le statut
        let got = sub.rx.recv().await.unwrap();
        assert_eq!(got.typ, "agents.status_changed");
        assert!(sub.rx.try_recv().is_err());
    }
    #[tokio::test]
    async fn ephemere_coalesce_sans_journal_ni_seq() {
        let hub = Hub::new(Arc::new(MemoryStore::default()));
        assert!(!hub.has_channel_subscribers("monitor"));
        let mut sub = hub.subscribe(vec!["monitor".into()]);
        assert!(hub.has_channel_subscribers("monitor"));
        assert!(!hub.has_channel_subscribers("agents"));
        for n in 1..=3 {
            hub.publish_coalesced_ephemeral(hub.event(
                "monitor.pc_snapshot",
                "monitor",
                serde_json::json!({"n": n}),
            ));
        }
        assert_eq!(hub.flush_coalesced(), 1);
        let got = sub.rx.recv().await.unwrap();
        assert_eq!(got.payload["n"], 3);
        assert_eq!(got.seq, None);
        assert_eq!(hub.head_seq(), 0); // rien au journal
        hub.unsubscribe(sub.id);
        assert!(!hub.has_channel_subscribers("monitor"));
    }
    #[tokio::test]
    async fn replay_et_hors_fenetre() {
        let hub = Hub::new(Arc::new(MemoryStore::default()));
        for _ in 0..3 {
            hub.publish(hub.event("sys.shadow_delta", "sys", serde_json::json!({})))
                .unwrap();
        }
        assert_eq!(hub.replay(1).unwrap().len(), 2);
        assert_eq!(hub.replay(3).unwrap().len(), 0);
    }

    struct FailingStore;
    impl Store for FailingStore {
        fn append(&self, _env: &mut Envelope) -> Result<u64, String> {
            Err("journal indisponible (test)".into())
        }
        fn head_seq(&self) -> u64 {
            0
        }
        fn replay(&self, _since: u64, _limit: usize) -> Vec<Envelope> {
            vec![]
        }
        fn oldest_seq(&self) -> u64 {
            1
        }
        fn save_projection(&self, _n: &str, _v: &Value) -> Result<(), String> {
            Ok(())
        }
        fn load_projection(&self, _n: &str) -> Option<Value> {
            None
        }
    }
    #[tokio::test]
    async fn flush_append_en_erreur_ne_pousse_rien_et_compte_zero() {
        let hub = Hub::new(Arc::new(FailingStore));
        let mut sub = hub.subscribe(vec!["sys".into()]);
        hub.publish_coalesced(hub.event("sys.shadow_delta", "sys", serde_json::json!({"n": 1})));
        assert_eq!(
            hub.flush_coalesced(),
            0,
            "append échoué = rien de poussé, compté honnêtement"
        );
        assert!(sub.rx.try_recv().is_err());
    }
}
