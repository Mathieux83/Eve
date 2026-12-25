//! Exécution `eve_command` sur la machine de l'agent.
//!
//! Frontière de confiance : le serveur PC ne relaie un `eve_command`
//! que depuis un Client authentifié (token + tailnet) ; le bridge
//! n'exécute que des trames reçues du serveur sur sa connexion WS.
//! La commande tourne avec les droits du daemon,
//! en `bash -lc` (login shell) non interactif, cwd `EVE_HOME_DIR`, PATH
//! augmenté (même liste que les sondes d'outils), stdin fermé, sans
//! élévation. Sorties plafonnées : stdout ≤ 16 Kio, stderr ≤ 4 Kio,
//! troncature sur frontière de caractère UTF-8.
//! Aucun contenu (cmd, stdout, stderr) n'est journalisé : seuls
//! l'id, l'exit et la durée le sont (côté main.rs).

use std::collections::HashMap;
use std::sync::{Condvar, Mutex};
use std::time::Duration;
/// Plafond de capture stdout (spec §F3b : 16 Kio).
pub const MAX_STDOUT_BYTES: usize = 16 * 1024;
/// Plafond de capture stderr (spec §F3b : 4 Kio).
pub const MAX_STDERR_BYTES: usize = 4 * 1024;
/// Longueur maximale d'une commande acceptée. Borne de défense en
/// profondeur (le serveur refuse déjà les trames > 4 Mio) et alignée
/// sur la limite noyau d'un argument unique (MAX_ARG_STRLEN = 128 Kio).
pub const MAX_CMD_BYTES: usize = 100 * 1024;
/// Erreur d'une commande arrêtée par l'utilisateur (constante unique).
const CANCELLED_MSG: &str = "arrêtée par l'utilisateur";
/// Erreur d'un id déjà connu du runner (doublon refusé, jamais écrasé).
pub const DUPLICATE_ID_MSG: &str = "id déjà en cours";

#[derive(Debug, Clone)]
pub struct CommandResult {
    pub exit: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
    pub truncated: bool,
    pub error: Option<String>,
}

impl CommandResult {
    /// Résultat de refus sans exécution (trame illisible, borne…).
    pub fn refused(message: &str) -> Self {
        Self {
            exit: None,
            stdout: String::new(),
            stderr: String::new(),
            duration_ms: 0,
            truncated: false,
            error: Some(message.to_string()),
        }
    }
}

/// État d'une commande connue du runner (en file ou en cours).
struct Entry {
    pid: Option<i32>,
    cancelled: bool,
    finished: bool,
    /// Faux entre le pré-enregistrement (boucle WS) et la prise en
    /// charge par `run` ; un second `run` sur un id déjà pris en
    /// charge est un doublon refusé.
    claimed: bool,
    registered_at: std::time::Instant,
}

impl Entry {
    fn new(claimed: bool) -> Self {
        Self {
            pid: None,
            cancelled: false,
            finished: false,
            claimed,
            registered_at: std::time::Instant::now(),
        }
    }
}

#[derive(Default)]
struct SharedState {
    busy: bool,
    entries: HashMap<String, Entry>,
}

/// État partagé entre `run` (spawn_blocking) et `cancel` (boucle WS).
struct Shared {
    state: Mutex<SharedState>,
    gate: Condvar,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, SharedState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn is_cancelled(&self, id: &str) -> bool {
        self.lock().entries.get(id).is_some_and(|e| e.cancelled)
    }

    /// Enregistre le pid du shell ; retourne vrai si l'annulation a
    /// déjà été acceptée (le caller tue alors le groupe aussitôt).
    fn register_pid(&self, id: &str, pid: i32) -> bool {
        let mut state = self.lock();
        match state.entries.get_mut(id) {
            Some(entry) => {
                entry.pid = Some(pid);
                entry.cancelled
            }
            None => false,
        }
    }

    /// Premier événement constaté gagne : si l'annulation a été
    /// acceptée avant cette collecte de l'exit, le résultat est
    /// « arrêtée » ; sinon la commande est marquée terminée et une
    /// annulation ultérieure est un no-op.
    fn claim_finish(&self, id: &str) -> bool {
        let mut state = self.lock();
        match state.entries.get_mut(id) {
            Some(entry) => {
                entry.finished = true;
                entry.cancelled
            }
            None => false,
        }
    }
}

/// Exécuteur sérialisé : une seule commande à la fois, sans aucun
/// timeout total — seule l'annulation
/// explicite (`cancel`) arrête une commande en cours ou en file.
/// Choix documenté : outil interactif, comportement prévisible,
/// pas de contention CPU/IO entre commandes concurrentes.
pub struct CommandRunner {
    shared: std::sync::Arc<Shared>,
}

impl CommandRunner {
    pub fn new() -> Self {
        Self {
            shared: std::sync::Arc::new(Shared {
                state: Mutex::new(SharedState::default()),
                gate: Condvar::new(),
            }),
        }
    }

