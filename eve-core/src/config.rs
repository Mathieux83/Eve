//! Configuration Eve Core (D3 : port 2027 configurable, jamais 0.0.0.0, jamais LAN/public).
use std::net::IpAddr;
use std::path::{Path, PathBuf};

/// Allowlist par defaut fail-closed : loopback seul. Les pairs tailnet
/// reels (iPhone, VM, PC) se declarent par EVE_CORE_ALLOW en /32, jamais
/// en dur dans le depot (assainissement).
pub const DEFAULT_ALLOW: &str = "127.0.0.1";
/// Origines WebView/navigateur par défaut. `http://tauri.localhost` est
/// l'origine réelle de la WebView2 Windows de l'exe Dashboard (prouvé
/// 25/12/2026 : 403 sans elle, 101 avec) ; `tauri://localhost` couvre
/// les autres plateformes Tauri.
pub const DEFAULT_ORIGINS: &str = "tauri://localhost,http://tauri.localhost,https://tauri.localhost,http://localhost:5173,http://127.0.0.1:5173";

/// Refuse tout export shadow visant la production v5, sous tout nom :
/// fichier status.json/status-source.json (partout), ou chemin sous les
/// dossiers prod connus ProgramData\Eve\data et Users\Public (casse et
/// `..` normalisés). Le défaut ProgramData\Eve\core reste accepté.
pub fn validate_v5_export_shadow(path: &Path) -> Result<(), String> {
    let raw = path.to_string_lossy().replace('\\', "/");
    let mut comps: Vec<String> = Vec::new();
    for part in raw.split('/') {
        match part.trim().to_ascii_lowercase().as_str() {
            "" | "." => {}
            ".." => {
                comps.pop();
            }
            p => comps.push(p.to_string()),
        }
    }
    let file = comps.last().map(|s| s.as_str()).unwrap_or("");
    let has_seq = |seq: &[&str]| {
        comps
            .windows(seq.len())
            .any(|w| w.iter().map(|s| s.as_str()).eq(seq.iter().copied()))
    };
    if file == "status.json"
        || file == "status-source.json"
        || has_seq(&["programdata", "eve", "data"])
        || has_seq(&["users", "public"])
        || has_seq(&["public", "eve-chat"])
    {
        return Err(
            "EVE_CORE_V5_EXPORT_SHADOW refusé : fichier shadow dédié requis, jamais un chemin de production v5 (status.json/status-source.json, ProgramData\\Eve\\data, Users\\Public)"
                .into(),
        );
    }
    Ok(())
}

/// Durcissement étape 9 : allowlist jamais mondiale ni trop large.
/// Shadow et production : pairs tailnet/loopback, préfixe v4 >= /24
/// (la porte service exige /32, voir service::ServicePlan::validate).
pub fn validate_allow_hardened(allow: &[Cidr]) -> Result<(), String> {
    if allow.is_empty() {
        return Err("EVE_CORE_ALLOW vide refusé (fail-closed)".into());
    }
    for c in allow {
        let min_prefix = if c.base.is_ipv4() { 24 } else { 120 };
        if c.prefix < min_prefix || !(c.base.is_loopback() || is_tailnet_ip(c.base)) {
            return Err(format!(
                "EVE_CORE_ALLOW refusé {:?}/{} : pairs loopback/tailnet bornés uniquement, jamais 0.0.0.0/0 ni LAN",
                c.base, c.prefix
            ));
        }
    }
    Ok(())
}

/// Origines : jamais "*", schémas tauri/http/https seulement.
pub fn validate_origins_hardened(origins: &[String]) -> Result<(), String> {
    if origins.is_empty() {
        return Err("EVE_CORE_ORIGINS vide refusé".into());
    }
    for o in origins {
        if o == "*"
            || !(o.starts_with("tauri://") || o.starts_with("http://") || o.starts_with("https://"))
        {
            return Err(format!(
                "EVE_CORE_ORIGINS refusé {o} : origine explicite tauri/http/https, jamais *"
            ));
        }
    }
    Ok(())
}

