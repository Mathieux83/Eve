//! Pont session utilisateur Eve Run shadow (étape 7, point 7.2).
//!
//! Processus séparé lancé dans la session interactive de Mathieux
//! (fenêtre minimisée, jamais de vol de focus), aucun réseau, aucune
//! logique de planification : Eve Core planifie et dépose des fichiers
//! de dispatch dans `<data_dir>/run-shadow/dispatch/`, le pont exécute
//! en PowerShell frais par commande (comme l'executor v5, ADR 0004),
//! rédige la sortie avant écriture, rapporte marqueur/résultat/exit
//! dans la même file shadow, et miroite la sortie rédigée dans sa
//! console (visible Eve Run shadow). C'est l'adapter d'exécution que
//! le futur service session 0 (étape 9) réutilisera tel quel ; en
//! shadow, Core tourne déjà en session utilisateur mais le pont est
//! déjà séparé pour prouver la frontière.
//!
//! Garanties : un seul pont actif (heartbeat frais d'un autre pid =
//! refus de démarrage), jamais de double exécution (exit existant =
//! dispatch ignoré et nettoyé ; marqueur d'un pont mort = `interrupted`
//! rapporté, commande non relancée), timeout et annulation par kill
//! d'arbre borné, arrêt propre par fichier `bridge.stop`, aucun
//! schtasks, aucun processus de Mathieux touché (seuls les fils
//! PowerShell lancés ici sont tués, par pid).
use crate::protocol::now_iso;
use crate::pty_pc::{PcPtySession, PcPtySessions};
use crate::run_executor::redact;
use serde_json::{json, Value};
use std::collections::HashMap as StdHashMap;
use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Rétention de fin de chunk avant rédaction : un secret coupé entre
/// deux lectures n'est jamais écrit en clair dans le fichier résultat.
const HOLDBACK_CHARS: usize = 512;

fn log(msg: &str) {
    println!("[eve-session-bridge {}] {msg}", now_iso());
    let _ = std::io::stdout().flush();
}

fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

fn heartbeat(dir: &Path) {
    let _ = std::fs::write(
        dir.join("bridge.alive"),
        format!("{}\n{}\n", std::process::id(), now_iso()),
    );
}

fn other_bridge_alive(dir: &Path) -> Option<u32> {
    let meta = std::fs::metadata(dir.join("bridge.alive")).ok()?;
    let fresh = meta
        .modified()
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < Duration::from_secs(3));
    if !fresh {
        return None;
    }
    let pid: u32 = std::fs::read_to_string(dir.join("bridge.alive"))
        .ok()?
        .lines()
        .next()?
        .trim()
        .parse()
        .ok()?;
    if pid != std::process::id() {
        Some(pid)
    } else {
        None
    }
}

/// Marqueurs d'un pont précédent mort sans exit : rapporter
/// `interrupted`, ne jamais relancer la commande.
fn reconcile_stale_markers(dir: &Path) {
    let running = dir.join("running");
    let Ok(entries) = std::fs::read_dir(&running) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let Some(id) = path.file_stem().map(|s| s.to_string_lossy().to_string()) else {
            continue;
        };
        let exit = dir.join("results").join(format!("{id}.exit.json"));
        if exit.exists() {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        let bridge_pid = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v["bridge_pid"].as_u64())
            .unwrap_or(0);
        if bridge_pid != std::process::id() as u64 {
            let payload = json!({
                "id": id, "status": "interrupted", "exit_code": Value::Null,
                "finished_at": now_iso(), "reason": "pont_precedent_mort",
            });
            let _ = write_atomic(&exit, &payload.to_string());
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(dir.join("dispatch").join(format!("{id}.json")));
            log(&format!(
                "run {id} interrupted (pont précédent mort, non relancé)"
            ));
        }
    }
}