    /// Pré-enregistrement depuis la boucle WS, avant spawn_blocking :
    /// un cancel reçu entre la réception de `eve_command` et le
    /// démarrage du thread est accepté, et `run` retournera
    /// « arrêtée » sans exécuter. Retourne faux si l'id est déjà
    /// connu (doublon : l'entrée en cours n'est jamais écrasée).
    pub fn register(&self, id: &str) -> bool {
        let mut state = self.shared.lock();
        if state.entries.contains_key(id) {
            return false;
        }
        state.entries.insert(id.to_string(), Entry::new(false));
        true
    }

    /// Exécution bloquante (à appeler via spawn_blocking) : la boucle
    /// WS n'attend jamais une commande, les ticks continuent.
    /// Utilise l'entrée pré-enregistrée par `register`, ou s'enregistre
    /// si absente (appels directs/tests) ; un id déjà pris en charge
    /// est refusé (« id déjà en cours »). Une commande en file
    /// annulée retourne « arrêtée » sans s'exécuter et sans attendre
    /// la fin de celle en cours.
    pub fn run(&self, id: &str, cmd: &str) -> CommandResult {
        self.run_inner(id, |start| {
            run_with_program("bash", cmd, Some((&self.shared, id)), start)
        })
    }

    /// File sérialisée + garde RAII autour de `exec` (seam de test :
    /// panic injecté). `duration_ms` d'une commande exécutée part de
    /// l'acquisition du slot (attente en file exclue) ; annulée en
    /// file, elle part de l'enregistrement (jamais exécutée).
    fn run_inner<F: FnOnce(std::time::Instant) -> CommandResult>(
        &self,
        id: &str,
        exec: F,
    ) -> CommandResult {
        let registered_at = {
            let mut state = self.shared.lock();
            match state.entries.get_mut(id) {
                None => {
                    let entry = Entry::new(true);
                    let at = entry.registered_at;
                    state.entries.insert(id.to_string(), entry);
                    at
                }
                Some(entry) if !entry.claimed => {
                    entry.claimed = true;
                    entry.registered_at
                }
                Some(_) => return CommandResult::refused(DUPLICATE_ID_MSG),
            }
        };
        // Garde RAII : retire l'entrée et libère busy même sur panic.
        let mut guard = RunGuard {
            shared: self.shared.clone(),
            id: id.to_string(),
            busy_held: false,
        };
        let start = {
            let mut state = self.shared.lock();
            loop {
                if state.entries.get(id).is_some_and(|e| e.cancelled) {
                    drop(state);
                    return cancelled_result(registered_at);
                }
                if !state.busy {
                    state.busy = true;
                    guard.busy_held = true;
                    break std::time::Instant::now();
                }
                let (next, _) = self
                    .shared
                    .gate
                    .wait_timeout(state, Duration::from_millis(50))
                    .unwrap_or_else(|p| p.into_inner());
                state = next;
            }
        };
        exec(start)
    }

    /// Annulation non bloquante, appelable depuis la boucle WS
    /// pendant que `run` tourne en spawn_blocking. Id en cours :
    /// SIGKILL au groupe entier. Id en file : marqué annulé, `run`
    /// retournera « arrêtée » sans exécuter. Id inconnu ou déjà
    /// terminé : no-op, retourne false.
    pub fn cancel(&self, id: &str) -> bool {
        let pid = {
            let mut state = self.shared.lock();
            match state.entries.get_mut(id) {
                Some(entry) if !entry.finished => {
                    entry.cancelled = true;
                    entry.pid
                }
                _ => return false,
            }
        };
        if let Some(pid) = pid {
            kill_group(pid);
        }
        self.shared.gate.notify_all();
        true
    }
}

/// Garde RAII d'une commande prise en charge : à la sortie de
/// `run_inner` (fin normale, annulation en file ou panic), retire
/// l'entrée, libère `busy` si le slot était détenu, réveille la file.
struct RunGuard {
    shared: std::sync::Arc<Shared>,
    id: String,
    busy_held: bool,
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        {
            let mut state = self.shared.lock();
            state.entries.remove(&self.id);
            if self.busy_held {
                state.busy = false;
            }
        }
        self.shared.gate.notify_all();
    }
}

impl Default for CommandRunner {
    fn default() -> Self {
        Self::new()
    }
}

/// Résultat d'une commande arrêtée par l'utilisateur (sorties partielles
/// plafonnées ajoutées par l'exécution quand elle a eu lieu).
fn cancelled_result(start: std::time::Instant) -> CommandResult {
    CommandResult {
        exit: None,
        stdout: String::new(),
        stderr: String::new(),
        duration_ms: start.elapsed().as_millis() as u64,
        truncated: false,
        error: Some(CANCELLED_MSG.to_string()),
    }
}

#[cfg(test)]
pub fn run_command(cmd: &str) -> CommandResult {
    run_with_program("bash", cmd, None, std::time::Instant::now())
}

/// Requête `eve_command` relayée par le serveur.
#[derive(serde::Deserialize)]
pub struct EveCommandReq {
    pub id: String,
    pub cmd: String,
}