/// Bornes numériques : une valeur présente mais invalide/hors bornes est
/// une erreur explicite, jamais un défaut silencieux.
pub fn parse_bounded_ms(
    raw: Option<String>,
    name: &str,
    lo: u64,
    hi: u64,
    default: u64,
) -> Result<u64, String> {
    match raw {
        None => Ok(default),
        Some(v) => {
            let n: u64 = v.parse().map_err(|_| format!("{name} invalide: {v}"))?;
            if !(lo..=hi).contains(&n) {
                return Err(format!("{name} hors bornes [{lo},{hi}]: {n}"));
            }
            Ok(n)
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub port: u16,
    /// Adresses d'écoute : loopback et/ou IP tailnet uniquement (validées).
    pub binds: Vec<IpAddr>,
    pub data_dir: PathBuf,
    pub clients_file: PathBuf,
    /// CIDR/IP autorisés en entrée (loopback toujours autorisé).
    pub allow: Vec<Cidr>,
    /// Origines navigateur/WebView autorisées (si en-tête Origin présent).
    pub origins: Vec<String>,
    pub tls_cert: Option<PathBuf>,
    pub tls_key: Option<PathBuf>,
    pub heartbeat_ms: u64,
    pub v5_status: Option<PathBuf>,
    pub v5_chat: Option<PathBuf>,
    pub v5_commands: Option<PathBuf>,
    pub poll_ms: u64,
    /// Seed registre VM (registry.json, sans secret) importé au démarrage si fourni.
    pub registry_seed: Option<PathBuf>,
    /// Export compatibilité v5 généré : fichier shadow dédié, jamais la prod.
    pub v5_export_shadow: PathBuf,
    /// Instantané Plans JSON importé au démarrage (étape 4, double lecture).
    pub plans_snapshot: Option<PathBuf>,
    /// Fichiers plans markdown importés au démarrage (étape 4, double lecture).
    pub plans_files: Vec<(PathBuf, Option<String>)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cidr {
    pub base: IpAddr,
    pub prefix: u8,
}
impl Cidr {
    pub fn parse(s: &str) -> Result<Self, String> {
        let (ip, prefix) = match s.split_once('/') {
            Some((ip, p)) => (
                ip,
                p.parse::<u8>().map_err(|_| format!("CIDR invalide: {s}"))?,
            ),
            None => (s, 128),
        };
        let base: IpAddr = ip.trim().parse().map_err(|_| format!("IP invalide: {s}"))?;
        let max = if base.is_ipv4() { 32 } else { 128 };
        let prefix = if s.contains('/') { prefix } else { max };
        if prefix > max {
            return Err(format!("préfixe CIDR invalide: {s}"));
        }
        Ok(Self { base, prefix })
    }
    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.base, ip) {
            (IpAddr::V4(b), IpAddr::V4(i)) => {
                let mask = if self.prefix == 0 {
                    0
                } else {
                    u32::MAX << (32 - self.prefix)
                };
                (u32::from(b) & mask) == (u32::from(i) & mask)
            }
            (IpAddr::V6(b), IpAddr::V6(i)) => {
                let mask = if self.prefix == 0 {
                    0
                } else {
                    u128::MAX << (128 - self.prefix)
                };
                (u128::from(b) & mask) == (u128::from(i) & mask)
            }
            _ => false,
        }
    }
}

/// IP tailnet Tailscale : CGNAT 100.64-127.x.x/10 (ou IPv6 ULA fd7a:115c:a1e0::/48).
pub fn is_tailnet_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 100 && (64..=127).contains(&o[1])
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
        }
    }
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let get = |k: &str| {
            std::env::var(k)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let port: u16 = get("EVE_CORE_PORT")
            .map(|v| v.parse().map_err(|_| "EVE_CORE_PORT invalide".to_string()))
            .transpose()?
            .unwrap_or(2027);
        if port == 0 {
            return Err("EVE_CORE_PORT 0 refusé".into());
        }
        let binds_raw = get("EVE_CORE_BIND").unwrap_or_else(|| "127.0.0.1".into());
        let mut binds = Vec::new();
        for part in binds_raw.split(',') {
            let ip: IpAddr = part
                .trim()
                .parse()
                .map_err(|_| format!("EVE_CORE_BIND invalide: {part}"))?;
            if !(ip.is_loopback() || is_tailnet_ip(ip)) {
                return Err(format!("bind refusé {ip} : loopback ou IP tailnet uniquement, jamais LAN/public/0.0.0.0"));
            }
            binds.push(ip);
        }
        if binds.is_empty() {
            return Err("EVE_CORE_BIND vide".into());
        }
        let data_dir = get("EVE_CORE_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData\Eve\core"));
        let clients_file = get("EVE_CORE_CLIENTS_FILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| data_dir.join("clients.json"));
        let allow_raw = get("EVE_CORE_ALLOW").unwrap_or_else(|| DEFAULT_ALLOW.into());
        let mut allow = Vec::new();
        for part in allow_raw.split(',').filter(|p| !p.trim().is_empty()) {
            allow.push(Cidr::parse(part.trim())?);
        }
        validate_allow_hardened(&allow)?;
        let origins: Vec<String> = get("EVE_CORE_ORIGINS")
            .unwrap_or_else(|| DEFAULT_ORIGINS.into())
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        validate_origins_hardened(&origins)?;
        let tls_cert = get("EVE_CORE_TLS_CERT").map(PathBuf::from);
        let tls_key = get("EVE_CORE_TLS_KEY").map(PathBuf::from);
        if tls_cert.is_some() != tls_key.is_some() {
            return Err(
                "EVE_CORE_TLS_CERT et EVE_CORE_TLS_KEY doivent être fournis ensemble".into(),
            );
        }
        Ok(Self {
            port,
            binds,
            data_dir: data_dir.clone(),
            clients_file,
            allow,
            origins,
            tls_cert,
            tls_key,
            heartbeat_ms: parse_bounded_ms(
                get("EVE_CORE_HEARTBEAT_MS"),
                "EVE_CORE_HEARTBEAT_MS",
                1_000,
                120_000,
                15_000,
            )?,
            v5_status: get("EVE_CORE_V5_STATUS").map(PathBuf::from),
            v5_chat: get("EVE_CORE_V5_CHAT").map(PathBuf::from),
            v5_commands: get("EVE_CORE_V5_COMMANDS").map(PathBuf::from),
            poll_ms: parse_bounded_ms(
                get("EVE_CORE_POLL_MS"),
                "EVE_CORE_POLL_MS",
                100,
                60_000,
                1_000,
            )?,
            registry_seed: get("EVE_CORE_REGISTRY_SEED").map(PathBuf::from),
            v5_export_shadow: {
                let path = get("EVE_CORE_V5_EXPORT_SHADOW")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| data_dir.join("status-source.core-shadow.json"));
                validate_v5_export_shadow(&path)?;
                path
            },
            plans_snapshot: get("EVE_CORE_PLANS_SNAPSHOT").map(PathBuf::from),
            plans_files: get("EVE_CORE_PLANS_FILES")
                .map(|raw| {
                    raw.split(';')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .map(|entry| match entry.rsplit_once('#') {
                            Some((path, project)) if !project.contains(['\\', '/']) => {
                                (PathBuf::from(path.trim()), Some(project.trim().to_string()))
                            }
                            _ => (PathBuf::from(entry), None),
                        })
                        .collect()
                })
                .unwrap_or_default(),
        })
    }

    pub fn peer_allowed(&self, ip: IpAddr) -> bool {
        ip.is_loopback() || self.allow.iter().any(|c| c.contains(ip))
    }
    pub fn origin_allowed(&self, origin: Option<&str>) -> bool {
        self.origin_allowed_for_host(origin, None)
    }
    /// Origine autorisée : allowlist explicite, ou même-site (page servie
    /// par Core, ex. GET /iphone puis WSS /ws depuis l'iPhone : l'origine
    /// `https://<nom-tailnet>:2027` promise par le README sans nom en dur).
    /// Même-site seul ne donne rien : allowlist de pairs et token scopé
    /// restent exigés ensuite, un site tiers n'a ni l'un ni l'autre.
    pub fn origin_allowed_for_host(&self, origin: Option<&str>, host: Option<&str>) -> bool {
        match origin {
            None => true, // client non-navigateur : le token reste exigé
            Some(o) => {
                self.origins.iter().any(|a| a == o) || host.is_some_and(|h| same_origin(o, h))
            }
        }
    }
    pub fn tls_mode(&self) -> &'static str {
        if self.tls_cert.is_some() {
            "tls"
        } else {
            "pending_tailscale_dashboard"
        }
    }
}

