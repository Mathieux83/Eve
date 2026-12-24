//! Configuration par environnement, partagée relay/agent.
//! Le token n'est jamais loggué ni créé : absent ou vide = refus de démarrer.

use std::path::PathBuf;
use std::time::Duration;

/// Chemin du fichier token : EVE_PTY_TOKEN_FILE, sinon défaut par OS.
pub fn token_path() -> PathBuf {
    if let Ok(p) = std::env::var("EVE_PTY_TOKEN_FILE") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    #[cfg(windows)]
    {
        PathBuf::from(r"C:\Users\Public\eve-chat\pty-token.txt")
    }
    #[cfg(not(windows))]
    {
        let home = std::env::var("HOME").unwrap_or_default();
        PathBuf::from(home).join("workspace/eve-chat-v2/pty-token.txt")
    }
}

/// Lit le token (trim). Erreur claire si absent/vide ; ne crée rien.
pub fn read_token() -> Result<String, String> {
    let path = token_path();
    match std::fs::read_to_string(&path) {
        Ok(s) if !s.trim().is_empty() => Ok(s.trim().to_string()),
        Ok(_) => Err(format!(
            "token vide : {} — démarrage refusé (aucun token créé)",
            path.display()
        )),
        Err(e) => Err(format!(
            "token illisible : {} ({}) — démarrage refusé (aucun token créé)",
            path.display(),
            e.kind()
        )),
    }
}

/// Adresse d'écoute/connexion : variable d'env ou défaut.
pub fn addr(env_name: &str, default: &str) -> String {
    match std::env::var(env_name) {
        Ok(v) if !v.trim().is_empty() => v.trim().to_string(),
        _ => default.to_string(),
    }
}

/// Idle timeout (défaut 15 min), EVE_PTY_IDLE_TIMEOUT_SECS pour les tests.
pub fn idle_timeout() -> Duration {
    let secs = std::env::var("EVE_PTY_IDLE_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|s| *s > 0)
        .unwrap_or(15 * 60);
    Duration::from_secs(secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_defaut_15_min() {
        std::env::remove_var("EVE_PTY_IDLE_TIMEOUT_SECS");
        assert_eq!(idle_timeout(), Duration::from_secs(900));
    }

    #[test]
    fn addr_defaut_et_override() {
        std::env::remove_var("EVE_PTY_TEST_ADDR");
        assert_eq!(addr("EVE_PTY_TEST_ADDR", "127.0.0.1:1"), "127.0.0.1:1");
        std::env::set_var("EVE_PTY_TEST_ADDR", "127.0.0.1:2");
        assert_eq!(addr("EVE_PTY_TEST_ADDR", "127.0.0.1:1"), "127.0.0.1:2");
        std::env::remove_var("EVE_PTY_TEST_ADDR");
    }
}
