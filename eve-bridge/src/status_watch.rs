//! Surveillance de `status-source.json` pour le push instantané.
//!
//! Choix : polling `stat` (mtime + taille + inode) toutes les 150 ms
//! plutôt que `notify`/inotify. Le fichier est réécrit par rename
//! atomique (tmp + mv sous flock) : un watch inotify posé sur le
//! fichier meurt à chaque rename (inode remplacé) et exigerait de
//! surveiller le répertoire parent avec réarmement. Un `stat` par
//! 150 ms coûte un syscall, survit au rename, ne rajoute aucune
//! dépendance, et borne le délai de détection à 150 ms (+ fenêtre de
//! coalescence de 200 ms : push < 1 s garanti en régime normal).
//!
//! Repli : si le `stat` échoue (fichier ou répertoire absent, erreur
//! d'E/S), le mode passe à `FallbackTick` et l'appelant repousse via
//! le tick historique de 5 s ; la transition est journalisée par la
//! tâche de surveillance. Si le fichier réapparaît, la surveillance
//! reprend automatiquement et le changement est signalé (push frais).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// Cadence de sondage du fichier en production.
pub const POLL_INTERVAL: Duration = Duration::from_millis(150);
/// Fenêtre de coalescence : des écritures espacées de moins de 200 ms
/// produisent un seul push (bord descendant : on attend 200 ms de
/// calme après la dernière écriture).
pub const DEBOUNCE_WINDOW: Duration = Duration::from_millis(200);
/// Plafond d'attente : sous écritures continues, un push part au plus
/// tard 800 ms après le premier changement en attente (pas de famine).
pub const MAX_PENDING: Duration = Duration::from_millis(800);
/// Heartbeat lent : surveillance saine mais aucun push depuis 10 s →
/// push d'un statut frais. Deux seuils de fraîcheur consommateurs
/// bornent cette valeur, et 10 s reste sous les deux avec marge :
/// (1) la console juge `status.json` périmé sur son mtime après 15 s
/// et `status.json` n'est réécrit que sur trame Status — à 20 s l'âge
/// atteignait ~20,2 s en idle, soit un badge « statut périmé » ~4 s
/// par cycle ; à 10 s (+ sondage/coalescence
/// ~0,35 s au pire) l'âge reste ≲ 10,4 s ; (2) le badge de
/// présence de repli de l'app lit le `generated_at` du statut
/// (seuil 30 s) quand le WS chat est déconnecté côté app ; sans
/// heartbeat il afficherait « Stale » après 30 s d'inactivité
/// alors que le bridge est vivant. Le push instantané sur
/// changement reste le chemin normal et réarme le heartbeat ; le
/// heartbeat ne remplace pas le tick de repli (surveillance
/// morte → tick 5 s).
pub const STATUS_HEARTBEAT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchMode {
    /// Surveillance active : les changements poussent immédiatement.
    Watching,
    /// Surveillance en échec : l'appelant doit pousser au tick 5 s.
    FallbackTick,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PollOutcome {
    Changed,
    Unchanged,
    Fallback,
}

/// Empreinte du fichier : mtime + taille + inode (l'inode capte le
/// rename atomique même à mtime et taille identiques).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: SystemTime,
    len: u64,
    inode: u64,
}

fn stamp_of(path: &Path) -> std::io::Result<FileStamp> {
    let meta = std::fs::metadata(path)?;
    #[cfg(unix)]
    let inode = {
        use std::os::unix::fs::MetadataExt as _;
        meta.ino()
    };
    #[cfg(not(unix))]
    let inode = 0;
    Ok(FileStamp {
        modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        len: meta.len(),
        inode,
    })
}

/// Surveillant testable : l'horloge est injectée (`poll_at`) pour des
/// tests de coalescence déterministes, sans sleep.
pub struct StatusWatcher {
    path: PathBuf,
    last_stamp: Option<FileStamp>,
    mode: WatchMode,
    debounce: Duration,
    max_pending: Duration,
    heartbeat: Duration,
    /// Dernier push émis (instantané, heartbeat) : ancre du heartbeat.
    last_push_at: Instant,
    /// Premier changement pas encore poussé.
    pending_since: Option<Instant>,
    /// Dernier changement observé (bord descendant de la coalescence).
    last_change_at: Option<Instant>,
}

