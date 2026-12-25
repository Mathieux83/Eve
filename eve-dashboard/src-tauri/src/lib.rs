//! Eve Dashboard (prototype Tauri, points 1.1 à 1.4 du plan de transposition).
//! Backend derrière le seam `src/lib/eve-client.ts` :
//! - `get_agents` : lecture seule du snapshot de statut réel de la v5 ;
//! - PTY (1.3) : proxy Rust vers le relay local, token jamais exposé ;
//! - Eve Run (1.4) : enqueue file-queue uniquement, executor v5 seul claim ;
//! - Chat (1.4) : client WebSocket rôle `client`, token côté Rust ;
//! - Core : `core_config` lit `dashboard-pc.token` côté Rust et renvoie
//!   URL WSS tailnet + jeton au frontend (mémoire uniquement, les
//!   clients WS Core vivent côté frontend ; profil vierge connecté).
//!
//! Aucun token n'est journalisé ou émis en événement ; seul le jeton
//! Core transite en mémoire frontend, jamais persisté.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

mod chat;
mod core;
mod eve_run;
mod pty;

/// Dossier historique Eve Chat (même constante que la v5, main.rs EVE_DIR).
const EVE_DIR: &str = r"C:\Users\Public\eve-chat";
/// Dossier de données après migration T16 (même constante que la v5).
const PROGRAM_DATA_DIR: &str = r"C:\ProgramData\Eve\data";

/// Agent brut du snapshot, miroir du schéma v5 (`data.rs` RawAgent).
/// Sérialisé tel quel vers le frontend : le mapping vers le type Agent du
/// template Mix vit dans `src/lib/eve-client.ts` (testé côté TS).
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct RawAgent {
    pub name: String,
    #[serde(default)]
    pub task: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub progress: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub worktree: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub duration_s: Option<u64>,
    #[serde(default)]
    pub ssh_id: Option<String>,
    #[serde(default)]
    pub machine: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct RawSnapshot {
    #[serde(default)]
    generated_at: Option<String>,
    #[serde(default)]
    agents: Vec<RawAgent>,
    // `tasks` du snapshot v5 : ignoré au prototype (section Plans en mock).
}

/// Réponse de `get_agents` : snapshot + chemin réellement lu (étiquetage UI).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AgentsSnapshot {
    pub generated_at: Option<String>,
    pub source_path: String,
    pub agents: Vec<RawAgent>,
}

/// Parse le snapshot de statut. Erreur explicite si le JSON est invalide ;
/// les champs inconnus sont ignorés (même contrat que `parse_status` v5).
pub fn parse_status(json: &str) -> Result<(Option<String>, Vec<RawAgent>), String> {
    let raw: RawSnapshot =
        serde_json::from_str(json).map_err(|e| format!("snapshot illisible : {e}"))?;
    Ok((raw.generated_at, raw.agents))
}

/// Résolution du chemin de `status.json`, identique à la v5
/// (`resolve_data_path` + `eve_dir`, sans le hook dev isolé) :
/// `EVE_DATA_DIR` si défini, sinon ProgramData si le fichier y existe
/// (migration faite), sinon le dossier historique (`EVE_CHAT_DIR` ou défaut).
pub fn resolve_status_path(
    env_data_dir: Option<&str>,
    env_chat_dir: Option<&str>,
    program_data: &Path,
    exists: &dyn Fn(&Path) -> bool,
) -> PathBuf {
    if let Some(dir) = env_data_dir.map(str::trim).filter(|d| !d.is_empty()) {
        return PathBuf::from(dir).join("status.json");
    }
    let migrated = program_data.join("status.json");
    if exists(&migrated) {
        return migrated;
    }
    let eve = env_chat_dir
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(EVE_DIR));
    eve.join("status.json")
}

fn status_path() -> PathBuf {
    resolve_status_path(
        std::env::var("EVE_DATA_DIR").ok().as_deref(),
        std::env::var("EVE_CHAT_DIR").ok().as_deref(),
        Path::new(PROGRAM_DATA_DIR),
        &|p| p.exists(),
    )
}

/// Dossier du canal executor Eve Run (commands.jsonl, results/) : non
/// migrant, `EVE_CHAT_DIR` ou dossier historique, comme la v5 (`eve_dir`).
pub(crate) fn eve_dir() -> PathBuf {
    std::env::var("EVE_CHAT_DIR")
        .ok()
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(EVE_DIR))
}

