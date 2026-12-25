//! Étape 9 : plan service Windows EveCore — PRÉPARATION seulement.
//! Aucun appel SCM/pare-feu/ACL ici : plan pur validé + commandes rendues
//! en texte pour relecture. Installation, bascule production, retrait v5
//! et rotation de secrets = courte liste, go explicite séparé de Mathieux
//! (scripts/service-evecore.ps1 refuse -Install/-Uninstall).
//! Modèle (skill windows-service) : service session 0 moindre privilège
//! (compte virtuel NT SERVICE\EveCore, jamais LocalSystem), pont
//! eve-session-bridge inchangé en session utilisateur (UI, coffre
//! interactif, Eve Run visible), canal Core authentifié loopback/tailnet.
use crate::config::{is_tailnet_ip, Cidr};
use std::net::IpAddr;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq)]
pub struct LogPolicy {
    pub dir: PathBuf,
    pub max_bytes: u64,
    pub keep_files: usize,
    pub retention_days: u32,
}
impl LogPolicy {
    /// Rotation bornée : taille OU âge, jamais de croissance libre.
    pub fn should_rotate(&self, size_bytes: u64, age_days: u32) -> bool {
        size_bytes >= self.max_bytes || age_days >= self.retention_days
    }
    fn validate(&self) -> Result<(), String> {
        if !(1_000_000..=100_000_000).contains(&self.max_bytes) {
            return Err("logs: max_bytes hors [1 Mio, 100 Mio]".into());
        }
        if !(1..=60).contains(&self.keep_files) || !(1..=90).contains(&self.retention_days) {
            return Err("logs: keep_files [1,60] et retention_days [1,90] requis".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct ServicePlan {
    pub name: String,
    pub display_name: String,
    pub bin_path: PathBuf,
    pub account: String,
    /// delayed-auto : Core n'est pas critique au boot, Tailscale d'abord.
    pub start_mode: String,
    pub depends_on: Vec<String>,
    /// Délais de redémarrage SCM (s), bornés : pas de boucle silencieuse.
    pub recovery_delays_s: Vec<u32>,
    pub recovery_reset_s: u32,
    pub data_dir: PathBuf,
    pub binds: Vec<IpAddr>,
    pub port: u16,
    /// Pairs autorisés en /32 (pare-feu + allowlist Core alignées).
    pub allow: Vec<Cidr>,
    pub tls_required_on_tailnet: bool,
    pub logs: LogPolicy,
    /// Pont session utilisateur : jamais dans le service (session 0).
    pub bridge_bin: PathBuf,
}

/// Binds du plan : EVE_CORE_BIND (loopback + IP tailnet reelle du PC),
/// repli loopback seul. Valeur illisible = liste vide, validate() refuse.
fn env_binds() -> Vec<IpAddr> {
    match std::env::var("EVE_CORE_BIND") {
        Ok(raw) if !raw.trim().is_empty() => raw
            .split(",")
            .map(|p| p.trim().parse::<IpAddr>())
            .collect::<Result<Vec<_>, _>>()
            .unwrap_or_default(),
        _ => vec![IpAddr::from([127, 0, 0, 1])],
    }
}

/// Allow du plan : EVE_CORE_ALLOW (pairs tailnet reels en /32), repli
/// loopback seul (DEFAULT_ALLOW). Valeur illisible = vide, refuse ensuite.
fn env_allow() -> Vec<Cidr> {
    let raw = std::env::var("EVE_CORE_ALLOW")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| crate::config::DEFAULT_ALLOW.to_string());
    raw.split(",")
        .filter(|p| !p.trim().is_empty())
        .map(|p| Cidr::parse(p.trim()))
        .collect::<Result<Vec<_>, _>>()
        .unwrap_or_default()
}

impl ServicePlan {
    pub fn eve_core() -> Self {
        Self {
            name: "EveCore".into(),
            display_name: "Eve Core".into(),
            bin_path: PathBuf::from(r"C:\Program Files\Eve\eve-core.exe"),
            account: r"NT SERVICE\EveCore".into(),
            start_mode: "delayed-auto".into(),
            depends_on: vec!["Tailscale".into()],
            recovery_delays_s: vec![5, 30, 60],
            recovery_reset_s: 86_400,
            data_dir: PathBuf::from(r"C:\ProgramData\Eve\core"),
            binds: env_binds(),
            port: 2027,
            allow: env_allow(),
            tls_required_on_tailnet: true,
            logs: LogPolicy {
                dir: PathBuf::from(r"C:\ProgramData\Eve\core\logs"),
                max_bytes: 10_000_000,
                keep_files: 14,
                retention_days: 30,
            },
            bridge_bin: PathBuf::from(r"C:\Program Files\Eve\eve-session-bridge.exe"),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.account != format!(r"NT SERVICE\{}", self.name) {
            return Err(format!(
                "compte refusé {} : compte virtuel NT SERVICE\\{} uniquement, jamais LocalSystem/admin",
                self.account, self.name
            ));
        }
        for p in [
            &self.bin_path,
            &self.data_dir,
            &self.logs.dir,
            &self.bridge_bin,
        ] {
            if !p.is_absolute() {
                return Err(format!(
                    "chemin non absolu refusé (session 0) : {}",
                    p.display()
                ));
            }
        }
        if self.port == 0 {
            return Err("port 0 refusé".into());
        }
        if self.binds.is_empty()
            || self
                .binds
                .iter()
                .any(|ip| !(ip.is_loopback() || is_tailnet_ip(*ip)))
        {
            return Err(
                "bind refusé : loopback ou IP tailnet uniquement, jamais 0.0.0.0/LAN/public".into(),
            );
        }
        if self.binds.iter().any(|ip| is_tailnet_ip(*ip)) && !self.tls_required_on_tailnet {
            return Err("bind tailnet sans TLS requis refusé en production (D2)".into());
        }
        // Porte production plus stricte que le shadow : /32 (v4) ou /128 (v6).
        if self.allow.is_empty() {
            return Err("allow vide refuse : au moins un pair tailnet en /32 (fail-closed, jamais remoteip vide)".into());
        }
        for c in &self.allow {
            let host = if c.base.is_ipv4() { 32 } else { 128 };
            if c.prefix != host || !(c.base.is_loopback() || is_tailnet_ip(c.base)) {
                return Err(format!(
                    "allow refusé {:?}/{} : pairs tailnet en /32 uniquement",
                    c.base, c.prefix
                ));
            }
        }
        if self.start_mode != "delayed-auto" {
            return Err("start_mode refusé : delayed-auto uniquement".into());
        }
        if self.recovery_delays_s.is_empty()
            || self.recovery_delays_s.len() > 5
            || self
                .recovery_delays_s
                .iter()
                .any(|d| !(1..=3600).contains(d))
            || self.recovery_reset_s < 3600
        {
            return Err("recovery refusée : 1 à 5 redémarrages bornés, reset >= 3600 s".into());
        }
        self.logs.validate()
    }

    /// Commandes d'installation RENDUES EN TEXTE, jamais exécutées ici.
    /// Le script refuse de les lancer sans go séparé (courte liste).
    pub fn render_install_commands(&self) -> Vec<String> {
        let deps = self.depends_on.join("/");
        let recovery = self
            .recovery_delays_s
            .iter()
            .map(|d| format!("restart/{}", d * 1000))
            .collect::<Vec<_>>()
            .join("/");
        let remote = self
            .allow
            .iter()
            .map(|c| c.base.to_string())
            .collect::<Vec<_>>()
            .join(",");
        vec![
            format!(
                r#"sc.exe create {} binPath= "{}" start= delayed-auto obj= "{}" depend= {} DisplayName= "{}""#,
                self.name,
                self.bin_path.display(),
                self.account,
                deps,
                self.display_name
            ),
            format!(
                "sc.exe failure {} reset= {} actions= {}",
                self.name, self.recovery_reset_s, recovery
            ),
            format!("sc.exe failureflag {} 1", self.name),
            // ACL données/logs : service + SYSTEM + Mathieux (lecture/écriture),
            // héritage coupé, aucun Users/Everyone/Authenticated Users.
            format!(
                r#"icacls "{}" /inheritance:r /grant:r "{}:(OI)(CI)M" "SYSTEM:(OI)(CI)F" /remove:g Users Everyone "Authenticated Users""#,
                self.data_dir.display(),
                self.account
            ),
            format!(
                r#"icacls "{}" /inheritance:r /grant:r "{}:(OI)(CI)M" "SYSTEM:(OI)(CI)F" /remove:g Users Everyone "Authenticated Users""#,
                self.logs.dir.display(),
                self.account
            ),
            // Pare-feu : programme exact, port exact, pairs tailnet /32 seuls.
            format!(
                r#"netsh advfirewall firewall add rule name="EveCore {} tailnet" dir=in action=allow program="{}" protocol=TCP localport={} remoteip={} profile=any"#,
                self.port,
                self.bin_path.display(),
                self.port,
                remote
            ),
            // Environnement service (registre, multi-string) : durci, sans secret
            // en clair ; jetons/clients.json restent fichiers ACL dans data_dir,
            // TLS cert/key référencés par chemin seulement.
            format!(
                r#"reg add "HKLM\SYSTEM\CurrentControlSet\Services\{}\Environment" /v EVE_CORE_BIND /t REG_SZ /d "{}" /f"#,
                self.name,
                self.binds
                    .iter()
                    .map(|i| i.to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            format!(
                r#"reg add \"HKLM\\SYSTEM\\CurrentControlSet\\Services\\{}\\Environment\" /v EVE_CORE_ALLOW /t REG_SZ /d \"{}\" /f"#,
                self.name,
                self.allow
                    .iter()
                    .map(|c| c.base.to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            format!(
                r#"reg add "HKLM\SYSTEM\CurrentControlSet\Services\{}\Environment" /v EVE_CORE_DATA_DIR /t REG_SZ /d "{}" /f"#,
                self.name,
                self.data_dir.display()
            ),
            format!("sc.exe start {}", self.name),
        ]
    }

    pub fn render_uninstall_commands(&self) -> Vec<String> {
        vec![
            format!("sc.exe stop {}", self.name),
            format!(
                r#"netsh advfirewall firewall delete rule name="EveCore {} tailnet""#,
                self.port
            ),
            format!("sc.exe delete {}", self.name),
            // Données/logs/clients.json préservés : aucun Remove-Item ici.
            format!("# données préservées : {}", self.data_dir.display()),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plan_defaut_moindre_privilege_valide() {
        // Deterministe malgre env process : repli loopback explicite.
        let mut p = ServicePlan::eve_core();
        p.binds = vec![IpAddr::from([127, 0, 0, 1])];
        p.allow = vec![Cidr {
            base: IpAddr::from([127, 0, 0, 1]),
            prefix: 32,
        }];
        assert_eq!(p.account, r"NT SERVICE\EveCore");
        p.validate().unwrap();
        let cmds = p.render_install_commands();
        assert!(cmds.iter().all(|c| !c.contains("LocalSystem")));
        assert!(cmds.iter().any(|c| c.contains("sc.exe failure EveCore")));
        assert!(cmds.iter().any(|c| c.contains("remoteip=127.0.0.1")));
        assert!(cmds.iter().any(|c| c.contains("EVE_CORE_ALLOW")));
        assert!(p
            .render_uninstall_commands()
            .iter()
            .all(|c| !c.contains("Remove-Item")));
    }
    #[test]
    fn plan_refuse_system_lan_allow_large_sans_tls() {
        let mut p = ServicePlan::eve_core();
        p.account = "LocalSystem".into();
        assert!(p.validate().is_err());
        let mut p = ServicePlan::eve_core();
        p.binds = vec!["0.0.0.0".parse().unwrap()];
        assert!(p.validate().is_err());
        let mut p = ServicePlan::eve_core();
        p.allow = vec![Cidr {
            base: IpAddr::from([100, 64, 0, 0]),
            prefix: 10,
        }];
        assert!(p.validate().is_err());
        let mut p = ServicePlan::eve_core();
        p.binds = vec![IpAddr::from([100, 108, 3, 3])];
        p.tls_required_on_tailnet = false;
        assert!(p.validate().is_err());
        let mut p = ServicePlan::eve_core();
        p.recovery_delays_s = vec![];
        assert!(p.validate().is_err());
        // Allow vide : jamais valide (pare-feu remoteip vide, fail-closed).
        let mut p = ServicePlan::eve_core();
        p.allow = vec![];
        assert!(p.validate().is_err());
    }
    #[test]
    fn rotation_logs_bornee() {
        let p = ServicePlan::eve_core();
        assert!(!p.logs.should_rotate(1_000, 1));
        assert!(p.logs.should_rotate(10_000_000, 1));
        assert!(p.logs.should_rotate(1_000, 30));
    }
}