impl StatusWatcher {
    #[cfg(test)]
    pub fn new(path: PathBuf) -> Self {
        Self::with_windows(path, DEBOUNCE_WINDOW, MAX_PENDING)
    }

    #[cfg(test)]
    pub fn with_windows(path: PathBuf, debounce: Duration, max_pending: Duration) -> Self {
        Self::with_windows_at(
            path,
            debounce,
            max_pending,
            STATUS_HEARTBEAT,
            Instant::now(),
        )
    }

    pub fn with_windows_at(
        path: PathBuf,
        debounce: Duration,
        max_pending: Duration,
        heartbeat: Duration,
        now: Instant,
    ) -> Self {
        // Empreinte initiale : un fichier présent démarre en
        // surveillance sans faux « changement » (le push de
        // (re)connexion couvre l'état initial) ; un fichier absent
        // démarre directement en repli tick.
        let (last_stamp, mode) = match stamp_of(&path) {
            Ok(stamp) => (Some(stamp), WatchMode::Watching),
            Err(_) => (None, WatchMode::FallbackTick),
        };
        Self {
            path,
            last_stamp,
            mode,
            debounce,
            max_pending,
            heartbeat,
            last_push_at: now,
            pending_since: None,
            last_change_at: None,
        }
    }

    pub fn mode(&self) -> WatchMode {
        self.mode
    }

    pub fn is_watching(&self) -> bool {
        self.mode == WatchMode::Watching
    }

    /// Un sondage : compare l'empreinte actuelle à la précédente.
    /// Échec du `stat` → repli (le tick 5 s prend le relais côté
    /// appelant) ; réapparition après un repli → reprise de la
    /// surveillance et changement signalé (l'état a pu bouger pendant
    /// l'absence).
    pub fn poll_at(&mut self, now: Instant) -> PollOutcome {
        match stamp_of(&self.path) {
            Ok(stamp) => {
                let was_fallback = self.mode == WatchMode::FallbackTick;
                self.mode = WatchMode::Watching;
                if was_fallback || self.last_stamp != Some(stamp) {
                    self.last_stamp = Some(stamp);
                    if self.pending_since.is_none() {
                        self.pending_since = Some(now);
                    }
                    self.last_change_at = Some(now);
                    PollOutcome::Changed
                } else {
                    PollOutcome::Unchanged
                }
            }
            Err(_) => {
                self.mode = WatchMode::FallbackTick;
                self.last_stamp = None;
                // Le tick de repli poussera l'état courant : aucun
                // push coalescé en attente ne doit survivre au repli.
                self.pending_since = None;
                self.last_change_at = None;
                PollOutcome::Fallback
            }
        }
    }

    /// Vrai si un push coalescé doit partir à `now` : 200 ms de calme
    /// après le dernier changement, ou plafond de 800 ms depuis le
    /// premier changement en attente (écritures continues).
    pub fn flush_due(&self, now: Instant) -> bool {
        let (Some(since), Some(last)) = (self.pending_since, self.last_change_at) else {
            return false;
        };
        now.saturating_duration_since(last) >= self.debounce
            || now.saturating_duration_since(since) >= self.max_pending
    }

    /// Consomme le push en attente ; vrai exactement une fois par
    /// rafale coalescée.
    pub fn take_flush(&mut self) -> bool {
        if self.pending_since.is_some() {
            self.pending_since = None;
            self.last_change_at = None;
            true
        } else {
            false
        }
    }

    /// Enregistre un push émis : réarme le heartbeat.
    pub fn note_push(&mut self, now: Instant) {
        self.last_push_at = now;
    }

    /// Vrai si un heartbeat doit partir à `now` : surveillance saine,
    /// aucun push depuis `heartbeat`, et aucun flush coalescé en
    /// attente (celui-ci partira sous 800 ms et réarmera). En repli,
    /// le tick 5 s pousse : jamais de heartbeat.
    pub fn heartbeat_due(&self, now: Instant) -> bool {
        self.mode == WatchMode::Watching
            && self.pending_since.is_none()
            && now.saturating_duration_since(self.last_push_at) >= self.heartbeat
    }

