use super::*;

/// Plafond de contenu (lecture tronquée au-delà, écriture refusée).
pub const MAX_CONTENT_BYTES: usize = 512 * 1024;

/// Lecture bornée d'un SKILL.md (frontmatter seulement).
pub const MAX_SKILL_BYTES: usize = 64 * 1024;

/// Plafond des noms affichés (skills, agent, modèle…), en caractères.
pub const MAX_NAME_CHARS: usize = 120;

/// Racines injectées : en production dérivées de la configuration
/// (`EVE_HOME_DIR`, `EVE_STATE_DIR`, `EVE_SKILLS_DIR`, `EVE_AGENT_NAME`),
/// en test pointées sur un répertoire temporaire.
#[derive(Debug, Clone)]
pub struct Roots {
    pub home: PathBuf,
    pub settings_path: PathBuf,
    pub skills_dir: PathBuf,
    pub journal_path: PathBuf,
    pub write_queue_dir: PathBuf,
    pub os_release_path: PathBuf,
    pub hostname_path: PathBuf,
    pub timezone_path: PathBuf,
    /// Nom affiché par défaut si `IDENTITY.md` n'en déclare pas.
    pub agent_name: String,
}

impl Roots {
    /// Racines de production : settings, journal et file d'écriture sous
    /// le répertoire d'état ; les 7 fichiers sous le home.
    pub fn new(home: PathBuf, state_dir: PathBuf, skills_dir: PathBuf, agent_name: String) -> Self {
        Self {
            settings_path: state_dir.join("eve-settings.json"),
            journal_path: state_dir.join("eve-file-writes.jsonl"),
            write_queue_dir: state_dir.join("write-queue"),
            skills_dir,
            os_release_path: PathBuf::from("/etc/os-release"),
            hostname_path: PathBuf::from("/proc/sys/kernel/hostname"),
            timezone_path: PathBuf::from("/etc/timezone"),
            agent_name,
            home,
        }
    }

    /// Racines aux défauts neutres relatifs à un home donné (tests) :
    /// mêmes défauts que `config::Config`.
    #[cfg(test)]
    pub fn from_home(home: PathBuf) -> Self {
        let state_dir = home.join(".local/state/eve");
        let skills_dir = home.join(".config/eve/skills");
        Self::new(home, state_dir, skills_dir, "agent".to_string())
    }

    pub fn config_path(&self, key: ConfigKey) -> PathBuf {
        self.home.join(key.file_name())
    }

    /// Home vide ou non absolu : refusé partout (écriture et génération),
    /// jamais de résolution relative au répertoire courant.
    pub fn validate(&self) -> Result<(), String> {
        if self.home.as_os_str().is_empty() || !self.home.is_absolute() {
            return Err("home invalide (vide ou non absolu)".to_string());
        }
        Ok(())
    }
}

/// Les 7 fichiers de configuration éditables (allowlist stricte).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigKey {
    Agents,
    Soul,
    Identity,
    User,
    Memory,
    Tools,
    Proactive,
}

impl ConfigKey {
    pub fn all() -> [Self; 7] {
        [
            Self::Agents,
            Self::Soul,
            Self::Identity,
            Self::User,
            Self::Memory,
            Self::Tools,
            Self::Proactive,
        ]
    }

    pub fn from_path_key(path_key: &str) -> Option<Self> {
        Self::all().into_iter().find(|k| k.path_key() == path_key)
    }

    pub fn path_key(&self) -> &'static str {
        match self {
            Self::Agents => "agents",
            Self::Soul => "soul",
            Self::Identity => "identity",
            Self::User => "user",
            Self::Memory => "memory",
            Self::Tools => "tools",
            Self::Proactive => "proactive",
        }
    }

    pub fn file_name(&self) -> &'static str {
        match self {
            Self::Agents => "AGENTS.md",
            Self::Soul => "SOUL.md",
            Self::Identity => "IDENTITY.md",
            Self::User => "USER.md",
            Self::Memory => "MEMORY.md",
            Self::Tools => "TOOLS.md",
            Self::Proactive => "PROACTIVE_PREFERENCES.md",
        }
    }

    pub fn display_path(&self) -> &'static str {
        match self {
            Self::Agents => "~/AGENTS.md",
            Self::Soul => "~/SOUL.md",
            Self::Identity => "~/IDENTITY.md",
            Self::User => "~/USER.md",
            Self::Memory => "~/MEMORY.md",
            Self::Tools => "~/TOOLS.md",
            Self::Proactive => "~/PROACTIVE_PREFERENCES.md",
        }
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// sha256 du contenu vide : base attendue pour créer un fichier absent.
pub fn empty_sha256() -> String {
    sha256_hex(b"")
}

/// Résultat d'une lecture streamée bornée : sha256 du flux complet
/// (calculé par chunks, jamais tout le fichier en RAM), tête bornée
/// à `max_head` octets, taille totale et drapeau de troncature.
#[derive(Debug, Clone)]
pub struct BoundedRead {
    pub sha256: String,
    pub head: Vec<u8>,
    pub total: u64,
    pub truncated: bool,
}

impl BoundedRead {
    pub fn empty() -> Self {
        Self {
            sha256: empty_sha256(),
            head: Vec::new(),
            total: 0,
            truncated: false,
        }
    }
}

pub fn read_bounded_file(path: &Path, max_head: usize) -> std::io::Result<BoundedRead> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut head: Vec<u8> = Vec::with_capacity(max_head.min(64 * 1024));
    let mut total: u64 = 0;
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
        if head.len() < max_head {
            let take = (max_head - head.len()).min(n);
            head.extend_from_slice(&buf[..take]);
        }
    }
    let mut sha256 = String::with_capacity(64);
    for byte in hasher.finalize() {
        sha256.push_str(&format!("{byte:02x}"));
    }
    Ok(BoundedRead {
        sha256,
        head,
        total,
        truncated: total > max_head as u64,
    })
}

/// Lecture texte bornée à `max_bytes` octets (take), perte UTF-8 tolérée.
pub fn read_bounded_string(path: &Path, max_bytes: u64) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(max_bytes).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Contenu affichable depuis une tête bornée (frontière UTF-8 respectée).
pub(super) fn bounded_content_string(head: &[u8]) -> String {
    let text = String::from_utf8_lossy(head).into_owned();
    let mut cut = text.len();
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    text[..cut].to_string()
}

/// Synchronise un répertoire (durabilité crash après création,
/// append ou suppression dans la file d'écriture).
pub fn sync_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::File::open(dir)?.sync_all()
}

pub(super) fn rfc3339_secs(ts: DateTime<Local>) -> String {
    // Horodatages RFC3339 à offset explicite, en heure VM (UTC, +00:00) :
    // l'app localise l'affichage, les noms de backup restent en heure VM.
    ts.to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

pub(super) fn mtime_rfc3339(path: &std::path::Path) -> Option<String> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let ts: DateTime<Local> = modified.into();
    Some(rfc3339_secs(ts))
}

pub(super) fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}
