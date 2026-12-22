//! Configuration du bridge par variables d'environnement.
//!
//! Aucune valeur personnelle (hôte, chemin, nom) n'est codée en dur :
//! chaque réglage vient de l'environnement du processus, avec un défaut
//! neutre. Voir `README.md` et `.env.example` pour le contrat complet.
//! Une valeur vide est traitée comme absente ; un port illisible retombe
//! sur son défaut plutôt que d'empêcher le démarrage. Les noms
//! d'expéditeur suivent la même validation que côté PC (1 à 32
//! caractères ASCII alphanumériques, `-`, `_` ou `.`, sinon défaut ;
//! `system` et l'égalité utilisateur/agent forcent les défauts). Les
//! chemins relatifs sont absolutisés sur le répertoire courant au
//! démarrage, pour ne pas dépendre d'un changement de cwd ultérieur.

use std::path::PathBuf;

/// Réglages effectifs du bridge (contrat figé, voir README).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Hôte du serveur de chat (`EVE_TARGET_HOST`).
    pub target_host: String,
    /// Port du serveur de chat (`EVE_TARGET_PORT`).
    pub target_port: u16,
    /// Port du proxy tunnel local (`EVE_PROXY_PORT`) ; l'hôte du proxy
    /// reste lu dans `HTTPS_PROXY`.
    pub proxy_port: u16,
    /// Répertoire d'état du bridge (`EVE_STATE_DIR`) : token par défaut,
    /// inbox, registre de statut, file d'écriture, journal, settings.
    pub state_dir: PathBuf,
    /// Fichier contenant le token partagé (`EVE_TOKEN_FILE`).
    pub token_file: PathBuf,
    /// Répertoire des 7 fichiers de configuration de l'agent et cwd des
    /// commandes (`EVE_HOME_DIR`, défaut `$HOME`).
    pub home_dir: PathBuf,
    /// Répertoire des skills inventoriés (`EVE_SKILLS_DIR`).
    pub skills_dir: PathBuf,
    /// Snapshot de statut des agents (`EVE_STATUS_SOURCE`, défaut
    /// `$EVE_STATE_DIR/status-source.json`) : même variable que les
    /// scripts VM qui l'écrivent.
    pub status_source: PathBuf,
    /// Nom d'expéditeur de l'utilisateur dans le protocole
    /// (`EVE_USER_NAME`) : ses messages `msg` alimentent l'inbox.
    pub user_name: String,
    /// Nom d'expéditeur de l'agent dans le protocole et nom affiché par
    /// défaut (`EVE_AGENT_NAME`).
    pub agent_name: String,
}

impl Config {
    /// Configuration lue dans l'environnement du processus.
    pub fn from_env() -> Self {
        Self::from_getter(|key| std::env::var(key).ok())
    }