    /// Consomme le heartbeat dû et le réarme ; vrai une fois par période.
    pub fn take_heartbeat(&mut self, now: Instant) -> bool {
        if self.heartbeat_due(now) {
            self.last_push_at = now;
            true
        } else {
            false
        }
    }
}

/// Porte de repli côté boucle daemon (T17, finding bloquant des
/// reviews) : si la tâche de surveillance meurt (panic, abort), son
/// sender tombe et `changed()` renvoie `Err`. La porte bascule alors
/// `healthy` à false, désactive la branche status du `select!` et
/// rend la main au tick 5 s — sans casser la connexion WS (pas de
/// boucle de reconnexion, pas de présence qui flap). Le critère 3 du
/// ticket (« erreur du mécanisme de surveillance → retour au tick
/// 5 s ») couvre aussi la mort de la tâche elle-même.
pub struct StatusGate {
    watcher_alive: bool,
}

impl StatusGate {
    pub fn new() -> Self {
        Self {
            watcher_alive: true,
        }
    }

    /// Branche `status_rx.changed()` du select! : active tant que la
    /// tâche vit ; désactivée (future jamais prête) après sa mort.
    pub fn branch_enabled(&self) -> bool {
        self.watcher_alive
    }

    /// Canal fermé = tâche morte : repli tick immédiat.
    pub fn on_watcher_channel_closed(&mut self, healthy: &AtomicBool) {
        self.watcher_alive = false;
        healthy.store(false, Ordering::Relaxed);
    }

    /// Le tick 5 s pousse si la surveillance est en échec OU si la
    /// tâche est morte.
    pub fn tick_should_push(&self, healthy: &AtomicBool) -> bool {
        !self.watcher_alive || !healthy.load(Ordering::Relaxed)
    }
}

impl Default for StatusGate {
    fn default() -> Self {
        Self::new()
    }
}

