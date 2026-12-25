//! Binaire eve-core. Étape 1 : shadow lecture seule, aucun service installé (D1 cible,
//! pas en étape 1), executor v5 intact. Rollback = arrêter ce processus + export v5 shadow.
use eve_core::auth::{provision_client, AuthStore, ClientRecord};
use eve_core::config::Config;
use eve_core::hub::Hub;
use eve_core::store::JsonlStore;
use eve_core::transport::{start, AppState};
use std::path::PathBuf;
use std::sync::Arc;

fn acl_restrict(path: &std::path::Path) {
    // ACL fichiers (§8) : héritage coupé, utilisateur courant + SYSTEM seulement.
    #[cfg(windows)]
    {
        if let Ok(user) = std::env::var("USERNAME") {
            let _ = std::process::Command::new("icacls")
                .arg(path)
                .args([
                    "/inheritance:r",
                    "/grant:r",
                    &format!("{user}:F"),
                    "SYSTEM:F",
                    "/remove:g",
                    "Administrators",
                    "Users",
                    "Everyone",
                    "Authenticated Users",
                ])
                .output();
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
    }
}

fn init_client(
    cfg: &Config,
    client_id: &str,
    kind: &str,
    scopes: &str,
    rotate: bool,
) -> Result<(), String> {
    std::fs::create_dir_all(&cfg.data_dir).map_err(|e| format!("data dir: {e}"))?;
    acl_restrict(&cfg.data_dir);
    let clients: Vec<ClientRecord> = if cfg.clients_file.exists() {
        let text = std::fs::read_to_string(&cfg.clients_file).map_err(|e| e.to_string())?;
        serde_json::from_str(&text).map_err(|e| format!("clients.json invalide: {e}"))?
    } else {
        Vec::new()
    };
    // Appairage durable : sans --rotate, un client existant garde son
    // token (mise a jour scopes/kind seulement), l'appareil deja
    // appaire (localStorage iPhone) continue de fonctionner.
    let out = provision_client(clients, client_id, kind, scopes, rotate)?;
    // Ecriture atomique du registre clients (hash seulement, jamais le jeton).
    let tmp = cfg.clients_file.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(&out.clients).unwrap())
        .map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &cfg.clients_file).map_err(|e| e.to_string())?;
    acl_restrict(&cfg.clients_file);
    let token_file: PathBuf = cfg.data_dir.join(format!("{client_id}.token"));
    println!(
        "client {client_id} ({kind}) scopes={}",
        out.scopes.join(",")
    );
    match &out.new_token {
        Some(token) => {
            // Jeton en clair uniquement dans le fichier du client, ACL
            // restreinte, jamais affiche. Nouveau QR a scanner requis.
            std::fs::write(&token_file, token).map_err(|e| e.to_string())?;
            acl_restrict(&token_file);
            println!(
                "nouveau jeton genere ({}), appairage a refaire (nouveau QR)",
                token_file.display()
            );
        }
        None => {
            println!("jeton existant preserve : appairage durable, aucun nouveau QR requis (--rotate pour regenerer)");
            if !token_file.exists() {
                eprintln!(
                    "avertissement: {} absent, QR impossible sans --rotate",
                    token_file.display()
                );
            }
        }
    }
    if out.revoked {
        eprintln!("avertissement: client {client_id} revoque, etat preserve (fail-closed) ; --rotate pour re-emettre");
    }
    println!("registre clients (hash) : {}", cfg.clients_file.display());
    Ok(())
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cfg = match Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("config invalide: {e}");
            std::process::exit(2);
        }
    };
    if args.first().map(|s| s.as_str()) == Some("init-client") {
        let (Some(client_id), Some(kind)) = (args.get(1), args.get(2)) else {
            eprintln!("usage: eve-core init-client <client_id> <dashboard-pc|agent-vm|iphone> <scopes-csv> [--rotate]");
            std::process::exit(2);
        };
        let scopes = args.get(3).map(|s| s.as_str()).unwrap_or("");
        let rotate = match args.get(4).map(|s| s.as_str()) {
            None => false,
            Some("--rotate") => true,
            Some(other) => {
                eprintln!("option init-client inconnue: {other} (seul --rotate est accepte)");
                std::process::exit(2);
            }
        };
        if let Err(e) = init_client(&cfg, client_id, kind, scopes, rotate) {
            eprintln!("init-client échoué: {e}");
            std::process::exit(1);
        }
        return;
    }
    if args.first().map(|s| s.as_str()) == Some("agent") {
        // Adapter CLI mince (loopback authentifié, compatible status-agent.sh).
        match eve_core::cli::run_agent_cli(&args[1..]) {
            Ok(value) => println!("{}", serde_json::to_string_pretty(&value).unwrap()),
            Err(e) => {
                eprintln!("agent CLI échoué: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if args.first().map(|s| s.as_str()) == Some("run-client") {
        // Client 7.3 isole seulement (--isolated, loopback hors 2027) :
        // aucun cablage send-command prod, retour v5 apres usage.
        match eve_core::run_client::run_client_cli(&args[1..]) {
            Ok(outcome) => {
                print!("{}", outcome.output);
                std::process::exit(outcome.exit_code);
            }
            Err(e) => {
                eprintln!("run-client refuse: {e}");
                std::process::exit(2);
            }
        }
    }
    if args.first().map(|s| s.as_str()) == Some("bascule") {
        // Porte bascule 5.2/5.3 6.3 7.3 8.1/8.2 : check = manifeste JSON,
        // apply refuse (geste operationnel supervise, jamais un flag).
        let preuves = eve_core::bascule::preuves_from_flags(&args[1..]);
        println!(
            "{}",
            serde_json::to_string_pretty(&eve_core::bascule::manifest_json(&preuves)).unwrap()
        );
        if args.get(1).map(|s| s.as_str()) == Some("apply") {
            eprintln!("REFUS bascule apply : manifeste pret, geste operationnel supervise requis (verrou, observation, rollback rejoue). Prod v5 inchangee.");
            std::process::exit(2);
        }
        return;
    }
    if args.first().map(|s| s.as_str()) == Some("--help") {
        println!(
            "eve-core — étape 1 shadow + étape 2 registre/push (port {} configurable EVE_CORE_PORT)",
            cfg.port
        );
        println!("  eve-core                                  sert HTTP /api/v1 + WS /ws");
        println!("  eve-core init-client <id> <kind> <scopes> crée un jeton scopé (fichier ACL)");
        println!("  eve-core agent upsert|set-status|finish|spawn-brief ...  inscription processus agents (loopback)");
        println!("  eve-core agent command <agents.*> '<json>' | export-v5 | memory <id> | list");
        println!("Env: EVE_CORE_BIND (loopback/tailnet), EVE_CORE_DATA_DIR, EVE_CORE_ALLOW,");
        println!("     EVE_CORE_ORIGINS, EVE_CORE_TLS_CERT/KEY, EVE_CORE_V5_STATUS/CHAT/COMMANDS,");
        println!("     EVE_CORE_REGISTRY_SEED, EVE_CORE_V5_EXPORT_SHADOW, EVE_CORE_URL, EVE_CORE_TOKEN_FILE,");
        println!("     EVE_CORE_PLANS_SNAPSHOT, EVE_CORE_PLANS_FILES (; séparés)");
        return;
    }
    if let Err(e) = std::fs::create_dir_all(&cfg.data_dir) {
        eprintln!("data dir impossible: {e}");
        std::process::exit(1);
    }
    acl_restrict(&cfg.data_dir);
    let auth = match AuthStore::load(&cfg.clients_file) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    if auth.is_empty() {
        eprintln!("[eve-core] aucun client configuré : tout accès sera refusé (fail-closed). Voir init-client.");
    }
    let store = match JsonlStore::open(cfg.data_dir.clone()) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            eprintln!("store impossible: {e}");
            std::process::exit(1);
        }
    };
    let hub = Hub::new(store);
    let state = AppState::new(cfg.clone(), auth, hub);
    match state.refresh_shadow(false) {
        Ok(()) => eprintln!("[eve-core] snapshot v5-shadow lu (lecture seule)"),
        Err(e) => eprintln!("[eve-core] snapshot v5 indisponible: {e}"),
    }
    match start(state).await {
        Ok(addrs) => {
            for a in &addrs {
                eprintln!(
                    "[eve-core] ecoute {}:{} tls={} shadow=v5-lecture-seule registre=etape2",
                    a.ip(),
                    a.port(),
                    cfg.tls_mode()
                );
            }
        }
        Err(e) => {
            eprintln!("démarrage impossible: {e}");
            std::process::exit(1);
        }
    }
    let _ = tokio::signal::ctrl_c().await;
    eprintln!("[eve-core] arrêt propre (rollback shadow : v5 inchangée)");
}
