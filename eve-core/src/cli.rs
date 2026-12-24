//! Adapter CLI mince d'inscription/update (étape 2), compatible status-agent.sh :
//!   eve-core agent upsert --name Bob --task "..." --status running \
//!       --started-at ISO --progress "..." [--parent Eve] [--project P] [--repo R]
//!   eve-core agent set-status --name Bob --status done [--progress "..."]
//!   eve-core agent command agents.prove_point '{"agent_id":1,...}'
//!   eve-core agent export-v5 | memory <id>
//! Écritures : HTTPS validé (racines publiques, nom épinglé
//! `iwindows.tail542617.ts.net`, D2) sur tailnet ou loopback ; HTTP clair
//! uniquement loopback (shadow sans certificat). Toute autre URL est refusée
//! côté CLI, et Core refuse aussi côté serveur (iPhone lecture seule).
//! Jeton lu dans un fichier, jamais en argv/log.
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

pub struct CliConfig {
    pub base: String, // https://iwindows.tail542617.ts.net:2027
    pub token_file: PathBuf,
}

impl CliConfig {
    pub fn from_env() -> Result<Self, String> {
        let base = std::env::var("EVE_CORE_URL")
            .unwrap_or_else(|_| "https://iwindows.tail542617.ts.net:2027".into())
            .trim_end_matches('/')
            .to_string();
        validate_base(&base)?;
        let data_dir = std::env::var("EVE_CORE_DATA_DIR")
            .unwrap_or_else(|_| r"C:\ProgramData\Eve\core".into());
        let token_file = std::env::var("EVE_CORE_TOKEN_FILE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(data_dir).join("agent-vm.token"));
        Ok(Self { base, token_file })
    }
    fn token(&self) -> Result<String, String> {
        std::fs::read_to_string(&self.token_file)
            .map(|t| t.trim().to_string())
            .map_err(|e| format!("jeton illisible {} : {e}", self.token_file.display()))
    }
    pub fn request(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
        let token = self.token()?;
        request_with_token(&self.base, &token, method, path, body)
    }
    pub fn command(&self, typ: &str, payload: Value) -> Result<Value, String> {
        self.request(
            "POST",
            "/api/v1/agents/commands",
            Some(&json!({"type": typ, "id": crate::protocol::new_ulid(), "payload": payload})),
        )
    }
}

/// Nom TLS épinglé (D2) : aucun autre nom n'est accepté, même en loopback.
pub const PINNED_HOST: &str = "iwindows.tail542617.ts.net";

fn split_base(base: &str) -> Result<(&str, &str), String> {
    if let Some(rest) = base.strip_prefix("https://") {
        Ok(("https", rest.split('/').next().unwrap_or("")))
    } else if let Some(rest) = base.strip_prefix("http://") {
        Ok(("http", rest.split('/').next().unwrap_or("")))
    } else {
        Err("EVE_CORE_URL : https://iwindows.tail542617.ts.net:<port> (ou http://127.0.0.1:<port> shadow sans certificat) uniquement".into())
    }
}

pub fn validate_base(base: &str) -> Result<(), String> {
    let (scheme, host_port) = split_base(base)?;
    let host = host_port
        .rsplit_once(':')
        .map(|(h, _)| h)
        .unwrap_or(host_port);
    let loopback = matches!(host, "127.0.0.1" | "::1" | "localhost");
    match scheme {
        // HTTP clair : loopback seulement, jamais tailnet (écriture en clair interdite).
        "http" if loopback => Ok(()),
        "http" => Err(format!(
            "écriture CLI refusée en HTTP hors loopback ({host}) : HTTPS tailnet requis (D2)"
        )),
        // HTTPS : nom épinglé, ou loopback avec le même nom épinglé en SNI/vérification.
        "https" if host == PINNED_HOST || loopback => Ok(()),
        _ => Err(format!(
            "hôte HTTPS refusé ({host}) : nom épinglé {PINNED_HOST} ou loopback uniquement"
        )),
    }
}

/// Requête authentifiée ; HTTPS = rustls, racines publiques, nom épinglé,
/// aucun mode insecure. Le jeton n'est jamais journalisé.
#[allow(deprecated)] // provider ring explicite (même choix que transport::build_tls)
pub fn request_with_token(
    base: &str,
    token: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Result<Value, String> {
    validate_base(base)?;
    let (scheme, host_port) = split_base(base)?;
    let payload = body.map(|b| b.to_string()).unwrap_or_default();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nhost: {PINNED_HOST}\r\nauthorization: Bearer {token}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
        payload.len()
    );
    let tcp = TcpStream::connect(host_port)
        .map_err(|e| format!("Core injoignable sur {host_port} : {e}"))?;
    tcp.set_read_timeout(Some(Duration::from_secs(10))).ok();
    let resp = if scheme == "https" {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS versions: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
        let server_name = rustls::pki_types::ServerName::try_from(PINNED_HOST)
            .map_err(|e| format!("nom TLS épinglé invalide: {e}"))?;
        let conn = rustls::ClientConnection::new(std::sync::Arc::new(config), server_name)
            .map_err(|e| format!("TLS client: {e}"))?;
        let mut stream = rustls::StreamOwned::new(conn, tcp);
        stream
            .write_all(req.as_bytes())
            .map_err(|e| format!("TLS écriture (certificat refusé ?) : {e}"))?;
        // Core ferme après réponse (connection: close) sans close_notify :
        // un EOF après données reçues est la fin normale, pas une erreur.
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(_) if !buf.is_empty() => break,
                Err(e) => return Err(format!("TLS lecture : {e}")),
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    } else {
        let mut stream = tcp;
        stream
            .write_all(req.as_bytes())
            .map_err(|e| e.to_string())?;
        let mut resp = String::new();
        stream
            .read_to_string(&mut resp)
            .map_err(|e| e.to_string())?;
        resp
    };
    let status: u16 = resp
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let body_text = resp.split("\r\n\r\n").nth(1).unwrap_or("{}");
    let value: Value = serde_json::from_str(body_text).unwrap_or(Value::Null);
    if (200..300).contains(&(status as i32)) {
        Ok(value)
    } else {
        Err(format!("Core HTTP {status} : {}", value))
    }
}

/// Parse les options --cle valeur (options dupliquées refusées, comme status-agent.sh).
pub fn parse_opts(args: &[String]) -> Result<std::collections::HashMap<String, String>, String> {
    let mut out = std::collections::HashMap::new();
    let mut i = 0;
    while i < args.len() {
        let key = &args[i];
        if !key.starts_with("--") {
            return Err(format!("option inconnue : {key}"));
        }
        let value = args
            .get(i + 1)
            .ok_or_else(|| format!("option {key} sans valeur"))?;
        if out.insert(key.clone(), value.clone()).is_some() {
            return Err(format!("option dupliquée : {key}"));
        }
        i += 2;
    }
    Ok(out)
}

/// --progress status-agent : "42 %" / "42" -> estimation déclarée plafonnée 99 ;
/// texte libre -> libellé d'estimation sans chiffre inventé.
pub fn progress_to_estimate(progress: &str) -> Option<(u64, String)> {
    let trimmed = progress.trim();
    let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    let pct: u64 = digits.parse().ok()?;
    Some((pct.min(99), trimmed.to_string()))
}

pub fn run_agent_cli(args: &[String]) -> Result<Value, String> {
    let cfg = CliConfig::from_env()?;
    let mode = args.first().map(|s| s.as_str()).unwrap_or("");
    match mode {
        "upsert" => {
            let opts = parse_opts(&args[1..])?;
            let name = opts.get("--name").cloned().unwrap_or_default();
            let task = opts.get("--task").cloned().unwrap_or_default();
            let status = opts
                .get("--status")
                .cloned()
                .unwrap_or_else(|| "running".into());
            if name.is_empty() || task.is_empty() {
                return Err("usage: eve-core agent upsert --name N --task T --status S --started-at ISO --progress P [--parent P] [--project P] [--repo R] [--agent-id ID]".into());
            }
            let mut payload = json!({
                "name": name, "job": task, "task": task,
                "started_at": opts.get("--started-at").cloned().unwrap_or_default(),
                "parent": opts.get("--parent").cloned().unwrap_or_default(),
                "project_id": opts.get("--project").cloned().unwrap_or_default(),
                "repo_id": opts.get("--repo").cloned().unwrap_or_default(),
            });
            if let Some(id) = opts.get("--agent-id").and_then(|v| v.parse::<i64>().ok()) {
                payload["agent_id"] = json!(id);
            }
            // Déjà affecté : upsert met à jour job/statut/estimation (compat status-agent).
            let assigned = match cfg.command("agents.assign", payload) {
                Ok(v) => v,
                Err(e) if e.contains("already_assigned") => {
                    cfg.command("agents.set_job", json!({"name": name, "job": task}))?
                }
                Err(e) => return Err(e),
            };
            if status != "running" {
                cfg.command("agents.set_status", json!({"name": name, "status": status}))?;
            }
            if let Some(progress) = opts.get("--progress") {
                if let Some((pct, label)) = progress_to_estimate(progress) {
                    let _ = cfg.command(
                        "agents.declare_estimate",
                        json!({"name": name, "estimate_pct": pct, "label": label}),
                    );
                }
            }
            Ok(assigned)
        }
        "set-status" => {
            let opts = parse_opts(&args[1..])?;
            let name = opts.get("--name").cloned().unwrap_or_default();
            let status = opts.get("--status").cloned().unwrap_or_default();
            if name.is_empty() || status.is_empty() {
                return Err(
                    "usage: eve-core agent set-status --name N --status S [--progress P]".into(),
                );
            }
            let result =
                cfg.command("agents.set_status", json!({"name": name, "status": status}))?;
            if let Some(progress) = opts.get("--progress") {
                if let Some((pct, label)) = progress_to_estimate(progress) {
                    let _ = cfg.command(
                        "agents.declare_estimate",
                        json!({"name": name, "estimate_pct": pct, "label": label}),
                    );
                }
            }
            Ok(result)
        }
        "command" => {
            let typ = args
                .get(1)
                .ok_or("usage: eve-core agent command <agents.*> '<json>'")?;
            let payload: Value = args
                .get(2)
                .map(|t| {
                    serde_json::from_str(t).map_err(|e| format!("payload JSON invalide : {e}"))
                })
                .transpose()?
                .unwrap_or(json!({}));
            cfg.command(typ, payload)
        }
        "export-v5" => cfg.request("GET", "/api/v1/registry/export-v5", None),
        "memory" => {
            let id = args
                .get(1)
                .ok_or("usage: eve-core agent memory <agent_id>")?;
            cfg.request("GET", &format!("/api/v1/agents/{id}/memory/export"), None)
        }
        "list" => cfg.request("GET", "/api/v1/agents", None),
        _ => Err("usage: eve-core agent upsert|set-status|command|export-v5|memory|list".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn progress_estimation_plafonnee() {
        assert_eq!(progress_to_estimate("42 %"), Some((42, "42 %".into())));
        assert_eq!(progress_to_estimate("100 %").unwrap().0, 99);
        assert_eq!(progress_to_estimate("en cours"), None);
    }
    #[test]
    fn opts_dupliquees_refusees() {
        let args = vec![
            "--name".into(),
            "Bob".into(),
            "--name".into(),
            "Kevin".into(),
        ];
        assert!(parse_opts(&args).is_err());
    }
    #[test]
    fn url_http_tailnet_refusee_https_epingle_accepte() {
        // HTTP clair hors loopback : toujours refusé (pas de contournement).
        assert!(validate_base("http://100.108.146.3:2027").is_err());
        assert!(validate_base("http://iwindows.tail542617.ts.net:2027").is_err());
        assert!(validate_base("http://127.0.0.1:2027").is_ok());
        // HTTPS : nom épinglé (tailnet) et loopback même nom acceptés.
        assert!(validate_base("https://iwindows.tail542617.ts.net:2027").is_ok());
        assert!(validate_base("https://127.0.0.1:2027").is_ok());
        // Tout autre nom HTTPS refusé (pas de mode insecure, nom épinglé D2).
        assert!(validate_base("https://100.108.146.3:2027").is_err());
        assert!(validate_base("https://exemple.invalid:2027").is_err());
        std::env::set_var("EVE_CORE_URL", "http://100.108.146.3:2027");
        assert!(CliConfig::from_env().is_err());
        std::env::set_var("EVE_CORE_URL", "https://iwindows.tail542617.ts.net:2027");
        assert!(CliConfig::from_env().is_ok());
        std::env::remove_var("EVE_CORE_URL");
    }
}
