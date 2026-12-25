use super::*;

/// Sondes d'outils fixes, dans l'ordre d'affichage.
pub const TOOL_NAMES: [&str; 12] = [
    "rustc",
    "cargo",
    "node",
    "python3",
    "git",
    "uv",
    "docker",
    "gh",
    "pandoc",
    "semgrep",
    "ffmpeg",
    "coderabbit",
];

pub(super) const TOOL_CACHE_TTL: Duration = Duration::from_secs(600);
pub(super) const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
pub(super) const PROBE_TIMEOUT_SEMGREP: Duration = Duration::from_secs(6);

/// Timeout d'une sonde `--version`. Exception semgrep (6 s) : son
/// démarrage Python dépasse régulièrement 2 s ; le cache de 10 min et
/// la sonde en tâche de fond amortissent ce coût (jamais sur la boucle WS).
pub fn probe_timeout(cmd: &str) -> Duration {
    if cmd == "semgrep" {
        PROBE_TIMEOUT_SEMGREP
    } else {
        PROBE_TIMEOUT
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolInfo {
    pub name: String,
    pub version: String,
}

/// Première ligne non vide d'une sortie `--version`.
pub fn first_version_line(output: &str) -> Option<String> {
    output
        .lines()
        .map(|l| l.trim())
        .find(|l| !l.is_empty())
        .map(|l| l.to_string())
}

pub fn probe_tools_with(probe: &dyn Fn(&str) -> Option<String>) -> Vec<ToolInfo> {
    TOOL_NAMES
        .iter()
        .filter_map(|name| {
            probe(name).map(|version| ToolInfo {
                name: name.to_string(),
                version,
            })
        })
        .collect()
}

/// PATH augmenté des sondes d'outils ; réutilisé par `eve_command`
/// (même liste que les sondes).
pub(crate) fn augmented_path() -> String {
    let home = crate::config::Config::from_env().home_dir;
    let mut parts: Vec<String> = Vec::new();
    if !home.as_os_str().is_empty() {
        let home = home.display();
        parts.extend([format!("{home}/.local/bin"), format!("{home}/.cargo/bin")]);
    }
    if let Ok(inherited) = std::env::var("PATH") {
        if !inherited.is_empty() {
            parts.push(inherited);
        }
    }
    parts.join(":")
}

/// Sonde de production : `<cmd> --version`, timeout par outil
/// (voir [`probe_timeout`]), PATH augmenté.
/// Absent ou muet → `None` (omis de l'inventaire).
pub fn probe_tool_production(cmd: &str) -> Option<String> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(cmd)
        .arg("--version")
        .env("PATH", augmented_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + probe_timeout(cmd);
    loop {
        match child.try_wait() {
            Ok(Some(_status)) => {
                let output = child.wait_with_output().ok()?;
                let stdout = String::from_utf8_lossy(&output.stdout);
                if let Some(line) = first_version_line(&stdout) {
                    return Some(line);
                }
                let stderr = String::from_utf8_lossy(&output.stderr);
                return first_version_line(&stderr);
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    }
}

pub struct ToolCache {
    pub(super) fetched_at: Option<Instant>,
    pub(super) tools: Vec<ToolInfo>,
}

impl ToolCache {
    pub fn new() -> Self {
        Self {
            fetched_at: None,
            tools: Vec::new(),
        }
    }

    pub fn fresh(&self) -> Option<Vec<ToolInfo>> {
        match self.fetched_at {
            Some(at) if at.elapsed() < TOOL_CACHE_TTL => Some(self.tools.clone()),
            _ => None,
        }
    }

    pub fn store(&mut self, tools: Vec<ToolInfo>) {
        self.fetched_at = Some(Instant::now());
        self.tools = tools;
    }

    pub fn get_or_probe(&mut self, probe: &dyn Fn(&str) -> Option<String>) -> Vec<ToolInfo> {
        if let Some(tools) = self.fresh() {
            return tools;
        }
        let tools = probe_tools_with(probe);
        // Une liste vide (échec de sonde probable) n'est jamais cachée
        // 10 min : l'appel suivant re-sonde.
        if !tools.is_empty() {
            self.store(tools.clone());
        }
        tools
    }
}

/// Sondes de production en parallèle (un thread par outil) : le pire
/// cas tombe de ~28 s séquentiel au timeout le plus long (semgrep 6 s).
/// Ordre d'affichage préservé. À n'appeler qu'en tâche de fond.
pub fn probe_tools_production() -> Vec<ToolInfo> {
    let versions: Vec<Option<String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = TOOL_NAMES
            .iter()
            .map(|name| scope.spawn(move || probe_tool_production(name)))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_default())
            .collect()
    });
    TOOL_NAMES
        .iter()
        .zip(versions)
        .filter_map(|(name, version)| {
            version.map(|version| ToolInfo {
                name: name.to_string(),
                version,
            })
        })
        .collect()
}

pub(super) struct SharedToolState {
    pub(super) tools: Vec<ToolInfo>,
    pub(super) fetched_at: Option<Instant>,
    pub(super) refreshing: bool,
}

/// Cache d'outils partagé, rafraîchi en tâche de fond : la boucle WS
/// sert toujours le dernier résultat connu immédiatement (jamais
/// d'attente de sonde), un thread de fond rafraîchit si périmé.
/// Échec de sonde (panique, liste vide) : rien n'est caché, le tick
/// suivant réessaie.
#[derive(Clone)]
pub struct SharedToolCache {
    pub(super) inner: Arc<Mutex<SharedToolState>>,
}

impl SharedToolCache {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(SharedToolState {
                tools: Vec::new(),
                fetched_at: None,
                refreshing: false,
            })),
        }
    }

    /// Dernier résultat connu, sans jamais bloquer sur une sonde.
    pub fn snapshot(&self) -> Vec<ToolInfo> {
        self.inner.lock().unwrap().tools.clone()
    }

    /// Sert le snapshot immédiatement ; si périmé et aucun rafraîchissement
    /// en cours, lance `probe` dans un thread de fond.
    pub fn snapshot_or_refresh<F>(&self, probe: F) -> Vec<ToolInfo>
    where
        F: FnOnce() -> Vec<ToolInfo> + Send + 'static,
    {
        {
            let mut state = self.inner.lock().unwrap();
            let fresh = state
                .fetched_at
                .is_some_and(|at| at.elapsed() < TOOL_CACHE_TTL);
            if fresh || state.refreshing {
                drop(state);
                return self.snapshot();
            }
            state.refreshing = true;
        }
        let snapshot = self.snapshot();
        let inner = Arc::clone(&self.inner);
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(probe));
            let mut state = inner.lock().unwrap();
            state.refreshing = false;
            match result {
                Ok(tools) if !tools.is_empty() => {
                    state.tools = tools;
                    state.fetched_at = Some(Instant::now());
                }
                // Échec ou liste vide : on garde l'ancien snapshot et
                // fetched_at inchangé → réessai au tick suivant.
                _ => {}
            }
        });
        snapshot
    }
}