/// Boucle du pont. `once` : traiter les dispatchs présents puis sortir
/// (preuves/tests). Sinon boucle jusqu'au fichier `bridge.stop`.
pub fn run_bridge(dir: &Path, once: bool) -> Result<(), String> {
    for sub in [
        "dispatch",
        "results",
        "cancel",
        "running",
        "tmp",
        "pty-pc/requests",
        "pty-pc/sessions",
        "pty-pc/output",
    ] {
        std::fs::create_dir_all(dir.join(sub))
            .map_err(|e| format!("file shadow {}: {e}", dir.display()))?;
    }
    if let Some(pid) = other_bridge_alive(dir) {
        return Err(format!(
            "un pont session est déjà actif (pid {pid}) : refus de double executor shadow"
        ));
    }
    let _ = std::fs::remove_file(dir.join("bridge.stop"));
    reconcile_stale_markers(dir);
    heartbeat(dir);
    log(&format!(
        "pont session utilisateur actif pid={} file={} (shadow, v5 prod intacte)",
        std::process::id(),
        dir.display()
    ));
    let active: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));
    // Point 8.2 : sessions ConPTY possedees par ce pont (session
    // utilisateur), flux fichiers pty-pc/ sous la meme file shadow.
    let mut pty_pc_sessions: PcPtySessions = StdHashMap::new();
    pty_pc_reconcile(dir);
    let mut last_heartbeat = Instant::now();
    loop {
        if dir.join("bridge.stop").exists() {
            for (id, session) in pty_pc_sessions.iter_mut() {
                let code = session.close();
                pty_pc_write_state(
                    dir,
                    id,
                    "exited",
                    Some(session.pid()),
                    session.cols(),
                    session.rows(),
                    code,
                    Some("bridge_stop"),
                    session,
                );
            }
            pty_pc_sessions.clear();
            log("bridge.stop présent : arrêt propre du pont shadow");
            let _ = std::fs::remove_file(dir.join("bridge.stop"));
            break;
        }
        if last_heartbeat.elapsed() >= Duration::from_secs(1) {
            heartbeat(dir);
            last_heartbeat = Instant::now();
        }
        let mut dispatches: Vec<PathBuf> = std::fs::read_dir(dir.join("dispatch"))
            .map(|entries| {
                entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|e| e == "json"))
                    .collect()
            })
            .unwrap_or_default();
        dispatches.sort();
        let mut spawned = false;
        for path in dispatches {
            let Some(id) = path.file_stem().map(|s| s.to_string_lossy().to_string()) else {
                continue;
            };
            {
                let mut set = active.lock().unwrap();
                if set.contains(&id) {
                    continue;
                }
                set.insert(id.clone());
            }
            spawned = true;
            let dir = dir.to_path_buf();
            let active = active.clone();
            std::thread::spawn(move || {
                execute_dispatch(&dir, &path, &id);
                active.lock().unwrap().remove(&id);
            });
        }
        pty_pc_tick(dir, &mut pty_pc_sessions);
        if once && !spawned && active.lock().unwrap().is_empty() && pty_pc_sessions.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(if pty_pc_sessions.is_empty() {
            200
        } else {
            20
        }));
    }
    Ok(())
}

fn cleanup(dir: &Path, id: &str) {
    let _ = std::fs::remove_file(dir.join("dispatch").join(format!("{id}.json")));
    let _ = std::fs::remove_file(dir.join("running").join(format!("{id}.json")));
    let _ = std::fs::remove_file(dir.join("cancel").join(id));
    let _ = std::fs::remove_file(dir.join("tmp").join(format!("{id}.ps1")));
    let _ = std::fs::remove_file(dir.join("tmp").join(format!("{id}.sh")));
}

fn write_exit(dir: &Path, id: &str, status: &str, exit_code: Option<i32>, started_at: &str) {
    let payload = json!({
        "id": id, "status": status, "exit_code": exit_code,
        "started_at": started_at, "finished_at": now_iso(),
    });
    let path = dir.join("results").join(format!("{id}.exit.json"));
    if let Err(e) = write_atomic(&path, &payload.to_string()) {
        log(&format!("run {id} écriture exit échouée : {e}"));
    }
}

