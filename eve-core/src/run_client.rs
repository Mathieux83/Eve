//! Client Eve Run point 7.3, preparation isolee uniquement.
//!
//! Defaut fail-closed : route v5 (file commands.jsonl + results/).
//! Route Core seulement via `isolated()` + `switch_to_core_isolated()`,
//! base loopback HTTP port explicite different de 2027 : ce client ne
//! peut pas toucher le Core prod/shadow 2027 ni changer tokens/scopes.
//! `rollback_to_v5()` est toujours possible et idempotent : c est le
//! retour v5 a prouver avant toute bascule prod supervisee (dernier,
//! canal PC unique). Aucun cablage send-command prod ici.
use serde_json::json;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    V5,
    Core,
}

#[derive(Debug, Clone)]
pub struct RunRequest {
    pub cmd: String,
    pub lane: Option<String>,
    pub tags: Vec<String>,
    pub cwd: Option<String>,
    pub timeout_s: u64,
}

#[derive(Debug, Clone)]
pub struct RunOutcome {
    pub id: String,
    pub route: &'static str,
    pub status: String,
    pub exit_code: i32,
    pub output: String,
}

#[derive(Clone)]
struct CoreEndpoint {
    base: String,
    token: String,
}

/// Base isolee seulement : http loopback, port explicite, jamais 2027.
pub fn validate_isolated_base(base: &str) -> Result<(), String> {
    let rest = base
        .strip_prefix("http://")
        .ok_or("base isolee refusee : http://127.0.0.1:<port> uniquement")?;
    let host_port = rest.split('/').next().unwrap_or("");
    let (host, port) = host_port
        .rsplit_once(':')
        .ok_or("base isolee refusee : port explicite requis")?;
    if !matches!(host, "127.0.0.1" | "localhost" | "[::1]") {
        return Err(format!("base isolee refusee : hote non loopback ({host})"));
    }
    let port: u16 = port
        .parse()
        .map_err(|_| "base isolee refusee : port invalide".to_string())?;
    if port == 2027 || port == 0 {
        return Err("base isolee refusee : port 2027 (Core prod/shadow) interdit ici".into());
    }
    Ok(())
}

#[derive(Clone)]
pub struct RoutedRunClient {
    route: Route,
    core: Option<CoreEndpoint>,
    v5_dir: PathBuf,
    poll: Duration,
    deadline: Duration,
}

impl RoutedRunClient {
    /// Route v5 seule, aucun endpoint Core : etat prod actuel.
    pub fn v5_only(v5_dir: PathBuf) -> Self {
        Self {
            route: Route::V5,
            core: None,
            v5_dir,
            poll: Duration::from_millis(200),
            deadline: Duration::from_secs(600),
        }
    }

    /// Client isole : demarre en v5, Core loopback non-2027 seulement.
    pub fn isolated(base: &str, token: &str, v5_dir: PathBuf) -> Result<Self, String> {
        validate_isolated_base(base)?;
        if token.trim().is_empty() {
            return Err("jeton isole vide refuse".into());
        }
        let mut client = Self::v5_only(v5_dir);
        client.core = Some(CoreEndpoint {
            base: base.trim_end_matches('/').to_string(),
            token: token.to_string(),
        });
        Ok(client)
    }

    pub fn route(&self) -> Route {
        self.route
    }

    pub fn switch_to_core_isolated(&mut self) -> Result<(), String> {
        if self.core.is_none() {
            return Err("bascule Core refusee : aucun endpoint isole configure".into());
        }
        self.route = Route::Core;
        Ok(())
    }

    /// Retour v5 : toujours possible, idempotent, aucun double executor
    /// cote client (une seule route active a la fois).
    pub fn rollback_to_v5(&mut self) {
        self.route = Route::V5;
    }

    pub fn submit_and_wait(&self, req: &RunRequest) -> Result<RunOutcome, String> {
        match self.route {
            Route::V5 => self.submit_v5(req),
            Route::Core => self.submit_core(req),
        }
    }

    fn submit_core(&self, req: &RunRequest) -> Result<RunOutcome, String> {
        let core = self.core.as_ref().ok_or("route Core sans endpoint isole")?;
        validate_isolated_base(&core.base)?;
        let id = crate::protocol::new_ulid();
        let body = json!({
            "id": id,
            "type": "run.submit",
            "payload": {
                "cmd": req.cmd,
                "lane": req.lane,
                "tags": req.tags,
                "cwd": req.cwd,
                "timeout_s": req.timeout_s.clamp(1, 600),
            },
        });
        crate::cli::request_with_token(
            &core.base,
            &core.token,
            "POST",
            "/api/v1/run/commands",
            Some(&body),
        )?;
        let start = Instant::now();
        loop {
            let value = crate::cli::request_with_token(
                &core.base,
                &core.token,
                "GET",
                &format!("/api/v1/run/{id}"),
                None,
            )?;
            let run = &value["run"];
            let status = run["status"].as_str().unwrap_or("").to_string();
            if matches!(
                status.as_str(),
                "finished" | "failed" | "cancelled" | "timeout" | "interrupted"
            ) {
                return Ok(RunOutcome {
                    id,
                    route: "core-isole",
                    status,
                    exit_code: run["exit_code"].as_i64().unwrap_or(1) as i32,
                    output: run["output"].as_str().unwrap_or("").to_string(),
                });
            }
            if start.elapsed()
                > self
                    .deadline
                    .min(Duration::from_secs(req.timeout_s.clamp(1, 600) + 60))
            {
                return Err(format!(
                    "client Core isole : delai depasse, statut {status}"
                ));
            }
            std::thread::sleep(self.poll);
        }
    }