/// Tâche de surveillance : sonde le fichier, journalise les
/// transitions de mode, publie l'état de santé (`healthy`) et notifie
/// chaque push coalescé sur `tx` (compteur monotone). Vit hors de la
/// boucle de reconnexion WS : elle survit aux reconnexions.
pub async fn run_status_watcher(
    path: PathBuf,
    tx: tokio::sync::watch::Sender<u64>,
    healthy: Arc<AtomicBool>,
    poll_interval: Duration,
    debounce: Duration,
    max_pending: Duration,
    heartbeat: Duration,
) {
    let mut watcher = StatusWatcher::with_windows_at(
        path.clone(),
        debounce,
        max_pending,
        heartbeat,
        Instant::now(),
    );
    healthy.store(watcher.is_watching(), Ordering::Relaxed);
    if watcher.is_watching() {
        eprintln!(
            "daemon: status watch active on {} (poll {} ms, coalescence {} ms)",
            path.display(),
            poll_interval.as_millis(),
            debounce.as_millis()
        );
    } else {
        eprintln!(
            "daemon: status watch unavailable on {} at startup, fallback to 5 s tick",
            path.display()
        );
    }
    let mut prev_mode = watcher.mode();
    loop {
        tokio::time::sleep(poll_interval).await;
        let now = Instant::now();
        watcher.poll_at(now);
        let mode = watcher.mode();
        if mode != prev_mode {
            match mode {
                WatchMode::Watching => {
                    eprintln!(
                        "daemon: status watch recovered on {}, instant push resumed",
                        path.display()
                    )
                }
                WatchMode::FallbackTick => {
                    eprintln!(
                        "daemon: status watch failed on {}, fallback to 5 s tick",
                        path.display()
                    )
                }
            }
            prev_mode = mode;
        }
        healthy.store(watcher.is_watching(), Ordering::Relaxed);
        if watcher.flush_due(now) && watcher.take_flush() {
            watcher.note_push(now);
            tx.send_modify(|v| *v = v.wrapping_add(1));
        } else if watcher.take_heartbeat(now) {
            // Surveillance saine mais silence ≥ heartbeat : statut
            // frais pour le badge de présence de repli de l'app.
            tx.send_modify(|v| *v = v.wrapping_add(1));
        }
        if tx.is_closed() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_atomic(path: &Path, content: &str) {
        let tmp = path.with_extension("tmp-test");
        std::fs::write(&tmp, content).unwrap();
        std::fs::rename(&tmp, path).unwrap();
    }

    #[test]
    fn modification_du_fichier_produit_un_push_sous_une_seconde() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status-source.json");
        std::fs::write(&path, "{\"agents\":[]}").unwrap();
        let mut w = StatusWatcher::new(path.clone());
        assert_eq!(w.mode(), WatchMode::Watching);
        let t0 = Instant::now();
        write_atomic(&path, "{\"agents\":[{\"name\":\"Agent Test T17\"}]}");
        assert_eq!(w.poll_at(t0), PollOutcome::Changed);
        // Pas de push immédiat dans la fenêtre de coalescence…
        assert!(!w.flush_due(t0 + Duration::from_millis(100)));
        // …mais un push dû bien avant 1 s après l'écriture.
        assert!(w.flush_due(t0 + Duration::from_millis(201)));
        assert!(w.take_flush());
        assert!(!w.take_flush(), "un seul push par changement");
    }

    #[test]
    fn ecritures_rapprochees_coalescees_en_un_seul_push() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status-source.json");
        std::fs::write(&path, "v0").unwrap();
        let mut w = StatusWatcher::new(path.clone());
        let t0 = Instant::now();
        // 5 écritures espacées de 50 ms (< fenêtre de 200 ms).
        for i in 1..=5u64 {
            write_atomic(&path, &format!("v{i}-{}", "x".repeat(i as usize)));
            let t = t0 + Duration::from_millis(50 * (i - 1));
            assert_eq!(w.poll_at(t), PollOutcome::Changed, "écriture {i}");
            assert!(!w.flush_due(t), "aucun push pendant la rafale");
        }
        let last = t0 + Duration::from_millis(200);
        assert!(!w.flush_due(last + Duration::from_millis(199)));
        assert!(w.flush_due(last + Duration::from_millis(200)));
        assert!(w.take_flush(), "exactement un push pour la rafale");
        assert!(!w.take_flush());
        assert!(!w.flush_due(last + Duration::from_secs(5)));
    }

    #[test]
    fn fichier_absent_mode_repli_tick() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status-source.json");
        let mut w = StatusWatcher::new(path);
        assert_eq!(w.mode(), WatchMode::FallbackTick);
        assert!(!w.is_watching());
        assert_eq!(w.poll_at(Instant::now()), PollOutcome::Fallback);
        assert!(!w.flush_due(Instant::now() + Duration::from_secs(10)));
    }

    #[test]
    fn repertoire_absent_mode_repli_tick() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("sous-repertoire-absent")
            .join("status-source.json");
        let mut w = StatusWatcher::new(path);
        assert_eq!(w.mode(), WatchMode::FallbackTick);
        assert_eq!(w.poll_at(Instant::now()), PollOutcome::Fallback);
    }

    #[test]
    fn reapparition_du_fichier_reprend_la_surveillance() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status-source.json");
        let mut w = StatusWatcher::new(path.clone());
        assert_eq!(w.mode(), WatchMode::FallbackTick);
        let t0 = Instant::now();
        std::fs::write(&path, "{\"agents\":[]}").unwrap();
        assert_eq!(w.poll_at(t0), PollOutcome::Changed);
        assert_eq!(w.mode(), WatchMode::Watching);
        assert!(w.flush_due(t0 + DEBOUNCE_WINDOW));
        assert!(w.take_flush());
    }

    #[test]
    fn fichier_inchange_aucun_push() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status-source.json");
        std::fs::write(&path, "{\"agents\":[]}").unwrap();
        let mut w = StatusWatcher::new(path);
        let t0 = Instant::now();
        assert_eq!(w.poll_at(t0), PollOutcome::Unchanged);
        assert_eq!(
            w.poll_at(t0 + Duration::from_secs(2)),
            PollOutcome::Unchanged
        );
        assert!(!w.flush_due(t0 + Duration::from_secs(10)));
        assert!(!w.take_flush());
    }

    #[test]
    fn rename_atomique_meme_taille_detecte() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status-source.json");
        std::fs::write(&path, "{\"agents\":[1]}").unwrap();
        let mut w = StatusWatcher::new(path.clone());
        let t0 = Instant::now();
        // Même longueur, contenu différent, nouvel inode (rename).
        write_atomic(&path, "{\"agents\":[2]}");
        assert_eq!(w.poll_at(t0), PollOutcome::Changed);
    }

    #[test]
    fn disparition_du_fichier_bascule_en_repli() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status-source.json");
        std::fs::write(&path, "{\"agents\":[]}").unwrap();
        let mut w = StatusWatcher::new(path.clone());
        assert_eq!(w.mode(), WatchMode::Watching);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(w.poll_at(Instant::now()), PollOutcome::Fallback);
        assert_eq!(w.mode(), WatchMode::FallbackTick);
    }

    #[test]
    fn ecritures_continues_push_plafonne_sans_famine() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status-source.json");
        std::fs::write(&path, "v0").unwrap();
        let mut w = StatusWatcher::new(path.clone());
        let t0 = Instant::now();
        // Écriture toutes les 150 ms : la fenêtre de calme de 200 ms
        // n'est jamais atteinte, le plafond de 800 ms doit flusher.
        let mut flushed_at = None;
        for i in 1..=10u64 {
            write_atomic(&path, &format!("v{i}-{}", "y".repeat(i as usize)));
            let t = t0 + Duration::from_millis(150 * (i - 1));
            assert_eq!(w.poll_at(t), PollOutcome::Changed);
            if w.flush_due(t) {
                flushed_at = Some(t);
                break;
            }
        }
        let flushed_at = flushed_at.expect("un push doit partir malgré les écritures continues");
        assert!(flushed_at <= t0 + MAX_PENDING + Duration::from_millis(150));
        assert!(w.take_flush());
    }

    #[tokio::test]
    async fn tache_de_surveillance_pousse_en_moins_d_une_seconde() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status-source.json");
        std::fs::write(&path, "{\"agents\":[]}").unwrap();
        let (tx, mut rx) = tokio::sync::watch::channel(0u64);
        let healthy = Arc::new(AtomicBool::new(false));
        let task = tokio::spawn(run_status_watcher(
            path.clone(),
            tx,
            healthy.clone(),
            Duration::from_millis(20),
            Duration::from_millis(30),
            Duration::from_millis(100),
            Duration::from_secs(60),
        ));
        // Attendre la santé en boucle bornée (pas d'assert après un
        // délai fixe : robuste sous charge), puis un cycle de sondage
        // pour l'empreinte initiale.
        attendre_sain_borne(&healthy, Duration::from_secs(2)).await;
        tokio::time::sleep(Duration::from_millis(60)).await;
        let t0 = Instant::now();
        write_atomic(&path, "{\"agents\":[{\"name\":\"Agent Test T17\"}]}");
        tokio::time::timeout(Duration::from_secs(1), rx.changed())
            .await
            .expect("push reçu sous 1 s")
            .unwrap();
        assert!(
            t0.elapsed() < Duration::from_secs(1),
            "délai {:?}",
            t0.elapsed()
        );
        assert_eq!(*rx.borrow_and_update(), 1);
        task.abort();
    }

    // ---- T17 correctifs (reviews Spec/Standards) ----

    async fn attendre_sain_borne(healthy: &AtomicBool, borne: Duration) {
        let debut = Instant::now();
        while !healthy.load(Ordering::Relaxed) {
            assert!(
                debut.elapsed() < borne,
                "surveillance jamais saine après {:?}",
                borne
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn mort_du_watcher_bascule_en_repli_tick_sans_casser_la_boucle() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status-source.json");
        std::fs::write(&path, "{\"agents\":[]}").unwrap();
        let (tx, mut rx) = tokio::sync::watch::channel(0u64);
        let healthy = Arc::new(AtomicBool::new(false));
        let task = tokio::spawn(run_status_watcher(
            path.clone(),
            tx,
            healthy.clone(),
            Duration::from_millis(20),
            Duration::from_millis(30),
            Duration::from_millis(100),
            Duration::from_secs(60),
        ));
        attendre_sain_borne(&healthy, Duration::from_secs(2)).await;
        let mut gate = StatusGate::new();
        assert!(gate.branch_enabled());
        assert!(!gate.tick_should_push(&healthy), "sain : tick muet");
        // Mort de la tâche (panic simulé par abort) : le sender tombe.
        task.abort();
        let _ = task.await;
        // Le canal fermé doit être détecté comme une mort du watcher…
        assert!(
            rx.changed().await.is_err(),
            "canal fermé après mort de la tâche"
        );
        gate.on_watcher_channel_closed(&healthy);
        // …healthy retombe à false (pas figé à true)…
        assert!(
            !healthy.load(Ordering::Relaxed),
            "healthy=false après mort du watcher"
        );
        // …la branche status est désactivée et le tick reprend les push.
        assert!(!gate.branch_enabled());
        assert!(
            gate.tick_should_push(&healthy),
            "le tick 5 s reprend le relais"
        );
        // Mini-boucle mimant le select! du daemon : le tick pousse, la
        // boucle ne casse pas (pas de break/reconnexion).
        let mut tick = tokio::time::interval(Duration::from_millis(50));
        let mut pushes_tick = 0u32;
        let boucle = tokio::time::timeout(Duration::from_millis(220), async {
            loop {
                tokio::select! {
                    changed = rx.changed(), if gate.branch_enabled() => {
                        if changed.is_err() {
                            gate.on_watcher_channel_closed(&healthy);
                        }
                    }
                    _ = tick.tick() => {
                        if gate.tick_should_push(&healthy) {
                            pushes_tick += 1;
                        }
                    }
                }
            }
        })
        .await;
        assert!(boucle.is_err(), "la boucle survit (timeout, pas de break)");
        assert!(
            pushes_tick >= 2,
            "push émis par le chemin tick : {pushes_tick}"
        );
    }

    #[test]
    fn heartbeat_apres_10s_sans_changement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status-source.json");
        std::fs::write(&path, "{\"agents\":[]}").unwrap();
        let t0 = Instant::now();
        let mut w = StatusWatcher::with_windows_at(
            path,
            DEBOUNCE_WINDOW,
            MAX_PENDING,
            STATUS_HEARTBEAT,
            t0,
        );
        // 10 s : sous le seuil mtime de la web console PC (15 s) et
        // sous le seuil generated_at de l'app (30 s), avec marge.
        assert_eq!(STATUS_HEARTBEAT, Duration::from_secs(10));
        assert_eq!(w.poll_at(t0), PollOutcome::Unchanged);
        assert!(!w.heartbeat_due(t0 + STATUS_HEARTBEAT - Duration::from_millis(1)));
        assert!(w.heartbeat_due(t0 + STATUS_HEARTBEAT));
        assert!(w.take_heartbeat(t0 + STATUS_HEARTBEAT), "un push heartbeat");
        assert!(!w.take_heartbeat(t0 + STATUS_HEARTBEAT + Duration::from_millis(100)));
        assert!(
            w.take_heartbeat(t0 + STATUS_HEARTBEAT * 2),
            "réarmé : nouveau heartbeat à +20 s"
        );
    }

    #[test]
    fn changement_rearme_le_heartbeat() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status-source.json");
        std::fs::write(&path, "v0").unwrap();
        let t0 = Instant::now();
        let mut w = StatusWatcher::with_windows_at(
            path.clone(),
            DEBOUNCE_WINDOW,
            MAX_PENDING,
            STATUS_HEARTBEAT,
            t0,
        );
        // Changement 1 s avant l'échéance heartbeat, push coalescé
        // DEBOUNCE_WINDOW plus tard.
        write_atomic(&path, "v1-plus-long");
        let t_change = t0 + STATUS_HEARTBEAT - Duration::from_secs(1);
        assert_eq!(w.poll_at(t_change), PollOutcome::Changed);
        let t_push = t_change + DEBOUNCE_WINDOW;
        assert!(w.flush_due(t_push));
        assert!(w.take_flush());
        w.note_push(t_push);
        // Pas de heartbeat à l'ancienne échéance (push récent), ni
        // avant t_push + STATUS_HEARTBEAT.
        assert!(!w.heartbeat_due(t0 + STATUS_HEARTBEAT));
        assert!(!w.heartbeat_due(t_push + STATUS_HEARTBEAT - Duration::from_millis(1)));
        assert!(w.heartbeat_due(t_push + STATUS_HEARTBEAT));
    }

    #[test]
    fn heartbeat_inactif_en_repli_et_si_flush_en_attente() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status-source.json");
        let t0 = Instant::now();
        // Fichier absent : repli tick, jamais de heartbeat (le tick pousse).
        let mut w = StatusWatcher::with_windows_at(
            path.clone(),
            DEBOUNCE_WINDOW,
            MAX_PENDING,
            STATUS_HEARTBEAT,
            t0,
        );
        assert_eq!(w.mode(), WatchMode::FallbackTick);
        assert!(!w.heartbeat_due(t0 + STATUS_HEARTBEAT * 12));
        assert!(!w.take_heartbeat(t0 + STATUS_HEARTBEAT * 12));
        // Flush en attente : le push coalescé partira, pas de doublon heartbeat.
        std::fs::write(&path, "v0").unwrap();
        assert_eq!(w.poll_at(t0), PollOutcome::Changed);
        assert!(w.take_flush());
        w.note_push(t0);
        write_atomic(&path, "v1-plus-long");
        // Bien après l'échéance heartbeat : sans le flush en attente,
        // un heartbeat serait dû.
        let t_late = t0 + STATUS_HEARTBEAT * 2 + Duration::from_secs(5);
        assert_eq!(w.poll_at(t_late), PollOutcome::Changed);
        assert!(
            !w.heartbeat_due(t_late),
            "flush en attente : heartbeat différé"
        );
        assert!(w.flush_due(t_late + DEBOUNCE_WINDOW));
        assert!(w.take_flush());
        w.note_push(t_late + DEBOUNCE_WINDOW);
        assert!(!w.heartbeat_due(t_late + DEBOUNCE_WINDOW + Duration::from_secs(1)));
    }

    #[test]
    fn flush_due_horloge_recul_ne_panique_pas() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status-source.json");
        std::fs::write(&path, "v0").unwrap();
        let mut w = StatusWatcher::new(path.clone());
        let t0 = Instant::now();
        write_atomic(&path, "v1-plus-long");
        assert_eq!(
            w.poll_at(t0 + Duration::from_secs(10)),
            PollOutcome::Changed
        );
        // Horloge injectée en recul : saturating, pas de panic, pas de push.
        assert!(!w.flush_due(t0));
    }

    #[tokio::test]
    async fn tache_constantes_production_push_sous_une_seconde() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status-source.json");
        std::fs::write(&path, "{\"agents\":[]}").unwrap();
        let (tx, mut rx) = tokio::sync::watch::channel(0u64);
        let healthy = Arc::new(AtomicBool::new(false));
        let task = tokio::spawn(run_status_watcher(
            path.clone(),
            tx,
            healthy.clone(),
            POLL_INTERVAL,
            DEBOUNCE_WINDOW,
            MAX_PENDING,
            STATUS_HEARTBEAT,
        ));
        attendre_sain_borne(&healthy, Duration::from_secs(2)).await;
        // Laisser passer au moins un cycle de sondage (empreinte posée).
        tokio::time::sleep(POLL_INTERVAL * 2).await;
        let t0 = Instant::now();
        write_atomic(&path, "{\"agents\":[{\"name\":\"Agent Test T17\"}]}");
        tokio::time::timeout(Duration::from_secs(1), rx.changed())
            .await
            .expect("push reçu sous 1 s aux constantes de production")
            .unwrap();
        assert!(
            t0.elapsed() < Duration::from_secs(1),
            "délai {:?}",
            t0.elapsed()
        );
        task.abort();
    }
}