/// Chemin d'un fichier migrant T16 (token.txt, status.json...) : même
/// résolution que `resolve_status_path`, généralisée au nom de fichier.
pub(crate) fn data_path(name: &str) -> PathBuf {
    if let Ok(dir) = std::env::var("EVE_DATA_DIR") {
        let dir = dir.trim();
        if !dir.is_empty() {
            return PathBuf::from(dir).join(name);
        }
    }
    let migrated = Path::new(PROGRAM_DATA_DIR).join(name);
    if migrated.exists() {
        return migrated;
    }
    eve_dir().join(name)
}

/// Lit un fichier token (trim). L'erreur nomme le chemin, jamais la valeur ;
/// aucun token n'est créé ici (absent/vide = refus honnête).
pub(crate) fn read_token_file(path: &Path) -> Result<String, String> {
    match std::fs::read_to_string(path) {
        Ok(s) if !s.trim().is_empty() => Ok(s.trim().to_string()),
        Ok(_) => Err(format!(
            "token vide : {} (aucun token créé)",
            path.display()
        )),
        Err(e) => Err(format!(
            "token illisible : {} ({}) (aucun token créé)",
            path.display(),
            e.kind()
        )),
    }
}

/// Id unique sûr pour les fichiers résultats : préfixe + epoch ms + pid +
/// compteur processus. Alphanumérique et `-` uniquement (règle executor).
pub(crate) fn unique_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    format!("{prefix}-{ms}-{}-{n}", std::process::id())
}

/// Timestamp courant RFC3339 UTC millisecondes (format des `.meta` v5),
/// sans dépendance chrono : conversion civile directe depuis l'epoch.
pub(crate) fn now_rfc3339_utc() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    rfc3339_utc_from_ms(ms)
}

pub(crate) fn rfc3339_utc_from_ms(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let days = secs.div_euclid(86_400);
    let day_secs = secs.rem_euclid(86_400);
    let (hour, min, sec) = (day_secs / 3600, (day_secs % 3600) / 60, day_secs % 60);
    // Civil depuis les jours (algorithme de H. Hinnant).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}.{millis:03}Z")
}

/// Lecture seule du statut réel. Erreur honnête (chemin + cause) si le
/// fichier est absent ou illisible : le frontend affiche alors le mock
/// étiqueté « repli », jamais un faux réel.
#[tauri::command]
fn get_agents() -> Result<AgentsSnapshot, String> {
    let path = status_path();
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("{} absent ou illisible ({e})", path.display()))?;
    let (generated_at, agents) = parse_status(&text)?;
    Ok(AgentsSnapshot {
        generated_at,
        source_path: path.display().to_string(),
        agents,
    })
}