fn execute_dispatch(dir: &Path, dispatch_path: &Path, id: &str) {
    let started_at = now_iso();
    // Idempotence pont : résultat déjà là = jamais ré-exécuter.
    if dir.join("results").join(format!("{id}.exit.json")).exists() {
        cleanup(dir, id);
        return;
    }
    let Ok(text) = std::fs::read_to_string(dispatch_path) else {
        return;
    };
    let Ok(dispatch) = serde_json::from_str::<Value>(&text) else {
        write_exit(dir, id, "failed", Some(1), &started_at);
        cleanup(dir, id);
        return;
    };
    if dir.join("cancel").join(id).exists() {
        write_exit(dir, id, "cancelled", Some(130), &started_at);
        cleanup(dir, id);
        log(&format!("run {id} cancelled avant démarrage"));
        return;
    }
    let cmd = dispatch["cmd"].as_str().unwrap_or("").to_string();
    let cwd = dispatch["cwd"].as_str().map(|s| s.to_string());
    let timeout_s = dispatch["timeout_s"].as_u64().unwrap_or(600).clamp(1, 600);
    // Marqueur avant spawn : Core passe en running, reprise honnête.
    let marker = json!({
        "id": id, "bridge_pid": std::process::id(),
        "child_pid": Value::Null, "started_at": started_at,
    });
    let _ = write_atomic(
        &dir.join("running").join(format!("{id}.json")),
        &marker.to_string(),
    );
    log(&format!("run {id} démarrage (timeout {timeout_s} s)"));
    let mut child = match spawn_command(dir, id, &cmd, cwd.as_deref()) {
        Ok(child) => child,
        Err(e) => {
            append_result(dir, id, &format!("lancement impossible : {e}\n"));
            write_exit(dir, id, "failed", Some(1), &started_at);
            cleanup(dir, id);
            return;
        }
    };
    let marker = json!({
        "id": id, "bridge_pid": std::process::id(),
        "child_pid": child.id(), "started_at": started_at,
    });
    let _ = write_atomic(
        &dir.join("running").join(format!("{id}.json")),
        &marker.to_string(),
    );

    // Lecteurs stdout/stderr -> canal ; écriture rédigée avec holdback.
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let pipes: Vec<Option<Box<dyn Read + Send>>> = vec![
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    ];
    for mut pipe in pipes.into_iter().flatten() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match pipe.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
    }
    drop(tx);

    let deadline = Instant::now() + Duration::from_secs(timeout_s);
    let mut pending = String::new();
    let mut outcome: Option<(&str, Option<i32>)> = None;
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(chunk) => {
                pending.push_str(&String::from_utf8_lossy(&chunk));
                if pending.chars().count() > HOLDBACK_CHARS {
                    let cut = pending
                        .char_indices()
                        .nth(pending.chars().count() - HOLDBACK_CHARS)
                        .map(|(i, _)| i)
                        .unwrap_or(pending.len());
                    let ready: String = pending.drain(..cut).collect();
                    emit_output(dir, id, &ready);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if outcome.is_none() && dir.join("cancel").join(id).exists() {
            kill_tree(&mut child);
            outcome = Some(("cancelled", Some(130)));
        } else if outcome.is_none() && Instant::now() >= deadline {
            kill_tree(&mut child);
            outcome = Some(("timeout", Some(124)));
        }
        if outcome.is_some() {
            // Drainer brièvement la sortie restante après kill.
            while let Ok(chunk) = rx.recv_timeout(Duration::from_millis(200)) {
                pending.push_str(&String::from_utf8_lossy(&chunk));
            }
            break;
        }
    }
    let status = child.wait();
    if !pending.is_empty() {
        emit_output(dir, id, &pending);
    }
    let (status_name, exit_code) = match outcome {
        Some(pair) => pair,
        None => match status {
            Ok(s) => {
                let code = s.code().unwrap_or(1);
                if code == 0 {
                    ("finished", Some(0))
                } else {
                    ("failed", Some(code))
                }
            }
            Err(_) => ("failed", Some(1)),
        },
    };
    write_exit(dir, id, status_name, exit_code, &started_at);
    cleanup(dir, id);
    log(&format!(
        "run {id} {status_name} exit={}",
        exit_code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "-".into())
    ));
}

