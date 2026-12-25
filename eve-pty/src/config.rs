//! Configuration par environnement, partagée relay/agent.
//! Le token n'est jamais loggué ni créé : absent ou vide = refus de démarrer.

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

/// Fichier token (variable EVE_PTY_TOKEN_FILE), sinon defaut par OS.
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

/// Binds relay restreints : browser = loopback uniquement, agent = loopback
/// ou tailnet (CGNAT 100.64-127.x.x/10, ULA Tailscale fd7a:115c:a1e0::/48).
/// Un override hors de ces plages refuse le démarrage : le token est la
/// seule barrière, pas d'exposition LAN/WAN par erreur de configuration.
pub fn validate_bind(role: &str, bind: &str) -> Result<SocketAddr, String> {
    let addr: SocketAddr = bind
        .parse()
        .map_err(|_| format!("bind {role} {bind} illisible (IP:port attendu)"))?;
    let ip = addr.ip();
    let tailnet = match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 100 && (64..=127).contains(&o[1])
        }
        IpAddr::V6(v6) => {
            let seg = v6.segments();
            seg[0] == 0xfd7a && seg[1] == 0x115c && seg[2] == 0xa1e0
        }
    };
    let ok = ip.is_loopback() || (role == "agent" && tailnet);
    if ok {
        Ok(addr)
    } else if role == "agent" {
        Err(format!(
            "bind agent {bind} refusé : loopback ou tailnet (100.64-127.x.x/10) uniquement"
        ))
    } else {
        Err(format!("bind {role} {bind} refusé : loopback uniquement"))
    }
}

/// Deadline handshake+auth relay (défaut 5 s), surcharge tests en ms.
pub fn handshake_timeout() -> Duration {
    std::env::var("EVE_PTY_HANDSHAKE_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|ms| *ms > 0)
        .map(Duration::from_millis)
        .unwrap_or(Duration::from_secs(5))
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

    #[test]
    fn binds_restraints_loopback_tailnet() {
        assert!(validate_bind("browser", "127.0.0.1:8767").is_ok());
        assert!(validate_bind("browser", "[::1]:8767").is_ok());
        assert!(validate_bind(
            "browser",
            &format!("{}:8767", std::net::IpAddr::from([100, 108, 3, 3]))
        )
        .is_err());
        assert!(validate_bind("browser", "0.0.0.0:8767").is_err());
        assert!(validate_bind(
            "agent",
            &format!("{}:8768", std::net::IpAddr::from([100, 108, 3, 3]))
        )
        .is_ok());
        assert!(validate_bind("agent", "127.0.0.1:8768").is_ok());
        assert!(validate_bind("agent", "192.168.1.10:8768").is_err());
        assert!(validate_bind(
            "agent",
            &format!("{}:8768", std::net::IpAddr::from([100, 200, 3, 3]))
        )
        .is_err());
        assert!(validate_bind("agent", "0.0.0.0:8768").is_err());
        assert!(validate_bind("agent", "localhost:8768").is_err());
    }
}
