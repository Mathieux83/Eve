//! Binaire pont session utilisateur Eve Run shadow (étape 7).
//! Lancé dans la session interactive de Mathieux, arriere-plan sans fenetre visible
//! (lanceur `scripts/run-bridge-launch.ps1`), aucun réseau, aucun
//! schtasks. Arrêt propre : fichier `bridge.stop` dans la file shadow.
//!
//! Usage :
//!   eve-session-bridge [--dir <run-shadow>] [--once]
//! Env : EVE_RUN_BRIDGE_DIR, sinon EVE_CORE_DATA_DIR + `run-shadow`.
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help") {
        println!("eve-session-bridge — pont session utilisateur Eve Run shadow (étape 7)");
        println!("  --dir <run-shadow>  file shadow (défaut EVE_RUN_BRIDGE_DIR,");
        println!("                      sinon EVE_CORE_DATA_DIR/run-shadow)");
        println!("  --once              traiter les dispatchs présents puis sortir");
        return;
    }
    let once = args.iter().any(|a| a == "--once");
    let dir = args
        .windows(2)
        .find(|w| w[0] == "--dir")
        .map(|w| PathBuf::from(&w[1]))
        .or_else(|| std::env::var("EVE_RUN_BRIDGE_DIR").ok().map(PathBuf::from))
        .or_else(|| {
            std::env::var("EVE_CORE_DATA_DIR")
                .ok()
                .map(|d| PathBuf::from(d).join("run-shadow"))
        });
    let Some(dir) = dir else {
        eprintln!(
            "eve-session-bridge: --dir <run-shadow> ou EVE_RUN_BRIDGE_DIR requis (jamais la file prod v5)"
        );
        std::process::exit(2);
    };
    // Garde dure : jamais la file prod v5, sous aucun nom.
    let normalized = dir
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    if normalized.contains("users/public/eve-chat")
        || normalized.ends_with("/eve-chat")
        || normalized.contains("programdata/eve/data")
    {
        eprintln!(
            "eve-session-bridge: refus — {} ressemble à la file prod v5, file shadow dédiée requise",
            dir.display()
        );
        std::process::exit(2);
    }
    if let Err(e) = eve_core::session_bridge::run_bridge(&dir, once) {
        eprintln!("eve-session-bridge: {e}");
        std::process::exit(1);
    }
}