/// Sortie rédigée : fichier résultat (lu par Core) + miroir console du
/// pont (visible session utilisateur). Jamais de brut.
fn emit_output(dir: &Path, id: &str, text: &str) {
    let redacted = redact(text);
    append_result(dir, id, &redacted);
    for line in redacted.lines() {
        println!("[run {}] {line}", &id[..id.len().min(8)]);
    }
    let _ = std::io::stdout().flush();
}

fn append_result(dir: &Path, id: &str, text: &str) {
    let path = dir.join("results").join(format!("{id}.txt"));
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = file.write_all(text.as_bytes());
        let _ = file.flush();
    }
}

/// PowerShell frais par commande (Windows) : script fichier relu, cwd
/// en `-LiteralPath` quoté, commande telle que soumise, code de sortie
/// du dernier natif propagé. Aucun `-EncodedCommand`.
#[cfg(windows)]
fn spawn_command(dir: &Path, id: &str, cmd: &str, cwd: Option<&str>) -> std::io::Result<Child> {
    use std::os::windows::process::CommandExt;
    let mut script = String::from("$ErrorActionPreference = 'Continue'\n");
    if let Some(cwd) = cwd {
        script.push_str(&format!(
            "Set-Location -LiteralPath '{}'\n",
            cwd.replace('\'', "''")
        ));
    }
    script.push_str(cmd);
    script.push_str("\n$c = $LASTEXITCODE\nif ($null -eq $c) { $c = 0 }\nexit $c\n");
    let script_path = dir.join("tmp").join(format!("{id}.ps1"));
    std::fs::write(&script_path, script)?;
    Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(&script_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW : pas de vol de focus
        .spawn()
}

#[cfg(unix)]
fn spawn_command(dir: &Path, id: &str, cmd: &str, cwd: Option<&str>) -> std::io::Result<Child> {
    let mut script = String::new();
    if let Some(cwd) = cwd {
        script.push_str(&format!("cd '{}' || exit 1\n", cwd.replace('\'', "'\\''")));
    }
    script.push_str(cmd);
    script.push('\n');
    let script_path = dir.join("tmp").join(format!("{id}.sh"));
    std::fs::write(&script_path, script)?;
    Command::new("sh")
        .arg(&script_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
}

#[cfg(not(any(windows, unix)))]
fn spawn_command(_dir: &Path, _id: &str, _cmd: &str, _cwd: Option<&str>) -> std::io::Result<Child> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "pont session : Windows (session utilisateur) ou Unix (tests)",
    ))
}