/// Trame `eve_command_cancel` relayée par le serveur (bouton Arrêter).
#[derive(serde::Deserialize)]
pub struct EveCommandCancelReq {
    pub id: String,
}

/// SIGKILL au groupe de processus entier (pgid = pid du shell, créé
/// par setsid, à l'annulation). Atteint tous les descendants restés
/// dans le groupe ; un enfant qui appelle setsid lui-même forme son
/// propre groupe et
/// échappe au kill (limite connue, assumée).
fn kill_group(pid: i32) {
    // SAFETY: kill(2) sur un pgid connu ; échec ignoré (groupe déjà mort).
    unsafe {
        libc::kill(-pid, libc::SIGKILL);
    }
}

/// Draine un flux jusqu'à EOF : conserve au plus `max_bytes`
/// (plafond propre au flux), signale la troncature, mais continue de
/// lire (et jeter) pour ne jamais bloquer le processus sur un pipe
/// plein.
fn drain_stream<R: std::io::Read>(mut stream: R, max_bytes: usize) -> (Vec<u8>, bool) {
    let mut kept: Vec<u8> = Vec::new();
    let mut truncated = false;
    let mut chunk = [0u8; 8192];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if kept.len() < max_bytes {
                    let take = (max_bytes - kept.len()).min(n);
                    kept.extend_from_slice(&chunk[..take]);
                    if take < n {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(_) => break,
        }
    }
    (kept, truncated)
}

/// Longueur du préfixe formé de caractères UTF-8 complets : si les
/// octets se terminent au milieu d'un caractère (coupe au plafond),
/// recule avant ce caractère incomplet.
fn utf8_complete_prefix_len(bytes: &[u8]) -> usize {
    let mut continuations = 0usize;
    while continuations < bytes.len()
        && continuations < 3
        && (bytes[bytes.len() - 1 - continuations] & 0xC0) == 0x80
    {
        continuations += 1;
    }
    if continuations == bytes.len() {
        return bytes.len();
    }
    let lead = bytes[bytes.len() - 1 - continuations];
    let expected = if lead < 0x80 {
        1
    } else if (0xC2..=0xDF).contains(&lead) {
        2
    } else if (0xE0..=0xEF).contains(&lead) {
        3
    } else if (0xF0..=0xF4).contains(&lead) {
        4
    } else {
        0
    };
    if expected > 1 && continuations + 1 < expected {
        bytes.len() - 1 - continuations
    } else {
        bytes.len()
    }
}

/// Convertit les octets capturés en texte borné à `max_bytes` octets :
/// la coupe au plafond recule au dernier caractère UTF-8 complet (la
/// sortie tronquée ne contient jamais de '�' issu de la coupe), et la
/// conversion lossy ne peut pas faire dépasser le plafond (des octets
/// invalides élargis en '�' sont recoupés sur frontière de caractère).
/// Retourne (texte, raccourci_par_la_conversion).
fn capped_lossy(bytes: &[u8], max_bytes: usize, truncated: bool) -> (String, bool) {
    let slice = if truncated {
        &bytes[..utf8_complete_prefix_len(bytes)]
    } else {
        bytes
    };
    let text = String::from_utf8_lossy(slice).into_owned();
    if text.len() > max_bytes {
        let mut cut = max_bytes;
        while cut > 0 && !text.is_char_boundary(cut) {
            cut -= 1;
        }
        (text[..cut].to_string(), true)
    } else {
        (text, false)
    }
}

/// Récupère le résultat d'un draineur. Après la fin du shell, un
/// petit-fils peut encore tenir le pipe ouvert : grâce courte (500 ms),
/// puis kill du groupe pour fermer les pipes (pas d'attente infinie).
/// Sémantique fin-normale : un petit-fils tenant un pipe est tué après
/// la grâce ; un processus détaché et redirigé (`nohup … >f 2>&1 &`)
/// ne tient aucun pipe et survit — sémantique bash standard. À
/// l'annulation, le kill de groupe complet s'applique immédiatement.
fn collect_drain(rx: std::sync::mpsc::Receiver<(Vec<u8>, bool)>, pid: i32) -> (Vec<u8>, bool) {
    match rx.recv_timeout(Duration::from_millis(500)) {
        Ok(v) => v,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            kill_group(pid);
            rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default()
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => (Vec::new(), false),
    }
}

/// Résout le home de travail (cwd `EVE_HOME_DIR`). Home
/// absent, vide, non absolu ou introuvable : refus explicite, aucune
/// exécution — jamais de repli silencieux sur le répertoire courant.
fn validate_home(home: Option<&str>) -> Result<std::path::PathBuf, String> {
    let Some(home) = home.filter(|h| !h.is_empty()) else {
        return Err("HOME absent ou vide : exécution refusée".to_string());
    };
    let path = std::path::PathBuf::from(home);
    if !path.is_absolute() {
        return Err(format!("HOME non absolu ({home}) : exécution refusée"));
    }
    if !path.is_dir() {
        return Err(format!("HOME introuvable ({home}) : exécution refusée"));
    }
    Ok(path)
}

