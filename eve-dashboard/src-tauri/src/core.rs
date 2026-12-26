//! Provisionnement Eve Core (fix liaisons 25/12/2026).
//!
//! Cause prouvée : l'exe ne lisait le jeton Core que dans le stockage
//! local WebView2 (`eve-core-token`) ou `VITE_EVE_CORE_TOKEN` ; un profil
//! vierge ne tentait donc aucune connexion, et le défaut
//! `ws://127.0.0.1:2027/ws` clair ne correspondait plus au shadow TLS.
//!
//! Même patron que le chat/PTY : Rust lit le fichier token sur le PC.
//! Différence assumée : les clients WebSocket Core (agents, monitor)
//! vivent côté frontend, donc `core_config` renvoie URL WSS tailnet +
//! client + jeton au frontend, qui ne le garde qu'en mémoire (jamais
//! journalisé, jamais persisté). Aucun jeton n'est créé ici : fichier
//! absent ou vide = erreur honnête nommant les chemins essayés.

use serde::Serialize;
use std::path::{Path, PathBuf};

use crate::read_token_file;

/// Nom tailnet du PC injecte au build (EVE_CORE_HOST), jamais en dur dans
/// le depot. Au runtime, EVE_CORE_HOST (meme nom) prime sur cette valeur ;
/// sans les deux, repli loopback (dev local sans certificat).
const BUILD_CORE_HOST: Option<&str> = option_env!("EVE_CORE_HOST");

const CLIENT_ID: &str = "dashboard-pc";
/// Dossier de donnees Eve Core cible (service, D1) : prioritaire sur le
/// shadow des qu un jeton y existe.
const PROGRAM_DATA_CORE_DIR: &str = r"C:\ProgramData\Eve\core";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CoreConfig {
    pub url: String,
    pub client_id: String,
    pub token: String,
}

fn valid_tailnet_host(host: &str) -> bool {
    host.ends_with(".ts.net")
        && host.len() > ".ts.net".len()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        && !host.starts_with(".")
        && !host.contains("..")
}

pub fn default_core_url(build_host: Option<&str>) -> String {
    match build_host.map(str::trim).filter(|h| valid_tailnet_host(h)) {
        Some(host) => format!("wss://{host}:2027/ws"),
        None => "ws://127.0.0.1:2027/ws".to_string(),
    }
}

/// URL Core : surcharge EVE_CORE_URL acceptee uniquement vers un nom
/// tailnet en WSS port 2027 ou le loopback (dev) ; sinon host runtime
/// EVE_CORE_HOST valide, sinon host bake au build, sinon loopback.
/// Le jeton ne doit jamais partir vers un hote arbitraire.
pub fn core_url(env: Option<&str>, runtime_host: Option<&str>, build_host: Option<&str>) -> String {
    let valid_override = |url: &str| -> bool {
        if url.starts_with("ws://127.0.0.1:") || url.starts_with("wss://127.0.0.1:") {
            return true;
        }
        let Some(rest) = url.strip_prefix("wss://") else {
            return false;
        };
        let host_port = rest.split("/").next().unwrap_or("");
        match host_port.rsplit_once(":") {
            Some((host, "2027")) => valid_tailnet_host(host),
            _ => false,
        }
    };
    match env.map(str::trim).filter(|u| !u.is_empty()) {
        Some(url) if valid_override(url) => url.to_string(),
        _ => default_core_url(
            runtime_host
                .filter(|h| valid_tailnet_host(h.trim()))
                .or(build_host),
        ),
    }
}

/// Chemins candidats du fichier jeton, par priorité :
/// `EVE_CORE_TOKEN_FILE`, `EVE_CORE_DATA_DIR/dashboard-pc.token`,
/// ProgramData (cible service), puis shadow actuel sous le profil.
pub fn token_candidates(
    env_token_file: Option<&str>,
    env_data_dir: Option<&str>,
    user_profile: Option<&str>,
    program_data: &Path,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(file) = env_token_file.map(str::trim).filter(|f| !f.is_empty()) {
        candidates.push(PathBuf::from(file));
    }
    if let Some(dir) = env_data_dir.map(str::trim).filter(|d| !d.is_empty()) {
        candidates.push(PathBuf::from(dir).join("dashboard-pc.token"));
    }
    candidates.push(program_data.join("dashboard-pc.token"));
    if let Some(profile) = user_profile.map(str::trim).filter(|p| !p.is_empty()) {
        candidates.push(
            PathBuf::from(profile)
                .join(r"Documents\DEV\eve\work\eve-core-shadow-data\dashboard-pc.token"),
        );
    }
    candidates
}

/// Premier fichier existant gagne ; son erreur (vide/illisible) est
/// propagée telle quelle. Aucun candidat présent = refus honnête.
pub fn load_core_config(candidates: &[PathBuf], url: &str) -> Result<CoreConfig, String> {
    for path in candidates {
        if path.exists() {
            let token = read_token_file(path)?;
            return Ok(CoreConfig {
                url: url.to_string(),
                client_id: CLIENT_ID.to_string(),
                token,
            });
        }
    }
    let tried = candidates
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(" ; ");
    Err(format!(
        "jeton Eve Core introuvable : dashboard-pc.token absent (essayé : {tried}) ; aucun jeton créé, vérifiez Eve Core prod ou EVE_CORE_DATA_DIR"
    ))
}