/// Kill d'arbre borné du seul fils lancé ici : `taskkill /T /F` sous
/// Windows (miroir v5), `kill` du fils sous Unix.
#[cfg(windows)]
fn kill_tree(child: &mut Child) {
    use std::os::windows::process::CommandExt;
    let pid = child.id();
    let mut taskkill = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .spawn();
    if let Ok(taskkill) = &mut taskkill {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match taskkill.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                _ => {
                    let _ = taskkill.kill();
                    let _ = taskkill.wait();
                    break;
                }
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(not(windows))]
fn kill_tree(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

// --- Point 8.2 : PTY PC ConPTY via pont session (flux fichiers) ---
// Core depose des requetes atomiques dans pty-pc/requests/, ce pont
// (session utilisateur) possede les sessions ConPTY, append la sortie
// brute dans pty-pc/output/<id>.bin (scrollback fichier, relu par
// Core par offset) et publie l'etat dans pty-pc/sessions/<id>.json.
// Meme frontiere de confiance que le dispatch Eve Run (file shadow
// ACL utilisateur) ; jamais la file prod v5, aucun reseau, aucune
// fenetre visible (ConPTY). La sortie n'est jamais journalisee ici :
// seuls id/pid/etat partent dans le log du pont.

fn pty_pc_dirs(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    (
        dir.join("pty-pc/requests"),
        dir.join("pty-pc/sessions"),
        dir.join("pty-pc/output"),
    )
}

#[allow(clippy::too_many_arguments)]
fn pty_pc_write_state(
    dir: &Path,
    id: &str,
    state: &str,
    pid: Option<u32>,
    cols: u16,
    rows: u16,
    exit_code: Option<i32>,
    reason: Option<&str>,
    session: &PcPtySession,
) {
    let (_, sessions_dir, _) = pty_pc_dirs(dir);
    let _ = std::fs::create_dir_all(&sessions_dir);
    let (scrollback_bytes, dropped) = session.scrollback_len();
    let payload = json!({
        "session_id": id, "target": "pc", "state": state,
        "pid": pid, "cols": cols, "rows": rows,
        "exit_code": exit_code, "exit_reason": reason,
        "scrollback_bytes": scrollback_bytes,
        "scrollback_dropped": dropped,
        "bridge_pid": std::process::id(),
        "updated_at": now_iso(), "shadow": true,
    });
    let _ = write_atomic(
        &sessions_dir.join(format!("{id}.json")),
        &payload.to_string(),
    );
}

fn pty_pc_write_state_simple(
    dir: &Path,
    id: &str,
    state: &str,
    exit_code: Option<i32>,
    reason: Option<&str>,
) {
    let (_, sessions_dir, _) = pty_pc_dirs(dir);
    let _ = std::fs::create_dir_all(&sessions_dir);
    let payload = json!({
        "session_id": id, "target": "pc", "state": state,
        "pid": Value::Null, "cols": 80, "rows": 24,
        "exit_code": exit_code, "exit_reason": reason,
        "scrollback_bytes": 0, "scrollback_dropped": 0,
        "bridge_pid": std::process::id(),
        "updated_at": now_iso(), "shadow": true,
    });
    let _ = write_atomic(
        &sessions_dir.join(format!("{id}.json")),
        &payload.to_string(),
    );
}

/// Au demarrage du pont : les sessions ConPTY d'un pont precedent sont
/// mortes avec lui (job kill-on-close) ; etat honnete, jamais de faux
/// vivant. Le scrollback fichier reste consultable.
pub fn pty_pc_reconcile(dir: &Path) {
    let (_, sessions_dir, _) = pty_pc_dirs(dir);
    let Ok(entries) = std::fs::read_dir(&sessions_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let Some(id) = path.file_stem().map(|s| s.to_string_lossy().to_string()) else {
            continue;
        };
        let alive = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .is_some_and(|v| v["state"] == "open" || v["state"] == "opening");
        if alive {
            pty_pc_write_state_simple(dir, &id, "exited", None, Some("pont_redemarre"));
            log(&format!(
                "pty-pc {id} exited (pont redemarre, ConPTY mort avec l'ancien pont)"
            ));
        }
    }
}

/// Un tick du flux PTY PC : requetes Core, sortie ConPTY, sorties de
/// processus. Appele par la boucle du pont (20 ms si sessions vives).
pub fn pty_pc_tick(dir: &Path, sessions: &mut PcPtySessions) {
    let (requests_dir, _, output_dir) = pty_pc_dirs(dir);
    for sub in [&requests_dir, &output_dir] {
        let _ = std::fs::create_dir_all(sub);
    }
    let mut requests: Vec<PathBuf> = std::fs::read_dir(&requests_dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e == "json"))
                .collect()
        })
        .unwrap_or_default();
    requests.sort();
    for path in requests {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_file(&path);
        let Ok(req) = serde_json::from_str::<Value>(&text) else {
            log("pty-pc requete illisible ignoree");
            continue;
        };
        let id = req["session_id"].as_str().unwrap_or("").to_string();
        if !crate::pty::valid_session_id(&id) {
            log("pty-pc requete session_id invalide ignoree");
            continue;
        }
        match req["op"].as_str().unwrap_or("") {
            "open" => {
                if sessions.contains_key(&id) {
                    continue;
                }
                let (cols, rows) = crate::pty::parse_dims(&req).unwrap_or((80, 24));
                match PcPtySession::spawn(cols, rows) {
                    Ok(session) => {
                        let _ = std::fs::write(output_dir.join(format!("{id}.bin")), b"");
                        log(&format!(
                            "pty-pc {id} open pid={} {cols}x{rows} (ConPTY, aucune fenetre)",
                            session.pid()
                        ));
                        pty_pc_write_state(
                            dir,
                            &id,
                            "open",
                            Some(session.pid()),
                            cols,
                            rows,
                            None,
                            None,
                            &session,
                        );
                        sessions.insert(id, session);
                    }
                    Err(e) => {
                        log(&format!("pty-pc {id} open echoue : {e}"));
                        pty_pc_write_state_simple(
                            dir,
                            &id,
                            "exited",
                            None,
                            Some("conpty_spawn_echoue"),
                        );
                    }
                }
            }
            "input" => {
                if let Some(session) = sessions.get_mut(&id) {
                    if let Ok(data) = crate::pty::decode_input(&req) {
                        if let Err(e) = session.write(&data) {
                            log(&format!("pty-pc {id} input echoue : {e}"));
                        }
                    }
                }
            }
            "resize" => {
                if let (Some(session), Ok((cols, rows))) =
                    (sessions.get_mut(&id), crate::pty::parse_dims(&req))
                {
                    match session.resize(cols, rows) {
                        Ok(()) => pty_pc_write_state(
                            dir,
                            &id,
                            "open",
                            Some(session.pid()),
                            cols,
                            rows,
                            None,
                            None,
                            session,
                        ),
                        Err(e) => log(&format!("pty-pc {id} resize echoue : {e}")),
                    }
                }
            }
            "close" => {
                if !sessions.contains_key(&id) {
                    // Fermeture d'une session inconnue/morte cote pont :
                    // etat exited explicite, Core ne reste pas en closing.
                    pty_pc_write_state_simple(
                        dir,
                        &id,
                        "exited",
                        None,
                        Some("session_inconnue_pont"),
                    );
                }
                if let Some(mut session) = sessions.remove(&id) {
                    // Drainer la sortie restante avant fermeture.
                    pty_pc_drain(dir, &id, &mut session);
                    let pid = session.pid();
                    let (cols, rows) = (session.cols(), session.rows());
                    let code = session.close();
                    pty_pc_drain(dir, &id, &mut session);
                    pty_pc_write_state(
                        dir,
                        &id,
                        "exited",
                        Some(pid),
                        cols,
                        rows,
                        code,
                        Some("dashboard_close"),
                        &session,
                    );
                    log(&format!(
                        "pty-pc {id} exited code={code:?} (fermeture demandee)"
                    ));
                }
            }
            other => log(&format!("pty-pc requete op inconnue ignoree : {other}")),
        }
    }
    // Sortie + fin naturelle des shells.
    let ids: Vec<String> = sessions.keys().cloned().collect();
    for id in ids {
        let Some(session) = sessions.get_mut(&id) else {
            continue;
        };
        let drained = pty_pc_drain(dir, &id, session);
        if let Some(code) = session.try_exit() {
            let mut session = sessions.remove(&id).unwrap();
            pty_pc_drain(dir, &id, &mut session);
            let (pid, cols, rows) = (session.pid(), session.cols(), session.rows());
            let code = session.close().or(Some(code));
            pty_pc_write_state(
                dir,
                &id,
                "exited",
                Some(pid),
                cols,
                rows,
                code,
                Some("shell_exit"),
                &session,
            );
            log(&format!("pty-pc {id} exited code={code:?} (shell termine)"));
        } else if drained {
            let (pid, cols, rows) = (session.pid(), session.cols(), session.rows());
            pty_pc_write_state(dir, &id, "open", Some(pid), cols, rows, None, None, session);
        }
    }
}