type CancelCtx<'a> = Option<(&'a Shared, &'a str)>;

fn run_with_program(
    program: &str,
    cmd: &str,
    cancel: CancelCtx<'_>,
    start: std::time::Instant,
) -> CommandResult {
    let home = crate::config::Config::from_env().home_dir;
    run_with_home(program, cmd, cancel, start, home.to_str())
}

fn run_with_home(
    program: &str,
    cmd: &str,
    cancel: CancelCtx<'_>,
    start: std::time::Instant,
    home: Option<&str>,
) -> CommandResult {
    if cmd.trim().is_empty() {
        return CommandResult::refused("commande vide refusée");
    }
    if cmd.len() > MAX_CMD_BYTES {
        return CommandResult::refused("commande trop longue (> 100 Kio)");
    }
    let home = match validate_home(home) {
        Ok(home) => home,
        Err(message) => return CommandResult::refused(&message),
    };
    run_in(program, cmd, cancel, start, &home)
}

fn run_in(
    program: &str,
    cmd: &str,
    cancel: CancelCtx<'_>,
    start: std::time::Instant,
    home: &std::path::Path,
) -> CommandResult {
    use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
    use std::process::{Command, Stdio};

    let mut command = Command::new(program);
    command
        .arg("-lc")
        .arg(cmd)
        .current_dir(home)
        .env("HOME", home)
        .env("PATH", crate::info::augmented_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Nouvelle session (setsid) : le shell devient chef de groupe,
    // le kill de groupe à l'annulation atteint tous ses descendants.
    // SAFETY: pre_exec n'appelle que setsid (async-signal-safe).
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            return CommandResult {
                exit: None,
                stdout: String::new(),
                stderr: String::new(),
                duration_ms: start.elapsed().as_millis() as u64,
                truncated: false,
                error: Some(format!("spawn impossible: {e}")),
            };
        }
    };
    let pid = child.id() as i32;
    if let Some((shared, id)) = cancel {
        if shared.register_pid(id, pid) {
            kill_group(pid);
        }
    }

    let (tx_out, rx_out) = std::sync::mpsc::channel();
    if let Some(stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            let _ = tx_out.send(drain_stream(stdout, MAX_STDOUT_BYTES));
        });
    }
    let (tx_err, rx_err) = std::sync::mpsc::channel();
    if let Some(stderr) = child.stderr.take() {
        std::thread::spawn(move || {
            let _ = tx_err.send(drain_stream(stderr, MAX_STDERR_BYTES));
        });
    }

    let mut cancelled = false;
    let mut finish_claimed = false;
    let mut wait_error: Option<String> = None;
    let status = loop {
        if cancel.is_some_and(|(shared, id)| shared.is_cancelled(id)) {
            cancelled = true;
            kill_group(pid);
            break child.wait().ok();
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                // Course fin naturelle / annulation : premier
                // événement constaté gagne (voir claim_finish).
                finish_claimed = cancel.is_some();
                if cancel.is_some_and(|(shared, id)| shared.claim_finish(id)) {
                    cancelled = true;
                }
                break Some(status);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => {
                wait_error = Some(format!("attente impossible: {e}"));
                kill_group(pid);
                break child.wait().ok();
            }
        }
    };
    // Un seul claim_finish par exécution : celui de la fin naturelle
    // ci-dessus, ou celui-ci si l'annulation a été constatée avant.
    if cancelled && !finish_claimed {
        if let Some((shared, id)) = cancel {
            shared.claim_finish(id);
        }
    }

    let (stdout_bytes, stdout_truncated) = collect_drain(rx_out, pid);
    let (stderr_bytes, stderr_truncated) = collect_drain(rx_err, pid);

    let (exit, error) = if cancelled {
        (None, Some(CANCELLED_MSG.to_string()))
    } else if let Some(message) = wait_error {
        (None, Some(message))
    } else {
        match status {
            Some(status) => match status.code() {
                Some(code) => (Some(code), None),
                None => (
                    None,
                    Some(format!(
                        "terminé par le signal {}",
                        status.signal().unwrap_or(0)
                    )),
                ),
            },
            None => (None, Some("statut de sortie inconnu".to_string())),
        }
    };

    let (stdout, stdout_shortened) =
        capped_lossy(&stdout_bytes, MAX_STDOUT_BYTES, stdout_truncated);
    let (stderr, stderr_shortened) =
        capped_lossy(&stderr_bytes, MAX_STDERR_BYTES, stderr_truncated);

    CommandResult {
        exit,
        stdout,
        stderr,
        duration_ms: start.elapsed().as_millis() as u64,
        truncated: stdout_truncated || stderr_truncated || stdout_shortened || stderr_shortened,
        error,
    }
}

/// Trame `eve_command_result` prête à envoyer.
pub fn result_frame(id: &str, result: &CommandResult) -> String {
    serde_json::json!({
        "type": "eve_command_result",
        "id": id,
        "exit": result.exit,
        "stdout": result.stdout,
        "stderr": result.stderr,
        "duration_ms": result.duration_ms,
        "truncated": result.truncated,
        "error": result.error,
    })
    .to_string()
}