/// Configuration Core pour le frontend. Le jeton n'est ni journalisé ni
/// affiché ; le frontend le garde en mémoire uniquement.
#[tauri::command]
pub fn core_config() -> Result<CoreConfig, String> {
    let candidates = token_candidates(
        std::env::var("EVE_CORE_TOKEN_FILE").ok().as_deref(),
        std::env::var("EVE_CORE_DATA_DIR").ok().as_deref(),
        std::env::var("USERPROFILE").ok().as_deref(),
        Path::new(PROGRAM_DATA_CORE_DIR),
    );
    let runtime_host = std::env::var("EVE_CORE_HOST").ok();
    let url = core_url(
        std::env::var("EVE_CORE_URL").ok().as_deref(),
        runtime_host.as_deref(),
        BUILD_CORE_HOST,
    );
    let result = load_core_config(&candidates, &url);
    log_provisioning(&result);
    result
}

/// Journal de provisionnement (diagnostic liaisons) : résultat et URL,
/// jamais la valeur du jeton. Best-effort, dossier de profil de l'app.
fn log_provisioning(result: &Result<CoreConfig, String>) {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let dir = PathBuf::from(local).join("fr.mathieux.eve-dashboard");
    let _ = std::fs::create_dir_all(&dir);
    let line = match result {
        Ok(config) => format!(
            "{} core_config ok url={} client={}\n",
            crate::now_rfc3339_utc(),
            config.url,
            config.client_id
        ),
        Err(error) => format!("{} core_config erreur: {error}\n", crate::now_rfc3339_utc()),
    };
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("core-config.log"))
    {
        let _ = file.write_all(line.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("eve-dashboard-core-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dossier temporaire");
        dir
    }

    #[test]
    fn profil_vierge_fichier_present_connecte_defaut_wss_tailnet() {
        let dir = temp_dir("present");
        let token_file = dir.join("dashboard-pc.token");
        std::fs::write(&token_file, "jeton-fichier\n").expect("écriture jeton test");
        let config = load_core_config(&[token_file], &core_url(None, None, Some("pc.exemple.ts.net")))
            .expect("config chargée");
        assert_eq!(config.url, "wss://pc.exemple.ts.net:2027/ws");
        assert_eq!(config.client_id, "dashboard-pc");
        assert_eq!(config.token, "jeton-fichier");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fichier_absent_etat_honnete_sans_jeton_cree() {
        let dir = temp_dir("absent");
        let missing = dir.join("dashboard-pc.token");
        let err = load_core_config(std::slice::from_ref(&missing), &default_core_url(None))
            .expect_err("absence refusée");
        assert!(err.contains("dashboard-pc.token absent"), "{err}");
        assert!(err.contains(&missing.display().to_string()), "{err}");
        assert!(!missing.exists(), "aucun jeton créé");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn candidats_priorite_env_puis_programdata_puis_shadow() {
        let candidates = token_candidates(
            Some(r"D:\jeton.token"),
            Some(r"D:\core-data"),
            Some(r"D:\profil-test"),
            Path::new(r"C:\ProgramData\Eve\core"),
        );
        assert_eq!(
            candidates,
            vec![
                PathBuf::from(r"D:\jeton.token"),
                PathBuf::from(r"D:\core-data\dashboard-pc.token"),
                PathBuf::from(r"C:\ProgramData\Eve\core\dashboard-pc.token"),
                PathBuf::from(
                    r"D:\profil-test\Documents\DEV\eve\work\eve-core-shadow-data\dashboard-pc.token"
                ),
            ]
        );
    }

    #[test]
    fn url_surcharge_refusee_hors_tailnet_et_loopback() {
        let build = Some("pc.exemple.ts.net");
        assert_eq!(core_url(None, None, build), "wss://pc.exemple.ts.net:2027/ws");
        assert_eq!(core_url(None, None, None), "ws://127.0.0.1:2027/ws");
        assert_eq!(
            core_url(Some("wss://evil.example:2027/ws"), None, build),
            "wss://pc.exemple.ts.net:2027/ws"
        );
        assert_eq!(
            core_url(Some("wss://autre.exemple.ts.net:9999/ws"), None, build),
            "wss://pc.exemple.ts.net:2027/ws"
        );
        assert_eq!(
            core_url(Some("ws://127.0.0.1:2027/ws"), None, build),
            "ws://127.0.0.1:2027/ws"
        );
    }

    #[test]
    fn host_runtime_prime_sur_build_et_invalide_retombe_sur_build() {
        let build = Some("build.exemple.ts.net");
        assert_eq!(
            core_url(None, Some("runtime.exemple.ts.net"), build),
            "wss://runtime.exemple.ts.net:2027/ws"
        );
        assert_eq!(
            core_url(None, Some("evil.example"), build),
            "wss://build.exemple.ts.net:2027/ws"
        );
        assert_eq!(
            core_url(None, Some("  "), build),
            "wss://build.exemple.ts.net:2027/ws"
        );
        assert_eq!(
            core_url(
                Some("wss://url.exemple.ts.net:2027/ws"),
                Some("runtime.exemple.ts.net"),
                build
            ),
            "wss://url.exemple.ts.net:2027/ws"
        );
    }
}