    /// Configuration construite depuis un lecteur de variables injecté
    /// (testable sans toucher à l'environnement du processus).
    pub fn from_getter(get: impl Fn(&str) -> Option<String>) -> Self {
        let val = |key: &str| {
            get(key)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let port = |key: &str, default: u16| {
            val(key)
                .and_then(|v| v.parse::<u16>().ok())
                .filter(|p| *p != 0)
                .unwrap_or(default)
        };
        let home_env = val("HOME").map(PathBuf::from);
        let home_dir = absolutize(
            val("EVE_HOME_DIR")
                .map(PathBuf::from)
                .or_else(|| home_env.clone())
                .unwrap_or_default(),
        );
        // Les défauts d'état/skills sont ancrés sur $HOME (contrat) ;
        // à défaut de HOME, sur EVE_HOME_DIR s'il est fourni.
        let base = home_env.unwrap_or_else(|| home_dir.clone());
        let state_dir = absolutize(
            val("EVE_STATE_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| base.join(".local/state/eve")),
        );
        let token_file = absolutize(
            val("EVE_TOKEN_FILE")
                .map(PathBuf::from)
                .unwrap_or_else(|| state_dir.join("token.txt")),
        );
        let skills_dir = absolutize(
            val("EVE_SKILLS_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| base.join(".config/eve/skills")),
        );
        let status_source = absolutize(
            val("EVE_STATUS_SOURCE")
                .map(PathBuf::from)
                .unwrap_or_else(|| state_dir.join("status-source.json")),
        );
        let (user_name, agent_name) = eve_chat_common::sender_names(
            val("EVE_USER_NAME").as_deref(),
            val("EVE_AGENT_NAME").as_deref(),
        );
        Self {
            target_host: val("EVE_TARGET_HOST").unwrap_or_else(|| "127.0.0.1".to_string()),
            target_port: port("EVE_TARGET_PORT", 8765),
            proxy_port: port("EVE_PROXY_PORT", 3130),
            state_dir,
            token_file,
            home_dir,
            skills_dir,
            status_source,
            user_name,
            agent_name,
        }
    }
}

/// Absolutise un chemin relatif sur le répertoire courant (au
/// démarrage) ; un chemin déjà absolu, ou un cwd illisible, le laisse
/// tel quel.
fn absolutize(path: PathBuf) -> PathBuf {
    if path.as_os_str().is_empty() || path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(&path))
            .unwrap_or(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config_from(pairs: &[(&str, &str)]) -> Config {
        let map: std::collections::HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Config::from_getter(|key| map.get(key).cloned())
    }

    #[test]
    fn defauts_neutres() {
        let cfg = config_from(&[("HOME", "/home/user")]);
        assert_eq!(cfg.target_host, "127.0.0.1");
        assert_eq!(cfg.target_port, 8765);
        assert_eq!(cfg.proxy_port, 3130);
        assert_eq!(cfg.state_dir, PathBuf::from("/home/user/.local/state/eve"));
        assert_eq!(
            cfg.token_file,
            PathBuf::from("/home/user/.local/state/eve/token.txt")
        );
        assert_eq!(cfg.home_dir, PathBuf::from("/home/user"));
        assert_eq!(
            cfg.skills_dir,
            PathBuf::from("/home/user/.config/eve/skills")
        );
        assert_eq!(cfg.user_name, "user");
        assert_eq!(cfg.agent_name, "agent");
    }

    #[test]
    fn surcharges_completes() {
        let cfg = config_from(&[
            ("HOME", "/home/user"),
            ("EVE_TARGET_HOST", "chat.example.invalid"),
            ("EVE_TARGET_PORT", "9000"),
            ("EVE_PROXY_PORT", "4000"),
            ("EVE_STATE_DIR", "/srv/eve/state"),
            ("EVE_TOKEN_FILE", "/srv/eve/token.txt"),
            ("EVE_HOME_DIR", "/srv/eve/home"),
            ("EVE_SKILLS_DIR", "/srv/eve/skills"),
            ("EVE_USER_NAME", "alice"),
            ("EVE_AGENT_NAME", "nova"),
        ]);
        assert_eq!(cfg.target_host, "chat.example.invalid");
        assert_eq!(cfg.target_port, 9000);
        assert_eq!(cfg.proxy_port, 4000);
        assert_eq!(cfg.state_dir, PathBuf::from("/srv/eve/state"));
        assert_eq!(cfg.token_file, PathBuf::from("/srv/eve/token.txt"));
        assert_eq!(cfg.home_dir, PathBuf::from("/srv/eve/home"));
        assert_eq!(cfg.skills_dir, PathBuf::from("/srv/eve/skills"));
        assert_eq!(cfg.user_name, "alice");
        assert_eq!(cfg.agent_name, "nova");
    }

    #[test]
    fn token_derive_de_l_etat_surcharge() {
        let cfg = config_from(&[("HOME", "/home/user"), ("EVE_STATE_DIR", "/srv/etat")]);
        assert_eq!(cfg.token_file, PathBuf::from("/srv/etat/token.txt"));
    }

    #[test]
    fn valeurs_vides_et_ports_illisibles_retombent_sur_les_defauts() {
        let cfg = config_from(&[
            ("HOME", "/home/user"),
            ("EVE_TARGET_HOST", "  "),
            ("EVE_TARGET_PORT", "pas-un-port"),
            ("EVE_PROXY_PORT", "0"),
            ("EVE_USER_NAME", ""),
        ]);
        assert_eq!(cfg.target_host, "127.0.0.1");
        assert_eq!(cfg.target_port, 8765);
        assert_eq!(cfg.proxy_port, 3130);
        assert_eq!(cfg.user_name, "user");
    }

    #[test]
    fn noms_invalides_retombent_sur_les_defauts_comme_le_pc() {
        for bad in ["a b", "alice!", "élice", "a/b", &"x".repeat(33)] {
            let cfg = config_from(&[
                ("HOME", "/home/user"),
                ("EVE_USER_NAME", bad),
                ("EVE_AGENT_NAME", bad),
            ]);
            assert_eq!(cfg.user_name, "user", "user={bad:?}");
            assert_eq!(cfg.agent_name, "agent", "agent={bad:?}");
        }
        // Bornes valides : 1 et 32 caractères, - _ . admis, trim appliqué.
        let cfg = config_from(&[
            ("HOME", "/home/user"),
            ("EVE_USER_NAME", " a-1_.x "),
            ("EVE_AGENT_NAME", &"n".repeat(32)),
        ]);
        assert_eq!(cfg.user_name, "a-1_.x");
        assert_eq!(cfg.agent_name, "n".repeat(32));
    }

    #[test]
    fn noms_egaux_ou_system_forcent_les_defauts() {
        for (user, agent) in [
            ("alice", "alice"),
            ("agent", "agent"),
            ("user", "user"),
            ("system", "system"),
        ] {
            let cfg = config_from(&[
                ("HOME", "/home/user"),
                ("EVE_USER_NAME", user),
                ("EVE_AGENT_NAME", agent),
            ]);
            assert_eq!(
                (cfg.user_name.as_str(), cfg.agent_name.as_str()),
                ("user", "agent"),
                "user={user} agent={agent}"
            );
        }
        // Un seul nom system : l'autre, valide et distinct du défaut
        // forcé, est conservé.
        let cfg = config_from(&[
            ("HOME", "/home/user"),
            ("EVE_USER_NAME", "system"),
            ("EVE_AGENT_NAME", "nova"),
        ]);
        assert_eq!(
            (cfg.user_name.as_str(), cfg.agent_name.as_str()),
            ("user", "nova")
        );
        let cfg = config_from(&[
            ("HOME", "/home/user"),
            ("EVE_USER_NAME", "alice"),
            ("EVE_AGENT_NAME", "system"),
        ]);
        assert_eq!(
            (cfg.user_name.as_str(), cfg.agent_name.as_str()),
            ("alice", "agent")
        );
    }

    #[test]
    fn status_source_surcharge_et_defaut() {
        let cfg = config_from(&[("HOME", "/home/user")]);
        assert_eq!(
            cfg.status_source,
            PathBuf::from("/home/user/.local/state/eve/status-source.json")
        );
        let cfg = config_from(&[
            ("HOME", "/home/user"),
            ("EVE_STATE_DIR", "/srv/etat"),
            ("EVE_STATUS_SOURCE", "/srv/autre/statut.json"),
        ]);
        assert_eq!(cfg.status_source, PathBuf::from("/srv/autre/statut.json"));
    }

    #[test]
    fn chemins_relatifs_absolutises_au_demarrage() {
        let cfg = config_from(&[
            ("HOME", "/home/user"),
            ("EVE_HOME_DIR", "home-relatif"),
            ("EVE_STATE_DIR", "etat-relatif"),
            ("EVE_TOKEN_FILE", "jeton-relatif.txt"),
            ("EVE_SKILLS_DIR", "skills-relatif"),
            ("EVE_STATUS_SOURCE", "statut-relatif.json"),
        ]);
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(cfg.home_dir, cwd.join("home-relatif"));
        assert_eq!(cfg.state_dir, cwd.join("etat-relatif"));
        assert_eq!(cfg.token_file, cwd.join("jeton-relatif.txt"));
        assert_eq!(cfg.skills_dir, cwd.join("skills-relatif"));
        assert_eq!(cfg.status_source, cwd.join("statut-relatif.json"));
        assert!(cfg.state_dir.is_absolute());
        assert!(cfg.home_dir.is_absolute());
        // Sans HOME ni EVE_HOME_DIR, le sentinel vide est preserve
        // (les gardes d'acces le traitent comme home absent).
        assert_eq!(config_from(&[]).home_dir, PathBuf::new());
    }
}
