//! Adapter CLI mince d'inscription/update (étape 2), compatible status-agent.sh :
//!   eve-core agent upsert --name Bob --task "..." --status running \
//!       --started-at ISO --progress "..." [--parent Eve] [--project P] [--repo R]
//!   eve-core agent set-status --name Bob --status done [--progress "..."]
//!   eve-core agent command agents.prove_point '{"agent_id":1,...}'
//!   eve-core agent export-v5 | memory <id>
//!   eve-core agent spawn-brief --identity-id 8 --registry-dir <registre>
//!   eve-core agent upsert --identity-id 8 --registry-dir <registre> --task "..." --stage implementation
//!   eve-core agent upsert --select-family workers --select-tags api --task "..." --stage implementation
//!   eve-core agent finish --identity-id 8 --outcome done --summary "..." --lesson "..."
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

/// --identity-id (registre 61) ou --agent-id (compat) : meme identite.
pub fn agent_id_opt(opts: &std::collections::HashMap<String, String>) -> Option<i64> {
    opts.get("--identity-id")
        .or_else(|| opts.get("--agent-id"))
        .and_then(|v| v.trim().parse().ok())
}
/// Option CSV "--manual-skills a, b" -> ["a", "b"] (absente = vide).
pub fn csv_opt(opts: &std::collections::HashMap<String, String>, key: &str) -> Vec<String> {
    opts.get(key)
        .map(|v| {
            v.split(',')
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect()
        })
        .unwrap_or_default()
}
/// Brief de spawn 3bis.3 : lit registry.json + AGENTS.md/PROFILE.md/
/// HISTORY.md du dossier identite, empreintes sha256 a l'appui. Un fichier
/// absent ou un chemin qui sort du registre refuse le spawn (pas de preuve).
pub fn load_spawn_brief(registry_dir: &std::path::Path, agent_id: i64) -> Result<Value, String> {
    let raw = std::fs::read_to_string(registry_dir.join("registry.json")).map_err(|e| {
        format!(
            "registry.json illisible dans {} : {e}",
            registry_dir.display()
        )
    })?;
    let reg: Value =
        serde_json::from_str(&raw).map_err(|e| format!("registry.json invalide : {e}"))?;
    let ident = reg
        .get("identities")
        .and_then(|v| v.as_array())
        .and_then(|list| {
            list.iter().find(|i| {
                i.get("id")
                    .or_else(|| i.get("agent_id"))
                    .and_then(|v| v.as_i64())
                    == Some(agent_id)
            })
        })
        .ok_or_else(|| format!("identite ID {agent_id} absente du registre"))?;
    let rel = ident
        .get("path")
        .or_else(|| ident.get("directory"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let rel_path = std::path::Path::new(&rel);
    if rel.is_empty()
        || rel_path.is_absolute()
        || rel_path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(format!(
            "chemin de dossier refuse pour ID {agent_id} : {rel}"
        ));
    }
    let dir = registry_dir.join(rel_path);
    let mut hashes = serde_json::Map::new();
    for f in ["AGENTS.md", "PROFILE.md", "HISTORY.md"] {
        let bytes = std::fs::read(dir.join(f)).map_err(|e| {
            format!(
                "spawn ID {agent_id} : {f} illisible dans {} : {e}",
                dir.display()
            )
        })?;
        hashes.insert(f.into(), json!(crate::chat::sha256_hex(&bytes)));
    }
    let field = |k: &str| ident.get(k).cloned().unwrap_or(Value::Null);
    Ok(json!({
        "agent_id": agent_id, "identity_id": agent_id,
        "name": field("name"), "role": field("role"),
        "family": field("family"), "subcategory": field("subcategory"),
        "specialty": field("specialty"), "tags": field("tags"),
        "skills": field("skills"), "directory": rel,
        "files_loaded": ["AGENTS.md", "PROFILE.md", "HISTORY.md"],
        "files_sha256": Value::Object(hashes),
    }))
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

/// ID CLI valide : entier, --agent-id et --identity-id coherents.
fn checked_id_opt(opts: &Opts) -> Result<Option<i64>, String> {
    if let (Some(a), Some(b)) = (opts.get("--agent-id"), opts.get("--identity-id")) {
        if a.trim() != b.trim() {
            return Err("--agent-id et --identity-id differents".into());
        }
    }
    let id = agent_id_opt(opts);
    if (opts.contains_key("--agent-id") || opts.contains_key("--identity-id")) && id.is_none() {
        return Err("--agent-id/--identity-id : entier requis".into());
    }
    Ok(id)
}
/// Brief de spawn resolu par nom dans le registre local (upsert --name).
fn spawn_brief_for_name(dir: &std::path::Path, name: &str) -> Result<Value, String> {
    let raw = std::fs::read_to_string(dir.join("registry.json"))
        .map_err(|e| format!("registry.json illisible dans {} : {e}", dir.display()))?;
    let reg: Value =
        serde_json::from_str(&raw).map_err(|e| format!("registry.json invalide : {e}"))?;
    let id = reg
        .get("identities")
        .and_then(|v| v.as_array())
        .and_then(|list| {
            list.iter().find(|i| {
                i.get("name")
                    .and_then(|v| v.as_str())
                    .map(|n| n.eq_ignore_ascii_case(name))
                    .unwrap_or(false)
            })
        })
        .and_then(|i| {
            i.get("id")
                .or_else(|| i.get("agent_id"))
                .and_then(|v| v.as_i64())
        })
        .ok_or_else(|| format!("nom {name} absent du registre local"))?;
    load_spawn_brief(dir, id)
}

type Opts = std::collections::HashMap<String, String>;
fn registry_dir_opt(opts: &Opts) -> Option<PathBuf> {
    opts.get("--registry-dir")
        .cloned()
        .or_else(|| std::env::var("EVE_AGENTS_REGISTRY_DIR").ok())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}
fn bool_opt(opts: &Opts, key: &str) -> bool {
    matches!(
        opts.get(key)
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref(),
        Some("true" | "oui" | "yes" | "1")
    )
}
/// Criteres de selection libre 3bis.4 depuis la CLI, None si aucun.
fn select_criteria(opts: &Opts) -> Option<Value> {
    let mut c = serde_json::Map::new();
    for (opt, key) in [
        ("--select-family", "family"),
        ("--select-subcategory", "subcategory"),
        ("--select-specialty", "specialty"),
        ("--select-role", "role"),
    ] {
        if let Some(v) = opts.get(opt) {
            c.insert(key.into(), json!(v));
        }
    }
    let tags = csv_opt(opts, "--select-tags");
    if !tags.is_empty() {
        c.insert("tags".into(), json!(tags));
    }
    if c.is_empty() {
        None
    } else {
        Some(Value::Object(c))
    }
}
fn card_matches(card: &Value, criteria: &Value) -> bool {
    let eq = |key: &str| {
        let want = criteria.get(key).and_then(|v| v.as_str()).unwrap_or("");
        want.is_empty()
            || card
                .get(key)
                .and_then(|v| v.as_str())
                .map(|got| {
                    got.eq_ignore_ascii_case(want)
                        || (key == "subcategory"
                            && got
                                .to_ascii_lowercase()
                                .starts_with(&format!("{}/", want.to_ascii_lowercase())))
                        || (key == "specialty"
                            && got
                                .to_ascii_lowercase()
                                .contains(&want.to_ascii_lowercase()))
                })
                .unwrap_or(false)
    };
    let tags_ok = criteria
        .get("tags")
        .and_then(|v| v.as_array())
        .map(|want| {
            want.iter().all(|t| {
                card.get("tags")
                    .and_then(|v| v.as_array())
                    .map(|got| {
                        got.iter().any(|g| {
                            g.as_str()
                                .map(|g| g.eq_ignore_ascii_case(t.as_str().unwrap_or("")))
                                .unwrap_or(false)
                        })
                    })
                    .unwrap_or(false)
            })
        })
        .unwrap_or(true);
    eq("family") && eq("subcategory") && eq("specialty") && eq("role") && tags_ok
}
/// Candidats libres tries par ID (miroir CLI de select_free Core ; Core
/// reste l'arbitre anti-double au moment de l'affectation).
fn free_candidates(list: &Value, criteria: &Value) -> Vec<i64> {
    let mut ids: Vec<i64> = list
        .get("agents")
        .and_then(|v| v.as_array())
        .map(|cards| {
            cards
                .iter()
                .filter(|c| {
                    c.get("free").and_then(|v| v.as_bool()).unwrap_or(false)
                        && card_matches(c, criteria)
                })
                .filter_map(|c| c.get("agent_id").and_then(|v| v.as_i64()))
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids.dedup();
    ids
}
/// Payload agents.* cible par ID si connu, sinon par nom (compat).
fn with_identity(mut payload: Value, id: Option<i64>, name: &str) -> Value {
    if let Some(id) = id {
        payload["agent_id"] = json!(id);
    } else if !name.is_empty() {
        payload["name"] = json!(name);
    }
    payload
}

pub fn run_agent_cli(args: &[String]) -> Result<Value, String> {
    let mode = args.first().map(|s| s.as_str()).unwrap_or("");
    if mode == "spawn-brief" {
        // Local, sans Core ni jeton : preuve d'identite chargee (3bis.3).
        let opts = parse_opts(&args[1..])?;
        let id = checked_id_opt(&opts)?
            .ok_or("usage: eve-core agent spawn-brief --identity-id ID --registry-dir DIR")?;
        let dir = registry_dir_opt(&opts)
            .ok_or("--registry-dir DIR (ou EVE_AGENTS_REGISTRY_DIR) requis")?;
        return load_spawn_brief(&dir, id);
    }
    let cfg = CliConfig::from_env()?;
    match mode {
        "upsert" => {
            let opts = parse_opts(&args[1..])?;
            let mut name = opts.get("--name").cloned().unwrap_or_default();
            let task = opts.get("--task").cloned().unwrap_or_default();
            let status = opts.get("--status").cloned()
                .unwrap_or_else(|| "running".into());
            let id = checked_id_opt(&opts)?;
            let criteria = select_criteria(&opts);
            if criteria.is_some() && (id.is_some() || !name.is_empty()) {
                return Err("selection libre et --name/--identity-id exclusifs".into());
            }
            if task.is_empty() || (name.is_empty() && id.is_none() && criteria.is_none()) {
                return Err("usage: eve-core agent upsert (--name N | --identity-id ID | --select-family F [--select-subcategory S] [--select-specialty X] [--select-tags a,b]) --task T [--status S] [--started-at ISO] [--progress P] [--parent P|--parent-identity-id ID] [--project P] [--repo R] [--registry-dir DIR] [--stage E] [--skills a,b] [--manual-skills a,b] [--user-skills a,b --mathieux-demand true]".into());
            }
            let mut payload = json!({
                "name": name, "job": task, "task": task,
                "started_at": opts.get("--started-at").cloned().unwrap_or_default(),
                "parent": opts.get("--parent").cloned().unwrap_or_default(),
                "project_id": opts.get("--project").cloned().unwrap_or_default(),
                "repo_id": opts.get("--repo").cloned().unwrap_or_default(),
                "stage": opts.get("--stage").cloned().unwrap_or_default(),
                "skills": csv_opt(&opts, "--skills"),
                "manual_skills": csv_opt(&opts, "--manual-skills"),
                "user_skills": csv_opt(&opts, "--user-skills"),
                "mathieux_demand": bool_opt(&opts, "--mathieux-demand"),
            });
            if let Some(pid) = opts.get("--parent-identity-id")
                .or_else(|| opts.get("--parent-id"))
                .and_then(|v| v.trim().parse::<i64>().ok()) {
                payload["parent_agent_id"] = json!(pid);
            }
            let registry_dir = registry_dir_opt(&opts);
            let assigned = if let (Some(criteria), Some(dir)) = (&criteria, &registry_dir) {
                // Selection + preuve spawn : Core arbitre l'anti-double,
                // already_assigned fait passer au candidat libre suivant.
                let list = cfg.request("GET", "/api/v1/agents?limit=500", None)?;
                let mut result = None;
                for candidate in free_candidates(&list, criteria) {
                    let brief = load_spawn_brief(dir, candidate)?;
                    let mut p = payload.clone();
                    p["agent_id"] = json!(candidate);
                    p["name"] = brief["name"].clone();
                    p["spawn"] = brief;
                    match cfg.command("agents.assign", p) {
                        Ok(v) => { result = Some(v); break; }
                        Err(e) if e.contains("already_assigned") => continue,
                        Err(e) => return Err(e),
                    }
                }
                result.ok_or_else(|| "no_free_agent : aucune identite libre pour ces criteres, escalade au coordinateur".to_string())?
            } else {
                if let Some(criteria) = &criteria {
                    payload["select"] = criteria.clone();
                }
                if let Some(id) = id {
                    payload["agent_id"] = json!(id);
                    if let Some(dir) = &registry_dir {
                        let brief = load_spawn_brief(dir, id)?;
                        if name.is_empty() {
                            name = brief["name"].as_str().unwrap_or_default().into();
                            payload["name"] = json!(name);
                        }
                        payload["spawn"] = brief;
                    }
                } else if let Some(dir) = &registry_dir {
                    if !name.is_empty() {
                        payload["spawn"] = spawn_brief_for_name(dir, &name)?;
                    }
                }
                // Identite explicite deja affectee : upsert compat
                // status-agent. Selection libre : refus anti-double tel quel.
                match cfg.command("agents.assign", payload) {
                    Ok(v) => v,
                    Err(e) if e.contains("already_assigned") && criteria.is_none() => {
                        cfg.command("agents.set_job",
                            with_identity(json!({"job": task}), id, &name))?
                    }
                    Err(e) => return Err(e),
                }
            };
            let assigned_id = assigned["card"]["agent_id"].as_i64().or(id);
            if status != "running" {
                cfg.command("agents.set_status",
                    with_identity(json!({"status": status}), assigned_id, &name))?;
            }
            if let Some(progress) = opts.get("--progress") {
                if let Some((pct, label)) = progress_to_estimate(progress) {
                    let _ = cfg.command("agents.declare_estimate", with_identity(
                        json!({"estimate_pct": pct, "label": label}), assigned_id, &name));
                }
            }
            Ok(assigned)
        }
        "set-status" => {
            let opts = parse_opts(&args[1..])?;
            let name = opts.get("--name").cloned().unwrap_or_default();
            let id = checked_id_opt(&opts)?;
            let status = opts.get("--status").cloned().unwrap_or_default();
            if (name.is_empty() && id.is_none()) || status.is_empty() {
                return Err(
                    "usage: eve-core agent set-status (--name N | --identity-id ID) --status S [--progress P]".into(),
                );
            }
            let result = cfg.command("agents.set_status",
                with_identity(json!({"status": status}), id, &name))?;
            if let Some(progress) = opts.get("--progress") {
                if let Some((pct, label)) = progress_to_estimate(progress) {
                    let _ = cfg.command("agents.declare_estimate", with_identity(
                        json!({"estimate_pct": pct, "label": label}), id, &name));
                }
            }
            Ok(result)
        }
        "finish" => {
            // 3bis.7 : fin de run explicite, affectation liberee, lecon et
            // delegations journalisees (PROFILE/HISTORY via memory export).
            let opts = parse_opts(&args[1..])?;
            let name = opts.get("--name").cloned().unwrap_or_default();
            let id = checked_id_opt(&opts)?;
            let outcome = opts.get("--outcome").or_else(|| opts.get("--status"))
                .cloned().unwrap_or_else(|| "done".into());
            if (name.is_empty() && id.is_none())
                || !matches!(outcome.as_str(), "done" | "failed" | "blocked" | "cancelled") {
                return Err("usage: eve-core agent finish (--name N | --identity-id ID) [--outcome done|failed|blocked] [--summary S] [--lesson L] [--delegations a,b]".into());
            }
            let summary = opts.get("--summary").or_else(|| opts.get("--progress"))
                .cloned().unwrap_or_default();
            cfg.command("agents.unassign", with_identity(json!({
                "outcome": outcome, "summary": summary,
                "lesson": opts.get("--lesson").cloned().unwrap_or_default(),
                "delegations": csv_opt(&opts, "--delegations"),
            }), id, &name))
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
        _ => Err("usage: eve-core agent upsert|set-status|finish|spawn-brief|command|export-v5|memory|list".into()),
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
        let args: Vec<String> = [
            "--identity-id",
            "2",
            "--manual-skills",
            "security-audit, rust-skills",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let opts = parse_opts(&args).unwrap();
        assert_eq!(agent_id_opt(&opts), Some(2));
        assert_eq!(
            csv_opt(&opts, "--manual-skills"),
            vec!["security-audit", "rust-skills"]
        );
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
    fn selection_cli_criteres_et_candidats_libres_tries() {
        let args: Vec<String> = [
            "--select-family",
            "workers",
            "--select-subcategory",
            "backend",
            "--select-tags",
            "api, websocket",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let criteria = select_criteria(&parse_opts(&args).unwrap()).unwrap();
        assert_eq!(criteria["family"], "workers");
        let list = json!({"agents": [
            {"agent_id": 29, "family": "workers", "subcategory": "backend/api-serveur",
             "tags": ["api"], "free": true},
            {"agent_id": 28, "family": "workers", "subcategory": "backend/api-serveur",
             "tags": ["api", "websocket"], "free": true},
            {"agent_id": 27, "family": "workers", "subcategory": "backend/api-serveur",
             "tags": ["api", "websocket"], "free": false},
        ]});
        assert_eq!(free_candidates(&list, &criteria), vec![28]);
        assert!(select_criteria(&parse_opts(&[]).unwrap()).is_none());
        assert_eq!(
            csv_opt(&parse_opts(&[]).unwrap(), "--skills"),
            Vec::<String>::new()
        );
    }
    #[test]
    fn spawn_brief_chemin_hors_registre_refuse() {
        let dir =
            std::env::temp_dir().join(format!("eve-core-spawn-traversal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("registry.json"),
            r#"{"identities":[{"id":2,"name":"Kevin","path":"../dehors"}]}"#,
        )
        .unwrap();
        assert!(load_spawn_brief(&dir, 2).is_err());
        assert!(load_spawn_brief(&dir, 99).is_err());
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