fn pty_pc_drain(dir: &Path, id: &str, session: &mut PcPtySession) -> bool {
    let chunks = session.drain_output();
    if chunks.is_empty() {
        return false;
    }
    let (_, _, output_dir) = pty_pc_dirs(dir);
    let path = output_dir.join(format!("{id}.bin"));
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        for chunk in &chunks {
            let _ = file.write_all(chunk);
        }
        let _ = file.flush();
    }
    // Flood borne : le fichier scrollback ne depasse pas ~1 Mio ;
    // au-dela on ne garde que la queue (anneau memoire 256 Kio).
    // Core detecte le retrecissement et reprend a l'offset 0.
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > 1024 * 1024 {
            if let Ok(bytes) = std::fs::read(&path) {
                let tail = &bytes[bytes.len().saturating_sub(256 * 1024)..];
                let _ = std::fs::write(&path, tail);
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    fn temp_dir() -> PathBuf {
        static FIXTURE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "eve-session-bridge-{}-{}-{}",
            std::process::id(),
            FIXTURE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        for sub in [
            "dispatch",
            "results",
            "cancel",
            "running",
            "tmp",
            "pty-pc/requests",
            "pty-pc/sessions",
            "pty-pc/output",
        ] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        dir
    }

    #[test]
    fn pont_once_execute_redige_et_ne_rejoue_pas() {
        let dir = temp_dir();
        let cmd = if cfg!(windows) {
            "Write-Output 'bonjour token=abc123secret'"
        } else {
            "echo 'bonjour token=abc123secret'"
        };
        std::fs::write(
            dir.join("dispatch/t-1.json"),
            json!({ "id": "t-1", "cmd": cmd, "timeout_s": 30 }).to_string(),
        )
        .unwrap();
        run_bridge(&dir, true).unwrap();
        let exit: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join("results/t-1.exit.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(exit["status"], "finished", "{exit}");
        assert_eq!(exit["exit_code"], 0);
        let output = std::fs::read_to_string(dir.join("results/t-1.txt")).unwrap();
        assert!(output.contains("bonjour"), "{output}");
        assert!(output.contains("token=<redacted>"), "{output}");
        assert!(!output.contains("abc123secret"), "{output}");
        assert!(!dir.join("dispatch/t-1.json").exists());
        // Re-dispatch du même id : exit existant, aucune ré-exécution.
        std::fs::write(
            dir.join("dispatch/t-1.json"),
            json!({ "id": "t-1", "cmd": cmd, "timeout_s": 30 }).to_string(),
        )
        .unwrap();
        run_bridge(&dir, true).unwrap();
        let output2 = std::fs::read_to_string(dir.join("results/t-1.txt")).unwrap();
        assert_eq!(output, output2, "sortie doublée = double exécution");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pont_timeout_et_annulation() {
        let dir = temp_dir();
        let sleep = if cfg!(windows) {
            "Start-Sleep -Seconds 10"
        } else {
            "sleep 10"
        };
        std::fs::write(
            dir.join("dispatch/t-timeout.json"),
            json!({ "id": "t-timeout", "cmd": sleep, "timeout_s": 1 }).to_string(),
        )
        .unwrap();
        let started = Instant::now();
        run_bridge(&dir, true).unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "timeout non borné"
        );
        let exit: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join("results/t-timeout.exit.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(exit["status"], "timeout", "{exit}");
        assert_eq!(exit["exit_code"], 124);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