/// `https://hote:2027` est même-site pour `Host: hote:2027` (autorité
/// exacte, casse ignorée, aucun chemin). Tout le reste est refusé.
fn same_origin(origin: &str, host: &str) -> bool {
    let authority = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"));
    match authority {
        Some(a) => !a.is_empty() && !a.contains('/') && a.eq_ignore_ascii_case(host.trim()),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cidr_tailnet_et_refus_lan() {
        // Fixtures fictives construites par octets (aucune IP reelle en dur).
        let c = Cidr::parse(&format!("{}/10", IpAddr::from([100, 64, 0, 0]))).unwrap();
        assert!(c.contains(IpAddr::from([100, 100, 1, 1])));
        assert!(c.contains(IpAddr::from([100, 81, 2, 2])));
        assert!(!c.contains("192.168.1.10".parse().unwrap()));
        assert!(is_tailnet_ip(IpAddr::from([100, 108, 3, 3])));
        assert!(!is_tailnet_ip("192.168.1.10".parse().unwrap()));
        assert!(!is_tailnet_ip("8.8.8.8".parse().unwrap()));
    }
    #[test]
    fn bind_public_refuse() {
        std::env::set_var("EVE_CORE_BIND", "0.0.0.0");
        assert!(Config::from_env().is_err());
        std::env::set_var("EVE_CORE_BIND", "192.168.1.10");
        assert!(Config::from_env().is_err());
        std::env::set_var(
            "EVE_CORE_BIND",
            format!("127.0.0.1,{}", IpAddr::from([100, 108, 3, 3])),
        );
        let cfg = Config::from_env().unwrap();
        assert_eq!(cfg.port, 2027);
        assert_eq!(cfg.binds.len(), 2);
        std::env::remove_var("EVE_CORE_BIND");
    }
    #[test]
    fn export_shadow_refuse_prod_sous_tout_nom() {
        use std::path::Path;
        for p in [
            r"C:\tmp\status.json",
            r"C:\tmp\STATUS-SOURCE.JSON",
            "status.json",
            r"C:\ProgramData\Eve\data\autre.json",
            "c:/programdata/eve/data/autre.json",
            r"C:\ProgramData\Eve\core\..\data\autre.json",
            r"C:\Users\Public\eve-chat\autre.json",
            r"C:\Users\Public\autre.json",
        ] {
            assert!(
                validate_v5_export_shadow(Path::new(p)).is_err(),
                "doit refuser {p}"
            );
        }
        for p in [
            r"C:\ProgramData\Eve\core\status-source.core-shadow.json",
            r"C:\tmp\status-source.core-shadow.json",
            "shadow.json",
        ] {
            assert!(
                validate_v5_export_shadow(Path::new(p)).is_ok(),
                "doit accepter {p}"
            );
        }
    }
    #[test]
    fn allowlist_defaut_fail_closed_loopback_seul() {
        // Sans EVE_CORE_ALLOW : loopback seul, tout pair tailnet refuse.
        // Les pairs reels se declarent par environnement, jamais en dur.
        let allow: Vec<Cidr> = DEFAULT_ALLOW
            .split(",")
            .map(|p| Cidr::parse(p.trim()).unwrap())
            .collect();
        let ok = |ip: IpAddr| allow.iter().any(|c| c.contains(ip));
        assert!(ok(IpAddr::from([127, 0, 0, 1])));
        assert!(!ok(IpAddr::from([100, 100, 1, 1])));
        assert!(!ok(IpAddr::from([100, 81, 2, 2])));
        assert!(!ok("192.168.1.10".parse().unwrap()));
        // Forme env attendue : pairs fictifs en /32 parses et acceptes.
        let env_allow = format!(
            "{},{}",
            IpAddr::from([100, 100, 1, 1]),
            IpAddr::from([100, 81, 2, 2])
        );
        let parsed: Vec<Cidr> = env_allow
            .split(",")
            .map(|p| Cidr::parse(p.trim()).unwrap())
            .collect();
        assert!(validate_allow_hardened(&parsed).is_ok());
    }
    #[test]
    fn origines_defaut_incluent_webview2_windows() {
        // Origine réelle de l'exe Dashboard sous Windows (WebView2) :
        // sans elle, Core refuse l'upgrade WS en 403 (prouvé 25/12/2026).
        let origins: Vec<&str> = DEFAULT_ORIGINS.split(',').collect();
        assert!(origins.contains(&"http://tauri.localhost"));
        assert!(origins.contains(&"tauri://localhost"));
        assert!(!origins.contains(&"https://evil.example"));
    }

    #[test]
    fn durcissement_etape9_allow_origines_bornes() {
        assert!(validate_allow_hardened(&[Cidr::parse("0.0.0.0/0").unwrap()]).is_err());
        assert!(validate_allow_hardened(&[Cidr::parse("192.168.1.0/24").unwrap()]).is_err());
        assert!(validate_allow_hardened(&[Cidr::parse(&format!(
            "{}/10",
            IpAddr::from([100, 64, 0, 0])
        ))
        .unwrap()])
        .is_err());
        assert!(validate_allow_hardened(&[Cidr {
            base: IpAddr::from([100, 100, 1, 1]),
            prefix: 32
        }])
        .is_ok());
        assert!(validate_allow_hardened(&[]).is_err());
        assert!(validate_origins_hardened(&["*".into()]).is_err());
        assert!(validate_origins_hardened(&["javascript://x".into()]).is_err());
        assert!(validate_origins_hardened(&["http://tauri.localhost".into()]).is_ok());
        assert!(parse_bounded_ms(Some("abc".into()), "X", 100, 60_000, 1_000).is_err());
        assert!(parse_bounded_ms(Some("1".into()), "X", 100, 60_000, 1_000).is_err());
        assert_eq!(
            parse_bounded_ms(None, "X", 100, 60_000, 1_000).unwrap(),
            1_000
        );
    }
}
