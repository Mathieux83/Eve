//! Adapter CLI mince d'inscription/update (étape 2), compatible status-agent.sh :
//!   eve-core agent upsert --name Bob --task "..." --status running \
//!       --started-at ISO --progress "..." [--parent Eve] [--project P] [--repo R]
//!   eve-core agent set-status --name Bob --status done [--progress "..."]
//!   eve-core agent command agents.prove_point '{"agent_id":1,...}'
//!   eve-core agent export-v5 | memory <id>
//! Écritures : HTTPS validé (racines publiques, nom épinglé
//! nom tailnet declare par EVE_CORE_HOST, D2) sur tailnet ou loopback ; HTTP clair
//! uniquement loopback (shadow sans certificat). Toute autre URL est refusée
//! côté CLI, et Core refuse aussi côté serveur (iPhone lecture seule).
//! Jeton lu dans un fichier, jamais en argv/log.
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

pub struct CliConfig {
    pub base: String,
    pub token_file: PathBuf,
}

impl CliConfig {
    pub fn from_env() -> Result<Self, String> {
        let pinned = pinned_host();
        let base = match std::env::var("EVE_CORE_URL") {
            Ok(url) if !url.trim().is_empty() => url.trim().trim_end_matches("/").to_string(),
            _ => match &pinned {
                Some(host) => format!("https://{host}:2027"),
                None => {
                    return Err(
                        "EVE_CORE_HOST absent : declarez le nom tailnet du PC (EVE_CORE_HOST) ou EVE_CORE_URL, aucun nom en dur"
                            .into(),
                    )
                }
            },
        };
        validate_base(&base, pinned.as_deref())?;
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
/// Nom TLS epingle (D2) : declare par EVE_CORE_HOST, jamais en dur dans le
/// depot. Forme exigee : nom tailnet en .ts.net (labels alphanumeriques,
/// tirets et points), sinon None et tout HTTPS tailnet est refuse.
pub fn pinned_host() -> Option<String> {
    let raw = std::env::var("EVE_CORE_HOST").ok()?;
    let host = raw.trim().trim_end_matches(".").to_ascii_lowercase();
    let valid = host.ends_with(".ts.net")
        && host.len() > ".ts.net".len()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        && !host.starts_with(".")
        && !host.contains("..");
    valid.then_some(host)
}

fn split_base(base: &str) -> Result<(&str, &str), String> {
    if let Some(rest) = base.strip_prefix("https://") {
        Ok(("https", rest.split("/").next().unwrap_or("")))
    } else if let Some(rest) = base.strip_prefix("http://") {
        Ok(("http", rest.split("/").next().unwrap_or("")))
    } else {
        Err("EVE_CORE_URL : https://<nom-tailnet>.ts.net:<port> (ou http://127.0.0.1:<port> shadow sans certificat) uniquement".into())
    }
}

pub fn validate_base(base: &str, pinned: Option<&str>) -> Result<(), String> {
    let (scheme, host_port) = split_base(base)?;
    let host = host_port
        .rsplit_once(":")
        .map(|(h, _)| h)
        .unwrap_or(host_port);
    let loopback = matches!(host, "127.0.0.1" | "::1" | "localhost");
    match scheme {
        // HTTP clair : loopback seulement, jamais tailnet.
        "http" if loopback => Ok(()),
        "http" => Err(format!(
            "ecriture CLI refusee en HTTP hors loopback ({host}) : HTTPS tailnet requis (D2)"
        )),
        // HTTPS : nom epingle declare, ou loopback avec le meme nom en SNI.
        "https" if loopback => Ok(()),
        "https" if pinned == Some(host) => Ok(()),
        _ => Err(format!(
            "hote HTTPS refuse ({host}) : nom epingle EVE_CORE_HOST ou loopback uniquement"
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
    let pinned = pinned_host();
    validate_base(base, pinned.as_deref())?;
    let (scheme, host_port) = split_base(base)?;
    let host_header = pinned.as_deref().unwrap_or(host_port);
    let payload = body.map(|b| b.to_string()).unwrap_or_default();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nhost: {host_header}\r\nauthorization: Bearer {token}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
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
        let server_name = rustls::pki_types::ServerName::try_from(
            pinned
                .clone()
                .ok_or("EVE_CORE_HOST absent : nom TLS epingle requis pour HTTPS")?,
        )
        .map_err(|e| format!("nom TLS epingle invalide: {e}"))?;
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
    fn identity_id_alias_et_csv_skills() {
        let args: Vec<String> = ["--identity-id", "2", "--manual-skills", "security-audit, rust-skills"]
            .iter().map(|s| s.to_string()).collect();
        let opts = parse_opts(&args).unwrap();
        assert_eq!(agent_id_opt(&opts), Some(2));
        assert_eq!(csv_opt(&opts, "--manual-skills"), vec!["security-audit", "rust-skills"]);
        let args: Vec<String> = ["--agent-id", "28"].iter().map(|s| s.to_string()).collect();
        assert_eq!(agent_id_opt(&parse_opts(&args).unwrap()), Some(28));
    }
    #[test]
    fn spawn_brief_charge_les_trois_fichiers_du_dossier() {
        let dir = std::env::temp_dir().join(format!("eve-core-spawn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ident = dir.join("coordinateurs").join("id-002-kevin");
        std::fs::create_dir_all(&ident).unwrap();
        std::fs::write(dir.join("registry.json"), r#"{"identities":[{"id":2,"name":"Kevin","role":"coordinateur","family":"coordinateurs","subcategory":"coordination","specialty":"backend","tags":["api"],"path":"coordinateurs/id-002-kevin","skills":{"model_invoked":["mp-code-review"]}}]}"#).unwrap();
        for f in ["AGENTS.md", "PROFILE.md", "HISTORY.md"] {
            std::fs::write(ident.join(f), format!("# {f} Kevin\n")).unwrap();
        }
        let brief = load_spawn_brief(&dir, 2).unwrap();
        assert_eq!(brief["agent_id"], 2);
        assert_eq!(brief["name"], "Kevin");
        assert_eq!(brief["family"], "coordinateurs");
        assert_eq!(brief["files_loaded"].as_array().unwrap().len(), 3);
        assert!(brief["files_sha256"]["AGENTS.md"].as_str().unwrap().len() == 64);
        std::fs::remove_file(ident.join("HISTORY.md")).unwrap();
        assert!(load_spawn_brief(&dir, 2).is_err());
        let _ = std::fs::remove_dir_all(&dir);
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
        // Fixtures fictives : nom exemple + IP tailnet construite par octets.
        let pinned = Some("pc.exemple.ts.net");
        let tailnet_ip = std::net::IpAddr::from([100, 108, 3, 3]);
        assert!(validate_base(&format!("http://{tailnet_ip}:2027"), pinned).is_err());
        assert!(validate_base("http://pc.exemple.ts.net:2027", pinned).is_err());
        assert!(validate_base("http://127.0.0.1:2027", pinned).is_ok());
        assert!(validate_base("https://pc.exemple.ts.net:2027", pinned).is_ok());
        assert!(validate_base("https://127.0.0.1:2027", pinned).is_ok());
        // Sans nom declare, HTTPS tailnet refuse ; autre nom refuse aussi.
        assert!(validate_base("https://pc.exemple.ts.net:2027", None).is_err());
        assert!(validate_base(&format!("https://{tailnet_ip}:2027"), pinned).is_err());
        assert!(validate_base("https://exemple.invalid:2027", pinned).is_err());
        std::env::set_var("EVE_CORE_HOST", "pc.exemple.ts.net");
        std::env::set_var("EVE_CORE_URL", format!("http://{tailnet_ip}:2027"));
        assert!(CliConfig::from_env().is_err());
        std::env::set_var("EVE_CORE_URL", "https://pc.exemple.ts.net:2027");
        assert!(CliConfig::from_env().is_ok());
        std::env::remove_var("EVE_CORE_URL");
        std::env::remove_var("EVE_CORE_HOST");
    }
}