    fn submit_v5(&self, req: &RunRequest) -> Result<RunOutcome, String> {
        std::fs::create_dir_all(self.v5_dir.join("results"))
            .map_err(|e| format!("file v5 illisible : {e}"))?;
        let id = crate::protocol::new_ulid();
        let mut line = json!({ "id": id, "cmd": req.cmd, "tags": req.tags });
        if let Some(cwd) = &req.cwd {
            line["cwd"] = json!(cwd);
        }
        if let Some(lane) = &req.lane {
            line["lane"] = json!(lane);
        }
        let commands = self.v5_dir.join("commands.jsonl");
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&commands)
            .map_err(|e| format!("file v5 illisible : {e}"))?;
        writeln!(file, "{line}").map_err(|e| format!("file v5 illisible : {e}"))?;
        drop(file);
        let exit_file = self.v5_dir.join("results").join(format!("{id}.exit"));
        let txt_file = self.v5_dir.join("results").join(format!("{id}.txt"));
        let start = Instant::now();
        loop {
            if let Ok(raw) = std::fs::read_to_string(&exit_file) {
                if let Ok(code) = raw.trim().parse::<i32>() {
                    // Sortie acceptee apres .exit numerique (contrat v5).
                    let output = std::fs::read_to_string(&txt_file).unwrap_or_default();
                    return Ok(RunOutcome {
                        id,
                        route: "v5",
                        status: if code == 0 { "finished" } else { "failed" }.into(),
                        exit_code: code,
                        output,
                    });
                }
            }
            if start.elapsed()
                > self
                    .deadline
                    .min(Duration::from_secs(req.timeout_s.clamp(1, 600) + 60))
            {
                return Err("client v5 : delai depasse, aucun .exit numerique".into());
            }
            std::thread::sleep(self.poll);
        }
    }
}

/// Entree CLI isolee : `eve-core run-client --isolated -- <commande>`.
/// Env : EVE_RUN_CLIENT_BASE, EVE_RUN_CLIENT_TOKEN_FILE,
/// EVE_RUN_CLIENT_V5_DIR. Sans --isolated ou base 2027 : refus.
pub fn run_client_cli(args: &[String]) -> Result<RunOutcome, String> {
    if args.first().map(|s| s.as_str()) != Some("--isolated") {
        return Err(
            "run-client refuse : --isolated requis, bascule prod 7.3 = geste supervise".into(),
        );
    }
    let sep = args
        .iter()
        .position(|a| a == "--")
        .ok_or("usage: eve-core run-client --isolated -- <commande>")?;
    let cmd = args[sep + 1..].join(" ");
    if cmd.trim().is_empty() {
        return Err("usage: eve-core run-client --isolated -- <commande>".into());
    }
    let base = std::env::var("EVE_RUN_CLIENT_BASE")
        .map_err(|_| "EVE_RUN_CLIENT_BASE absent (http://127.0.0.1:<port hors 2027>)")?;
    validate_isolated_base(&base)?;
    let token_file = std::env::var("EVE_RUN_CLIENT_TOKEN_FILE")
        .map_err(|_| "EVE_RUN_CLIENT_TOKEN_FILE absent")?;
    let token = std::fs::read_to_string(&token_file)
        .map(|t| t.trim().to_string())
        .map_err(|e| format!("jeton isole illisible : {e}"))?;
    let v5_dir = PathBuf::from(
        std::env::var("EVE_RUN_CLIENT_V5_DIR")
            .map_err(|_| "EVE_RUN_CLIENT_V5_DIR absent (file v5 de retour)")?,
    );
    let mut client = RoutedRunClient::isolated(&base, &token, v5_dir)?;
    client.switch_to_core_isolated()?;
    let outcome = client.submit_and_wait(&RunRequest {
        cmd,
        lane: Some("Adam".into()),
        tags: vec![],
        cwd: None,
        timeout_s: 600,
    });
    client.rollback_to_v5();
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_isolee_refuse_2027_et_non_loopback() {
        assert!(validate_isolated_base("http://127.0.0.1:2027").is_err());
        assert!(validate_isolated_base("http://127.0.0.1:0").is_err());
        assert!(validate_isolated_base("https://127.0.0.1:18080").is_err());
        assert!(validate_isolated_base("http://192.168.1.2:18080").is_err());
        assert!(validate_isolated_base("http://127.0.0.1").is_err());
        assert!(validate_isolated_base("http://127.0.0.1:18080").is_ok());
        assert!(validate_isolated_base("http://localhost:18080").is_ok());
    }

    #[test]
    fn defaut_v5_bascule_sans_endpoint_refusee_rollback_idempotent() {
        let mut client = RoutedRunClient::v5_only(PathBuf::from("v5-temp"));
        assert_eq!(client.route(), Route::V5);
        assert!(client.switch_to_core_isolated().is_err());
        client.rollback_to_v5();
        client.rollback_to_v5();
        assert_eq!(client.route(), Route::V5);
    }
}