/// Borne de trame entrante (défense en profondeur) : un `eve_command`
/// de plus de 4 Mio est refusé sans exécution. Le serveur refuse
/// déjà ces trames ; le bridge ne fait pas confiance au relais.
pub fn oversized_eve_command_error(text: &str) -> Option<String> {
    if text.len() <= crate::info::MAX_WS_FRAME_BYTES {
        return None;
    }
    let (kind, id) = crate::info::frame_kind_and_id(text);
    if kind.as_deref() != Some("eve_command") {
        return None;
    }
    Some(result_frame(
        id.as_deref().unwrap_or(""),
        &CommandResult::refused("trame trop volumineuse (> 4 Mio)"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Instant;

    #[test]
    fn echo_simple() {
        let r = run_command("echo hello");
        assert_eq!(r.exit, Some(0));
        assert_eq!(r.stdout, "hello\n");
        assert_eq!(r.stderr, "");
        assert!(!r.truncated);
        assert!(r.error.is_none());
    }

    #[test]
    fn commande_en_echec_stderr_capture() {
        let r = run_command("echo oops >&2; exit 3");
        assert_eq!(r.exit, Some(3));
        assert!(r.stderr.contains("oops"), "stderr={:?}", r.stderr);
        assert!(r.error.is_none());
    }

    #[test]
    fn plafond_sortie_tronque_et_termine() {
        // Spec §F3b : stdout plafonné à 16 Kio = 16384 octets exactement
        // (sortie ASCII "a\n" répétée : 16384 est pair, aucune perte).
        let start = Instant::now();
        let r = run_command("yes a | head -c 100000");
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "drainage continu : terminaison rapide attendue, durée {:?}",
            start.elapsed()
        );
        assert_eq!(r.exit, Some(0));
        assert!(r.truncated);
        assert_eq!(r.stdout.len(), 16384, "len={}", r.stdout.len());
        assert!(r.error.is_none());
    }

    #[test]
    fn plafond_stderr_4096() {
        // Spec §F3b : stderr plafonné à 4 Kio = 4096 octets.
        let r = run_command("yes a | head -c 10000 >&2");
        assert_eq!(r.exit, Some(0));
        assert!(r.truncated);
        assert_eq!(r.stderr.len(), 4096, "len={}", r.stderr.len());
        assert_eq!(r.stdout, "");
        assert!(r.error.is_none());
    }

    #[test]
    fn troncature_multibyte_stdout_frontiere_caractere() {
        // 'a' + 'é'×30000 = 60001 octets. Plafond 16384 : le dernier
        // caractère complet est le 8191e 'é' → 1 + 8191×2 = 16383 octets,
        // jamais de '�' issu de la coupe, jamais plus que le plafond.
        let r = run_command("python3 -c \"import sys; sys.stdout.write('a' + 'é' * 30000)\"");
        assert_eq!(r.exit, Some(0));
        assert!(r.truncated);
        assert!(r.stdout.len() <= 16384, "len={}", r.stdout.len());
        assert_eq!(r.stdout.len(), 16383, "len={}", r.stdout.len());
        assert!(
            !r.stdout.contains('\u{fffd}'),
            "caractère de remplacement issu de la coupe"
        );
        assert!(r.stdout.ends_with('é'));
    }

    #[test]
    fn troncature_multibyte_stderr_frontiere_caractere() {
        // 'a' + 'é'×10000 sur stderr. Plafond 4096 : 1 + 2047×2 = 4095.
        let r = run_command("python3 -c \"import sys; sys.stderr.write('a' + 'é' * 10000)\"");
        assert_eq!(r.exit, Some(0));
        assert!(r.truncated);
        assert!(r.stderr.len() <= 4096, "len={}", r.stderr.len());
        assert_eq!(r.stderr.len(), 4095, "len={}", r.stderr.len());
        assert!(
            !r.stderr.contains('\u{fffd}'),
            "caractère de remplacement issu de la coupe"
        );
        assert!(r.stderr.ends_with('é'));
    }

    #[test]
    fn shell_login() {
        // Spec §F3b : `bash -lc` (login shell).
        let r = run_command("shopt -q login_shell && echo LOGIN || echo NONLOGIN");
        assert_eq!(r.exit, Some(0));
        assert_eq!(r.stdout.trim(), "LOGIN", "stdout={:?}", r.stdout);
    }

    #[test]
    fn cwd_home() {
        // Spec §F3b : cwd = $HOME.
        let home = std::env::var("HOME").expect("HOME défini pour le test");
        let r = run_command("pwd -P");
        assert_eq!(r.exit, Some(0));
        let expected = std::fs::canonicalize(&home).unwrap();
        assert_eq!(
            r.stdout.trim(),
            expected.to_string_lossy(),
            "stdout={:?}",
            r.stdout
        );
    }

    #[test]
    fn path_augmente_comme_les_sondes() {
        // Spec §F3b : PATH augmenté, même liste que les sondes d'outils
        // (info::augmented_path). Le profil login peut préfixer des
        // entrées : on vérifie la présence des segments, pas un préfixe.
        let home = std::env::var("HOME").expect("HOME défini pour le test");
        let r = run_command("echo $PATH");
        assert_eq!(r.exit, Some(0));
        let segments: Vec<&str> = r.stdout.trim().split(':').collect();
        for expected in [format!("{home}/.local/bin"), format!("{home}/.cargo/bin")] {
            assert!(
                segments.contains(&expected.as_str()),
                "segment {expected} absent de {:?}",
                r.stdout
            );
        }
        let r2 = run_command("command -v cargo");
        assert_eq!(r2.exit, Some(0), "cargo introuvable: {:?}", r2);
        assert!(
            r2.stdout.trim().ends_with("/.cargo/bin/cargo"),
            "stdout={:?}",
            r2.stdout
        );
    }

    #[test]
    fn home_invalide_refuse_sans_execution() {
        for home in [
            None,
            Some(""),
            Some("relatif"),
            Some("/nonexistent-home-xyz"),
        ] {
            let r = run_with_home("bash", "echo hi", None, Instant::now(), home);
            assert_eq!(r.exit, None, "home={home:?}");
            let err = r.error.expect("erreur HOME attendue");
            assert!(err.contains("HOME"), "err={err}");
            assert_eq!(r.stdout, "");
            assert_eq!(r.duration_ms, 0);
        }
    }

    #[test]
    fn cwd_home_injecte() {
        let dir = tempfile::tempdir().unwrap();
        let r = run_with_home("bash", "pwd -P", None, Instant::now(), dir.path().to_str());
        assert_eq!(r.exit, Some(0));
        assert_eq!(
            r.stdout.trim(),
            std::fs::canonicalize(dir.path()).unwrap().to_string_lossy(),
            "stdout={:?}",
            r.stdout
        );
    }

    #[test]
    fn conversion_bornee_octets_invalides() {
        // Des octets invalides élargis en '�' (3 octets) par la
        // conversion lossy ne doivent jamais faire dépasser le plafond.
        let (text, shortened) = capped_lossy(b"\xff\xff", 4, false);
        assert!(text.len() <= 4, "len={}", text.len());
        assert!(shortened);
        // Coupe au milieu d'un caractère : recul sans '�' de coupe.
        let bytes = "aéé".as_bytes(); // 1 + 2 + 2 octets
        let (text, _) = capped_lossy(&bytes[..4], 4, true);
        assert_eq!(text, "aé");
    }

    #[test]
    fn petit_fils_tenant_le_pipe_ne_bloque_pas() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let cmd = format!("sleep 30 & echo $! > {}; echo done", pid_file.display());
        let start = Instant::now();
        let r = run_command(&cmd);
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "durée {:?}",
            start.elapsed()
        );
        assert_eq!(r.exit, Some(0));
        assert!(r.stdout.contains("done"));
        let pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && std::path::Path::new(&format!("/proc/{pid}")).exists() {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !std::path::Path::new(&format!("/proc/{pid}")).exists(),
            "sleep {pid} survit"
        );
    }

    #[test]
    fn stdin_ferme_cat_ne_bloque_pas() {
        let start = Instant::now();
        let r = run_command("cat");
        assert!(start.elapsed() < Duration::from_secs(3));
        assert_eq!(r.exit, Some(0));
        assert!(r.error.is_none());
    }

    #[test]
    fn cmd_vide_refusee_sans_spawn() {
        for cmd in ["", "   ", "\n\t"] {
            let r = run_command(cmd);
            assert_eq!(r.exit, None);
            let err = r.error.expect("erreur attendue");
            assert!(err.contains("vide"), "err={err}");
            assert_eq!(r.duration_ms, 0);
        }
    }

    #[test]
    fn cmd_trop_longue_refusee_sans_execution() {
        let cmd = "x".repeat(MAX_CMD_BYTES + 1);
        let r = run_command(&cmd);
        assert_eq!(r.exit, None);
        let err = r.error.expect("erreur attendue");
        assert!(err.contains("trop longue"), "err={err}");
    }

    #[test]
    fn erreur_de_spawn_explicite() {
        let r = run_with_program("/nonexistent/bash-xyz", "echo hi", None, Instant::now());
        assert_eq!(r.exit, None);
        assert!(r.error.is_some());
    }

    #[test]
    fn executions_serialisees() {
        let runner = Arc::new(CommandRunner::new());
        let start = Instant::now();
        let mut handles = Vec::new();
        for i in 0..2 {
            let runner = runner.clone();
            handles.push(std::thread::spawn(move || {
                runner.run(&format!("serie-{i}"), "sleep 0.3")
            }));
        }
        for h in handles {
            assert_eq!(h.join().unwrap().exit, Some(0));
        }
        assert!(
            start.elapsed() >= Duration::from_millis(550),
            "deux sleep 0.3 sérialisés doivent durer >= 550 ms, durée {:?}",
            start.elapsed()
        );
    }

    #[tokio::test]
    async fn ticks_non_bloques_pendant_commande_longue() {
        // Même construction que main.rs : commande en spawn_blocking,
        // boucle async libre de ticker pendant l'exécution.
        let runner = Arc::new(CommandRunner::new());
        let mut cmd_task = {
            let runner = runner.clone();
            tokio::task::spawn_blocking(move || runner.run("ticks", "sleep 1"))
        };
        let mut ticks = 0u32;
        let mut interval = tokio::time::interval(Duration::from_millis(100));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            tokio::select! {
                _ = interval.tick() => { ticks += 1; }
                done = &mut cmd_task => {
                    assert_eq!(done.unwrap().exit, Some(0));
                    break;
                }
                _ = tokio::time::sleep_until(deadline) => panic!("commande jamais terminée"),
            }
        }
        assert!(ticks >= 3, "ticks pendant la commande : {ticks}");
    }

    #[test]
    fn trame_sortante_bornee_meme_echappee() {
        // Pire cas légal : stdout et stderr saturés de caractères de
        // contrôle (échappés en \uXXXX, 6 octets par caractère).
        let result = CommandResult {
            exit: Some(0),
            stdout: "\u{1}".repeat(MAX_STDOUT_BYTES),
            stderr: "\u{1}".repeat(MAX_STDERR_BYTES),
            duration_ms: 1,
            truncated: true,
            error: None,
        };
        let frame = result_frame("id-test", &result);
        assert!(
            frame.len() < crate::info::MAX_WS_FRAME_BYTES,
            "trame {} octets",
            frame.len()
        );
        let v: serde_json::Value = serde_json::from_str(&frame).unwrap();
        assert_eq!(v["type"], "eve_command_result");
        assert_eq!(v["id"], "id-test");
        assert_eq!(v["exit"], 0);
        assert_eq!(v["truncated"], true);
    }

    #[test]
    fn commande_longue_non_coupee() {
        // Aucun timer total : une commande de 2 s va jusqu'au bout.
        let runner = CommandRunner::new();
        let r = runner.run("longue", "sleep 2; echo fini");
        assert_eq!(r.exit, Some(0));
        assert!(r.stdout.contains("fini"));
        assert!(r.duration_ms >= 2000, "duration_ms={}", r.duration_ms);
        assert!(r.error.is_none());
    }

    #[test]
    fn annulation_en_cours_tue_le_groupe_sans_orphelin() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let runner = Arc::new(CommandRunner::new());
        let handle = {
            let runner = runner.clone();
            let cmd = format!(
                "echo debut; sleep 60 & echo $! > {}; wait",
                pid_file.display()
            );
            std::thread::spawn(move || runner.run("a-arreter", &cmd))
        };
        // Attendre que le descendant existe avant d'annuler.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !pid_file.exists() {
            assert!(Instant::now() < deadline, "descendant jamais lancé");
            std::thread::sleep(Duration::from_millis(20));
        }
        let pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(runner.cancel("a-arreter"));
        let r = handle.join().unwrap();
        assert_eq!(r.exit, None);
        assert_eq!(r.error.as_deref(), Some("arrêtée par l'utilisateur"));
        assert!(
            r.stdout.contains("debut"),
            "sortie partielle: {:?}",
            r.stdout
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && std::path::Path::new(&format!("/proc/{pid}")).exists() {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !std::path::Path::new(&format!("/proc/{pid}")).exists(),
            "descendant {pid} orphelin après annulation"
        );
        // Acceptation : le runner reste utilisable après annulation en cours.
        let apres = runner.run("apres-annulation", "echo ok");
        assert_eq!(apres.exit, Some(0));
        assert_eq!(apres.stdout, "ok\n");
    }

    #[test]
    fn annulation_id_inconnu_ou_termine_no_op() {
        let runner = CommandRunner::new();
        assert!(!runner.cancel("inconnu"));
        let r = runner.run("terminee", "echo ok");
        assert_eq!(r.exit, Some(0));
        assert!(!runner.cancel("terminee"));
    }

    #[test]
    fn annulation_commande_en_file_sans_execution() {
        let dir = tempfile::tempdir().unwrap();
        let started = dir.path().join("started");
        let runner = Arc::new(CommandRunner::new());
        let first = {
            let runner = runner.clone();
            let cmd = format!("touch {}; sleep 60", started.display());
            std::thread::spawn(move || runner.run("premiere", &cmd))
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while !started.exists() {
            assert!(Instant::now() < deadline, "première jamais lancée");
            std::thread::sleep(Duration::from_millis(20));
        }
        let second = {
            let runner = runner.clone();
            std::thread::spawn(move || runner.run("en-file", "echo ne-doit-pas-tourner"))
        };
        // Polling avec deadline (pas de sleep fixe) : annuler dès que
        // la commande en file est enregistrée.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !runner.cancel("en-file") {
            assert!(
                Instant::now() < deadline,
                "commande en file jamais enregistrée"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let r2 = second.join().unwrap();
        assert_eq!(r2.exit, None);
        assert_eq!(r2.error.as_deref(), Some("arrêtée par l'utilisateur"));
        assert!(!r2.stdout.contains("ne-doit-pas-tourner"));
        assert!(runner.cancel("premiere"));
        assert_eq!(first.join().unwrap().exit, None);
        // Acceptation : le runner reste utilisable après annulation en file.
        let apres = runner.run("apres-file", "echo ok");
        assert_eq!(apres.exit, Some(0));
        assert_eq!(apres.stdout, "ok\n");
    }

    #[test]
    fn annulation_pre_enregistree_avant_demarrage_sans_execution() {
        // Course réception eve_command / démarrage du thread : l'id
        // est pré-enregistré dans la boucle WS, le cancel arrive
        // avant run() — accepté, commande jamais exécutée.
        let runner = CommandRunner::new();
        assert!(runner.register("pre-enregistree"));
        assert!(runner.cancel("pre-enregistree"));
        let r = runner.run("pre-enregistree", "echo ne-doit-pas-tourner");
        assert_eq!(r.exit, None);
        assert_eq!(r.error.as_deref(), Some("arrêtée par l'utilisateur"));
        assert_eq!(r.stdout, "");
        let apres = runner.run("apres-pre", "echo ok");
        assert_eq!(apres.exit, Some(0));
        assert_eq!(apres.stdout, "ok\n");
    }

    #[test]
    fn id_duplique_refuse_sans_ecraser_l_entree_en_cours() {
        let dir = tempfile::tempdir().unwrap();
        let started = dir.path().join("started");
        let runner = Arc::new(CommandRunner::new());
        // Doublon dès le pré-enregistrement : refusé, entrée intacte.
        assert!(runner.register("doublon"));
        assert!(!runner.register("doublon"));
        let handle = {
            let runner = runner.clone();
            let cmd = format!("touch {}; sleep 60", started.display());
            std::thread::spawn(move || runner.run("doublon", &cmd))
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while !started.exists() {
            assert!(Instant::now() < deadline, "commande jamais lancée");
            std::thread::sleep(Duration::from_millis(20));
        }
        // Doublon pendant l'exécution : refus explicite, pas d'écrasement.
        assert!(!runner.register("doublon"));
        let r = runner.run("doublon", "echo ne-doit-pas-tourner");
        assert_eq!(r.exit, None);
        assert_eq!(r.error.as_deref(), Some("id déjà en cours"));
        assert_eq!(r.stdout, "");
        // L'entrée d'origine est toujours annulable.
        assert!(runner.cancel("doublon"));
        assert_eq!(handle.join().unwrap().exit, None);
    }

    #[test]
    fn panic_execution_libere_le_runner() {
        // Garde RAII : un panic dans l'exécution ne laisse ni
        // busy=true ni l'entrée fuir.
        let runner = CommandRunner::new();
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            runner.run_inner("panique", |_| panic!("boom injecté"))
        }));
        assert!(panicked.is_err());
        assert!(!runner.cancel("panique"), "entrée fuie après panic");
        let apres = runner.run("apres-panic", "echo ok");
        assert_eq!(apres.exit, Some(0));
        assert_eq!(apres.stdout, "ok\n");
    }

    #[test]
    fn duree_exclut_l_attente_en_file() {
        let dir = tempfile::tempdir().unwrap();
        let started = dir.path().join("started");
        let runner = Arc::new(CommandRunner::new());
        let first = {
            let runner = runner.clone();
            let cmd = format!("touch {}; sleep 1", started.display());
            std::thread::spawn(move || runner.run("lente", &cmd))
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while !started.exists() {
            assert!(Instant::now() < deadline, "première jamais lancée");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(runner.register("en-attente"));
        let second = {
            let runner = runner.clone();
            std::thread::spawn(move || runner.run("en-attente", "echo ok"))
        };
        assert_eq!(first.join().unwrap().exit, Some(0));
        let r2 = second.join().unwrap();
        assert_eq!(r2.exit, Some(0));
        assert!(
            r2.duration_ms < 700,
            "duration_ms={} inclut l'attente en file (~1 s)",
            r2.duration_ms
        );
    }

    #[test]
    fn trame_entrante_trop_grosse_refusee() {
        let big = serde_json::json!({
            "type": "eve_command",
            "id": "abc",
            "cmd": "x".repeat(crate::info::MAX_WS_FRAME_BYTES),
        })
        .to_string();
        let frame = oversized_eve_command_error(&big).expect("refus attendu");
        let v: serde_json::Value = serde_json::from_str(&frame).unwrap();
        assert_eq!(v["type"], "eve_command_result");
        assert_eq!(v["id"], "abc");
        assert!(v["exit"].is_null());
        assert!(v["error"].as_str().unwrap().contains("4 Mio"));
        let small =
            serde_json::json!({"type": "eve_command", "id": "a", "cmd": "echo"}).to_string();
        assert!(oversized_eve_command_error(&small).is_none());
        let chat = serde_json::json!({
            "type": "msg",
            "text": "x".repeat(crate::info::MAX_WS_FRAME_BYTES),
        })
        .to_string();
        assert!(oversized_eve_command_error(&chat).is_none());
    }
}