pub fn run() {
    tauri::Builder::default()
        .manage(pty::PtyState::default())
        .manage(chat::ChatState::default())
        .invoke_handler(tauri::generate_handler![
            get_agents,
            core::core_config,
            pty::pty_connect,
            pty::pty_write,
            pty::pty_resize,
            pty::pty_disconnect,
            eve_run::eve_run_enqueue,
            eve_run::eve_run_result,
            eve_run::eve_run_history,
            chat::chat_connect,
            chat::chat_send,
            chat::chat_typing,
            chat::chat_disconnect
        ])
        .run(tauri::generate_context!())
        .expect("erreur au démarrage d'Eve Dashboard");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_snapshot_reel_forme_v5() {
        let json = r#"{
            "generated_at": "2026-12-24T15:50:55+01:00",
            "agents": [
                {"name": "Superviseur shell seam", "task": "Prototype Tauri",
                 "status": "running", "started_at": "2026-12-24T15:50:02+01:00",
                 "progress": "Étape 1.1", "kind": "agent"},
                {"name": "Session SSH", "task": "", "status": "done",
                 "kind": "ssh", "parent": "Superviseur shell seam",
                 "command": "git status", "worktree": "mix-tauri-console",
                 "branch": "feat/mix-tauri-console", "exit_code": 0,
                 "duration_s": 3, "ssh_id": "ssh-1", "machine": "pc-cible"}
            ],
            "tasks": [{"label": "Prototype", "done": false}]
        }"#;
        let (generated_at, agents) = parse_status(json).expect("snapshot valide");
        assert_eq!(generated_at.as_deref(), Some("2026-12-24T15:50:55+01:00"));
        assert_eq!(agents.len(), 2);
        assert_eq!(agents[0].status, "running");
        assert_eq!(agents[0].worktree, None);
        assert_eq!(agents[1].kind, "ssh");
        assert_eq!(agents[1].exit_code, Some(0));
        assert_eq!(agents[1].duration_s, Some(3));
    }

    #[test]
    fn parse_snapshot_invalide_erreur_explicite() {
        assert!(parse_status("{pas du json").is_err());
        assert!(parse_status(r#"{"agents": [{"task": "sans nom"}]}"#).is_err());
    }

    #[test]
    fn resolution_chemin_comme_v5() {
        let pd = Path::new(r"C:\ProgramData\Eve\data");
        // EVE_DATA_DIR gagne toujours.
        assert_eq!(
            resolve_status_path(Some(r"D:\eve-data"), None, pd, &|_| true),
            PathBuf::from(r"D:\eve-data\status.json")
        );
        // Migration faite : ProgramData.
        assert_eq!(
            resolve_status_path(None, None, pd, &|_| true),
            PathBuf::from(r"C:\ProgramData\Eve\data\status.json")
        );
        // Avant migration : dossier historique, EVE_CHAT_DIR respecté.
        assert_eq!(
            resolve_status_path(None, None, pd, &|_| false),
            PathBuf::from(r"C:\Users\Public\eve-chat\status.json")
        );
        assert_eq!(
            resolve_status_path(None, Some(r"E:\eve-chat"), pd, &|_| false),
            PathBuf::from(r"E:\eve-chat\status.json")
        );
    }

    #[test]
    fn rfc3339_utc_aller_retour() {
        assert_eq!(rfc3339_utc_from_ms(0), "1970-01-01T00:00:00.000Z");
        // 2026-12-24T15:00:00.000Z = 1798124400000 ms (vérifié par date -u).
        assert_eq!(
            rfc3339_utc_from_ms(1_798_124_400_000),
            "2026-12-24T15:00:00.000Z"
        );
        assert_eq!(
            crate::eve_run::rfc3339_utc_ms(&rfc3339_utc_from_ms(1_798_124_400_123)),
            Some(1_798_124_400_123)
        );
    }

    #[test]
    fn unique_id_sur_pour_resultats() {
        let a = unique_id("dash-run");
        let b = unique_id("dash-run");
        assert_ne!(a, b);
        assert!(crate::eve_run::valid_command_id(&a));
    }
}

/// Batterie réelle points 1.3+1.4 (relay PTY + agent VM, executor v5,
/// serveur Eve Chat de production en lecture/envoi unique étiqueté).
/// Ignorée par défaut : lancer explicitement sur le PC avec
/// `EVE_DASHBOARD_BATTERY=1 cargo test -- --ignored --nocapture`.
/// Chaque test imprime ses preuves (codes, durées, pickups) en une ligne
/// `BATTERIE ...` par assertion majeure.
#[cfg(test)]
mod battery {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn enabled() -> bool {
        std::env::var("EVE_DASHBOARD_BATTERY").ok().as_deref() == Some("1")
    }

    fn wait_result(id: &str, timeout: Duration) -> (eve_run::CommandResult, Duration) {
        let start = Instant::now();
        loop {
            let result = eve_run::eve_run_result(id.to_string()).expect("résultat lisible");
            if result.state == "done" {
                return (result, start.elapsed());
            }
            assert!(start.elapsed() < timeout, "timeout Eve Run {id}");
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    #[test]
    #[ignore = "batterie réelle : EVE_DASHBOARD_BATTERY=1 requis"]
    fn batterie_eve_run_succes_echec_simultanes() {
        if !enabled() {
            return;
        }
        // Succès + accents UTF-8 dans la sortie.
        let ok = eve_run::eve_run_enqueue("Write-Output \"café-prototype-OK\"".into())
            .expect("enqueue succès");
        let (result, elapsed) = wait_result(&ok.id, Duration::from_secs(60));
        println!(
            "BATTERIE eve-run succes id={} exit={:?} pickup_ms={:?} total_ms={} sortie={:?}",
            ok.id,
            result.exit_code,
            result.pickup_ms,
            elapsed.as_millis(),
            result.output.trim()
        );
        assert_eq!(result.exit_code, Some(0));
        assert!(result.output.contains("café-prototype-OK"));

        // Échec : code de sortie exact.
        let ko = eve_run::eve_run_enqueue("Write-Output \"échec prototype\"; exit 7".into())
            .expect("enqueue échec");
        let (result, elapsed) = wait_result(&ko.id, Duration::from_secs(60));
        println!(
            "BATTERIE eve-run echec id={} exit={:?} pickup_ms={:?} total_ms={} sortie={:?}",
            ko.id,
            result.exit_code,
            result.pickup_ms,
            elapsed.as_millis(),
            result.output.trim()
        );
        assert_eq!(result.exit_code, Some(7));

        // Deux envois simultanés même lane : executor unique, intervalles
        // d'exécution du .meta comparés (sérialisation intra-lane attendue).
        let a = eve_run::eve_run_enqueue(
            "Start-Sleep -Milliseconds 900; Write-Output \"simultane-A\"".into(),
        )
        .expect("enqueue A");
        let b = eve_run::eve_run_enqueue(
            "Start-Sleep -Milliseconds 900; Write-Output \"simultane-B\"".into(),
        )
        .expect("enqueue B");
        let (ra, _) = wait_result(&a.id, Duration::from_secs(60));
        let (rb, _) = wait_result(&b.id, Duration::from_secs(60));
        let interval = |r: &eve_run::CommandResult| {
            let meta = r.meta.as_ref().expect("meta présent");
            (
                eve_run::rfc3339_utc_ms(meta["start_ts"].as_str().unwrap()).unwrap(),
                eve_run::rfc3339_utc_ms(meta["end_ts"].as_str().unwrap()).unwrap(),
                meta["lane"].clone(),
                meta["queue_depth"].clone(),
            )
        };
        let (a_start, a_end, a_lane, a_depth) = interval(&ra);
        let (b_start, b_end, b_lane, b_depth) = interval(&rb);
        let overlap = a_start < b_end && b_start < a_end;
        println!("BATTERIE eve-run simultanes A=[{a_start},{a_end}] lane={a_lane} depth={a_depth} pickup_ms={:?} B=[{b_start},{b_end}] lane={b_lane} depth={b_depth} pickup_ms={:?} chevauchement={overlap}",
            ra.pickup_ms, rb.pickup_ms);
        assert_eq!(ra.exit_code, Some(0));
        assert_eq!(rb.exit_code, Some(0));
        assert!(ra.output.contains("simultane-A"));
        assert!(rb.output.contains("simultane-B"));

        // Historique réel : les commandes du prototype y figurent.
        let history = eve_run::eve_run_history(Some(8)).expect("historique");
        println!(
            "BATTERIE eve-run historique entrees={} ids={:?}",
            history.len(),
            history.iter().map(|h| h.id.as_str()).collect::<Vec<_>>()
        );
        assert!(history.iter().any(|h| h.id == ok.id));
    }

    #[test]
    #[ignore = "batterie réelle : EVE_DASHBOARD_BATTERY=1 requis"]
    fn batterie_chat_historique_presence_envoi_reconnexion() {
        if !enabled() {
            return;
        }
        let (tx, rx) = mpsc::channel::<chat::ChatEvent>();
        let sink: chat::ChatEmit = std::sync::Arc::new(move |event| {
            let _ = tx.send(event);
        });
        let (cmd_tx, cmd_rx) = mpsc::channel::<chat::ChatCmd>();
        let thread = std::thread::spawn(move || chat::run_chat(&sink, 1, cmd_rx));

        let mut history_count = None;
        let mut presence = None;
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline && (history_count.is_none() || presence.is_none()) {
            if let Ok(event) = rx.recv_timeout(Duration::from_secs(2)) {
                match event.kind {
                    "history" => history_count = event.messages.map(|m| m.len()),
                    "presence" => presence = Some((event.eve, event.client)),
                    "status" => println!(
                        "BATTERIE chat statut={:?} detail={:?}",
                        event.state, event.detail
                    ),
                    _ => {}
                }
            }
        }
        println!("BATTERIE chat historique_messages={history_count:?} presence={presence:?}");
        assert!(history_count.is_some(), "historique chat reçu");
        assert!(presence.is_some(), "présence chat reçue");

        // Envoi unique clairement étiqueté prototype, confirmé par send_ok
        // (le serveur ne rediffuse pas l'écho à l'émetteur). Si
        // EVE_DASHBOARD_CHAT_MARKER est posé, aucun envoi : on vérifie
        // seulement que ce marqueur déjà envoyé est dans l'historique
        // (batterie rejouable sans spammer Mathieux).
        if let Ok(marker) = std::env::var("EVE_DASHBOARD_CHAT_MARKER") {
            if !marker.trim().is_empty() {
                let mut found = false;
                let deadline = Instant::now() + Duration::from_secs(20);
                // L'historique initial a déjà été consommé ci-dessus sans
                // inspection du contenu : reconnecter pour le relire.
                cmd_tx.send(chat::ChatCmd::Close).expect("close cmd");
                thread.join().expect("thread chat terminé");
                let (tx2, rx2) = mpsc::channel::<chat::ChatEvent>();
                let sink2: chat::ChatEmit = std::sync::Arc::new(move |event| {
                    let _ = tx2.send(event);
                });
                let (cmd_tx2, cmd_rx2) = mpsc::channel::<chat::ChatCmd>();
                let thread2 = std::thread::spawn(move || chat::run_chat(&sink2, 2, cmd_rx2));
                while Instant::now() < deadline && !found {
                    if let Ok(event) = rx2.recv_timeout(Duration::from_secs(2)) {
                        if event.kind == "history" {
                            if let Some(messages) = event.messages {
                                found = messages.iter().any(|m| m.text.contains(marker.trim()));
                                println!("BATTERIE chat marqueur_existant historique={} retrouve={found}", messages.len());
                            }
                        }
                    }
                }
                cmd_tx2.send(chat::ChatCmd::Close).expect("close cmd 2");
                thread2.join().expect("thread chat 2 terminé");
                assert!(
                    found,
                    "marqueur retrouvé dans l'historique après reconnexion"
                );
                return;
            }
        }
        let marker = format!("prototype-dashboard-test-{}", unique_id("batterie"));
        let text = format!(
            "[prototype Eve Dashboard 1.4, test unique, aucune réponse nécessaire] {marker}"
        );
        let id = chat::new_message_id();
        cmd_tx
            .send(chat::ChatCmd::Send {
                id: id.clone(),
                text,
            })
            .expect("envoi cmd");
        let mut send_ok = false;
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline && !send_ok {
            if let Ok(event) = rx.recv_timeout(Duration::from_secs(2)) {
                if event.kind == "send_ok" && event.id.as_deref() == Some(id.as_str()) {
                    send_ok = true;
                }
                if event.kind == "send_failed" {
                    panic!("envoi chat échoué");
                }
            }
        }
        println!("BATTERIE chat envoi id={id} send_ok={send_ok} marqueur={marker}");
        assert!(send_ok);

        // Coupure client puis reconnexion : le message doit revenir dans
        // l'historique (round-trip serveur prouvé, sans redémarrer le serveur).
        cmd_tx.send(chat::ChatCmd::Close).expect("close cmd");
        thread.join().expect("thread chat terminé");
        let (tx2, rx2) = mpsc::channel::<chat::ChatEvent>();
        let sink2: chat::ChatEmit = std::sync::Arc::new(move |event| {
            let _ = tx2.send(event);
        });
        let (cmd_tx2, cmd_rx2) = mpsc::channel::<chat::ChatCmd>();
        let thread2 = std::thread::spawn(move || chat::run_chat(&sink2, 2, cmd_rx2));
        let mut found = false;
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline && !found {
            if let Ok(event) = rx2.recv_timeout(Duration::from_secs(2)) {
                if event.kind == "history" {
                    if let Some(messages) = event.messages {
                        found = messages
                            .iter()
                            .any(|m| m.id == id && m.text.contains(&marker));
                        println!(
                            "BATTERIE chat reconnexion historique={} message_retrouve={found}",
                            messages.len()
                        );
                    }
                }
            }
        }
        cmd_tx2.send(chat::ChatCmd::Close).expect("close cmd 2");
        thread2.join().expect("thread chat 2 terminé");
        assert!(
            found,
            "message retrouvé dans l'historique après reconnexion"
        );
    }

    struct PtyCapture {
        rx: mpsc::Receiver<pty::PtyEvent>,
        output: Vec<u8>,
        statuses: Vec<(String, String)>,
    }

    impl PtyCapture {
        fn pump(&mut self, wait: Duration) {
            let deadline = Instant::now() + wait;
            while Instant::now() < deadline {
                if let Ok(event) = self.rx.recv_timeout(Duration::from_millis(100)) {
                    self.absorb(event);
                }
            }
        }
        fn absorb(&mut self, event: pty::PtyEvent) {
            use base64::{engine::general_purpose::STANDARD, Engine as _};
            match event.kind {
                "output" => {
                    if let Some(data) = event.data_b64 {
                        if let Ok(bytes) = STANDARD.decode(data) {
                            self.output.extend(bytes);
                        }
                    }
                }
                _ => self.statuses.push((
                    event.state.unwrap_or("?").to_string(),
                    event.detail.unwrap_or_default(),
                )),
            }
        }
        fn text(&self) -> String {
            String::from_utf8_lossy(&self.output).to_string()
        }
        fn wait_for(&mut self, needle: &str, timeout: Duration) -> bool {
            let deadline = Instant::now() + timeout;
            while Instant::now() < deadline {
                if self.text().contains(needle) {
                    return true;
                }
                if let Ok(event) = self.rx.recv_timeout(Duration::from_millis(200)) {
                    self.absorb(event);
                }
            }
            self.text().contains(needle)
        }
        fn wait_status(&mut self, state: &str, timeout: Duration) -> bool {
            let deadline = Instant::now() + timeout;
            while Instant::now() < deadline {
                if self.statuses.iter().any(|(s, _)| s == state) {
                    return true;
                }
                if let Ok(event) = self.rx.recv_timeout(Duration::from_millis(200)) {
                    self.absorb(event);
                }
            }
            self.statuses.iter().any(|(s, _)| s == state)
        }
    }

    fn pty_session(
        generation: u64,
        cols: u16,
        rows: u16,
    ) -> (
        mpsc::Sender<pty::PtyCmd>,
        PtyCapture,
        std::thread::JoinHandle<()>,
    ) {
        let (tx, rx) = mpsc::channel::<pty::PtyEvent>();
        let sink: pty::PtyEmit = std::sync::Arc::new(move |event| {
            let _ = tx.send(event);
        });
        let (cmd_tx, cmd_rx) = mpsc::channel::<pty::PtyCmd>();
        let thread =
            std::thread::spawn(move || pty::run_pty(&sink, generation, cols, rows, cmd_rx));
        (
            cmd_tx,
            PtyCapture {
                rx,
                output: Vec::new(),
                statuses: Vec::new(),
            },
            thread,
        )
    }

    #[test]
    #[ignore = "batterie réelle : EVE_DASHBOARD_BATTERY=1 requis"]
    fn batterie_pty_echo_accents_resize_ctrlc_flood_exit_reconnexion() {
        if !enabled() {
            return;
        }
        let (cmd, mut cap, thread) = pty_session(1, 100, 30);
        let connected = cap.wait_status("connected", Duration::from_secs(20));
        println!("BATTERIE pty statuts={:?}", cap.statuses);
        assert!(
            connected,
            "PTY connecté (agent VM requis) : {:?}",
            cap.statuses
        );

        // Echo + accents UTF-8.
        cmd.send(pty::PtyCmd::Input("echo café-prototype-$((40+2))\n".into()))
            .unwrap();
        assert!(
            cap.wait_for("café-prototype-42", Duration::from_secs(10)),
            "echo accents"
        );
        cap.pump(Duration::from_millis(800));
        println!("BATTERIE pty echo_accents=ok");

        // Resize puis stty size.
        cmd.send(pty::PtyCmd::Resize(120, 40)).unwrap();
        std::thread::sleep(Duration::from_millis(400));
        cmd.send(pty::PtyCmd::Input("stty size\n".into())).unwrap();
        assert!(
            cap.wait_for("40 120", Duration::from_secs(10)),
            "stty size 40 120, sortie: {}",
            cap.text()
        );
        println!("BATTERIE pty resize_stty=40x120 ok");

        // Ctrl+C sur sleep : le shell doit reprendre la main.
        cmd.send(pty::PtyCmd::Input("sleep 30\n".into())).unwrap();
        std::thread::sleep(Duration::from_millis(800));
        cmd.send(pty::PtyCmd::Input("\u{3}".into())).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        cmd.send(pty::PtyCmd::Input("echo apres-ctrlc-$((40+2))\n".into()))
            .unwrap();
        assert!(
            cap.wait_for("apres-ctrlc-42", Duration::from_secs(10)),
            "Ctrl+C puis echo"
        );
        println!("BATTERIE pty ctrlc=ok");

        // Flood raisonnable : 2000 lignes, fin de flux reçue.
        let flood_start = Instant::now();
        cmd.send(pty::PtyCmd::Input(
            "seq 1 2000; echo FIN-FLOOD-$((40+2))\n".into(),
        ))
        .unwrap();
        assert!(
            cap.wait_for("FIN-FLOOD-42", Duration::from_secs(30)),
            "flood terminé"
        );
        cap.pump(Duration::from_millis(500));
        let flood_text = cap.text();
        let flood_lines = flood_text
            .lines()
            .filter(|l| l.trim().parse::<u32>().is_ok())
            .count();
        println!(
            "BATTERIE pty flood=2000 lignes en {} ms, octets_recus={}, lignes_numeriques={}",
            flood_start.elapsed().as_millis(),
            cap.output.len(),
            flood_lines
        );
        assert!(
            flood_lines >= 1990,
            "flood incomplet: {flood_lines} lignes, fin de sortie: {}",
            flood_text
                .chars()
                .rev()
                .take(500)
                .collect::<String>()
                .chars()
                .rev()
                .collect::<String>()
        );

        // exit du shell : statut closed avec code, thread terminé.
        cmd.send(pty::PtyCmd::Input("exit 3\n".into())).unwrap();
        assert!(
            cap.wait_status("closed", Duration::from_secs(15)),
            "exit closed : {:?}",
            cap.statuses
        );
        thread.join().expect("thread pty terminé après exit");
        println!("BATTERIE pty exit statuts={:?}", cap.statuses);

        // Reconnexion : nouvelle session, echo, fermeture volontaire.
        // L'agent se reconnecte au relay avec backoff 1 s : réessayer.
        let mut reconnected = false;
        for attempt in 1..=5 {
            std::thread::sleep(Duration::from_secs(2));
            let (cmd2, mut cap2, thread2) = pty_session(2, 80, 24);
            if cap2.wait_status("connected", Duration::from_secs(10)) {
                cmd2.send(pty::PtyCmd::Input(
                    "echo reconnexion-PTY-$((40+2))\n".into(),
                ))
                .unwrap();
                reconnected = cap2.wait_for("reconnexion-PTY-42", Duration::from_secs(10));
                cmd2.send(pty::PtyCmd::Close).unwrap();
                assert!(
                    cap2.wait_status("closed", Duration::from_secs(10)),
                    "close volontaire"
                );
                thread2.join().expect("thread pty 2 terminé");
                println!(
                    "BATTERIE pty reconnexion tentative={attempt} ok={reconnected} statuts={:?}",
                    cap2.statuses
                );
                break;
            }
            println!(
                "BATTERIE pty reconnexion tentative={attempt} statuts={:?}",
                cap2.statuses
            );
            let _ = cmd2.send(pty::PtyCmd::Close);
            let _ = thread2.join();
        }
        assert!(reconnected, "reconnexion PTY après exit");
    }

    #[test]
    #[ignore = "batterie réelle : EVE_DASHBOARD_BATTERY=1 requis"]
    fn batterie_pty_slot_occupe_session_existante_intacte() {
        if !enabled() {
            return;
        }
        let (cmd1, mut cap1, thread1) = pty_session(11, 80, 24);
        assert!(
            cap1.wait_status("connected", Duration::from_secs(20)),
            "session 1 connectée : {:?}",
            cap1.statuses
        );
        // Deuxième browser pendant que le slot est occupé : refus duplicate,
        // la session existante ne doit pas être touchée.
        let (_cmd2, mut cap2, thread2) = pty_session(12, 80, 24);
        let refused = cap2.wait_status("error", Duration::from_secs(15));
        println!(
            "BATTERIE pty slot_occupe refuse={refused} statuts2={:?}",
            cap2.statuses
        );
        assert!(refused, "second browser refusé");
        assert!(
            cap2.statuses.iter().any(|(_, d)| d.contains("déjà occupé")),
            "motif duplicate traduit : {:?}",
            cap2.statuses
        );
        thread2.join().expect("thread session 2 terminé");
        cmd1.send(pty::PtyCmd::Input("echo slot-intact-$((40+2))\n".into()))
            .unwrap();
        assert!(
            cap1.wait_for("slot-intact-42", Duration::from_secs(10)),
            "session existante intacte après refus"
        );
        println!("BATTERIE pty slot_occupe session1_intacte=ok");
        cmd1.send(pty::PtyCmd::Close).unwrap();
        assert!(
            cap1.wait_status("closed", Duration::from_secs(10)),
            "close session 1"
        );
        thread1.join().expect("thread session 1 terminé");
    }
}
