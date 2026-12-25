//! Monitoring VM (point 3.2, étape 3) : collecteur Linux pur (/proc, /sys,
//! statvfs) + dernier snapshot côté Core avec stale/offline honnêtes.
//!
//! RAM segmentée (règle Mathieux : % des 8 Go physiques, segmentée) :
//! - source balloon : ligne `Balloon:` de /proc/meminfo (virtio-balloon),
//!   même logique que eve-bridge/src/system.rs (non modifié) :
//!   total_effective = MemTotal − Balloon, used_effective =
//!   total_effective − MemAvailable.
//! - Mesuré sur la VM Eve (24/12/2026) : MemTotal = 8 189 768 kB inclut
//!   déjà les pages balloon (Balloon ≈ 6,2 M kB). Le dénominateur physique
//!   8 Go est donc MemTotal, PAS MemTotal + Balloon (qui double-compterait
//!   le balloon et donnerait ~15 Go). Écart documenté vs le contrat
//!   coordinateur initial, prouvé par /proc/meminfo + free.
//! - segments : working = used_effective, available = MemAvailable,
//!   balloon = Balloon ; somme = MemTotal, segments_pct somme 100.
//! - envelope secondaire étiquetée : enveloppe effective
//!   total = MemTotal − Balloon, used = working, available = MemAvailable.
//!   mem_total_bytes est aussi exposé pour lever toute ambiguïté.
use crate::auth::Principal;
use crate::protocol::ApiError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Au-delà de 10 s sans publish, le snapshot est stale/offline (honnête).
pub const STALE_AFTER: Duration = Duration::from_secs(10);
pub const CHANNEL: &str = "monitor";
pub const PUBLISH_TYPE: &str = "monitor.vm_publish";
pub const SNAPSHOT_TYPE: &str = "monitor.vm_snapshot";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VmSnapshot {
    pub collected_at: String,
    pub source: String,
    pub cpu: CpuSnapshot,
    pub memory: MemorySnapshot,
    pub psi: PsiSnapshot,
    pub swap: SwapSnapshot,
    #[serde(default)]
    pub disks: Vec<DiskSnapshot>,
    #[serde(default)]
    pub uptime_s: Option<u64>,
    pub gpu: GpuSnapshot,
    /// Versions d'outils mesurées sur la VM par l'agent (point 3.2) :
    /// publiées dans le snapshot, jamais inventées ; vide si non mesuré.
    #[serde(default)]
    pub tools: Vec<ToolVersion>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolVersion {
    pub name: String,
    pub version: String,
}

/// Outils mesurés par l'agent VM : (libellé, binaire, argument version).
pub const MEASURED_TOOLS: &[(&str, &str, &str)] = &[
    ("Node.js", "node", "--version"),
    ("npm", "npm", "--version"),
    ("Rust", "rustc", "--version"),
    ("Cargo", "cargo", "--version"),
    ("Git", "git", "--version"),
    ("Python", "python3", "--version"),
    ("uv", "uv", "--version"),
    ("Docker", "docker", "--version"),
];

/// Première ligne d'une sortie `--version`, bornée ; None si vide.
pub fn parse_tool_version(output: &str) -> Option<String> {
    let line = output.lines().next()?.trim();
    if line.is_empty() {
        return None;
    }
    Some(line.chars().take(80).collect())
}

/// Mesure réelle : exécute chaque outil, ne garde que les succès.
/// Un outil absent ou en échec est omis, jamais remplacé par un fictif.
pub fn measure_tools() -> Vec<ToolVersion> {
    MEASURED_TOOLS
        .iter()
        .filter_map(|(label, bin, arg)| {
            // PATH de l'agent (watchdog) sans ~/.cargo/bin ni ~/.local/bin :
            // repli explicite sur ces dossiers, sinon rustc/cargo/uv
            // seraient omis alors qu'ils sont installés et mesurables.
            let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
            let candidates = [
                Some(std::path::PathBuf::from(bin)),
                home.as_ref().map(|h| h.join(".cargo/bin").join(bin)),
                home.as_ref().map(|h| h.join(".local/bin").join(bin)),
            ];
            let out = candidates
                .into_iter()
                .flatten()
                .find_map(|path| std::process::Command::new(path).arg(arg).output().ok())?;
            if !out.status.success() {
                return None;
            }
            let version = parse_tool_version(&String::from_utf8_lossy(&out.stdout))
                .or_else(|| parse_tool_version(&String::from_utf8_lossy(&out.stderr)))?;
            Some(ToolVersion {
                name: (*label).to_string(),
                version,
            })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CpuSnapshot {
    /// None au premier échantillon (pas de delta) : jamais un 0 inventé.
    pub percent: Option<f64>,
    pub logical_cores: usize,
    pub load1: Option<f64>,
    pub load5: Option<f64>,
    pub load15: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemorySnapshot {
    pub physical_total_bytes: u64,
    pub mem_total_bytes: u64,
    pub working_bytes: u64,
    pub available_bytes: u64,
    pub balloon_host_bytes: u64,
    pub balloon_source: String,
    pub segments_pct: SegmentsPct,
    pub envelope: EnvelopeSnapshot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SegmentsPct {
    pub working: f64,
    pub available: f64,
    pub balloon: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EnvelopeSnapshot {
    pub label: String,
    pub total_bytes: u64,
    pub mem_total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub used_pct: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PsiSnapshot {
    pub memory_some_avg10: Option<f64>,
    pub cpu_some_avg10: Option<f64>,
    pub io_some_avg10: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SwapSnapshot {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub used_pct: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiskSnapshot {
    pub mount: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
    pub used_pct: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuSnapshot {
    pub present: bool,
    pub label: String,
}

impl GpuSnapshot {
    pub fn absent() -> Self {
        Self {
            present: false,
            label: "GPU absent".into(),
        }
    }
}

// ---------------------------------------------------------------- parsers purs

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuTimes {
    pub total: u64,
    pub idle_all: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MemInfo {
    pub mem_total_kb: u64,
    pub mem_available_kb: u64,
    pub balloon_kb: Option<u64>,
    pub swap_total_kb: u64,
    pub swap_free_kb: u64,
}

fn meminfo_value(text: &str, key: &str) -> Option<u64> {
    for line in text.lines() {
        let Some(rest) = line.strip_prefix(key) else {
            continue;
        };
        let Some(rest) = rest.strip_prefix(':') else {
            continue;
        };
        if let Some(num) = rest.split_whitespace().next() {
            if let Ok(v) = num.parse() {
                return Some(v);
            }
        }
    }
    None
}

pub fn parse_meminfo(text: &str) -> Option<MemInfo> {
    Some(MemInfo {
        mem_total_kb: meminfo_value(text, "MemTotal")?,
        mem_available_kb: meminfo_value(text, "MemAvailable")?,
        balloon_kb: meminfo_value(text, "Balloon"),
        swap_total_kb: meminfo_value(text, "SwapTotal").unwrap_or(0),
        swap_free_kb: meminfo_value(text, "SwapFree").unwrap_or(0),
    })
}

/// (global, nombre de cœurs logiques) depuis /proc/stat. guest/guest_nice
/// exclus du total (inclus dans user/nice, proc(5)) comme eve-bridge.
pub fn parse_proc_stat(text: &str) -> Option<(CpuTimes, usize)> {
    let mut global = None;
    let mut cores = 0usize;
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 6 {
            continue;
        }
        if parts[0] == "cpu" {
            let mut total = 0u64;
            let mut idle = 0u64;
            let mut iowait = 0u64;
            for (i, p) in parts.iter().skip(1).enumerate() {
                let v: u64 = p.parse().ok()?;
                if i < 8 {
                    total = total.saturating_add(v);
                }
                if i == 3 {
                    idle = v;
                }
                if i == 4 {
                    iowait = v;
                }
            }
            global = Some(CpuTimes {
                total,
                idle_all: idle.saturating_add(iowait),
            });
        } else if parts[0].len() > 3
            && parts[0].starts_with("cpu")
            && parts[0][3..].chars().all(|c| c.is_ascii_digit())
        {
            cores += 1;
        }
    }
    Some((global?, cores))
}

pub fn cpu_percent(prev: Option<CpuTimes>, cur: CpuTimes) -> Option<f64> {
    let prev = prev?;
    let dtotal = cur.total.checked_sub(prev.total)?;
    if dtotal == 0 {
        return None;
    }
    let didle = cur.idle_all.checked_sub(prev.idle_all)?;
    let dbusy = dtotal.saturating_sub(didle);
    Some((dbusy as f64 / dtotal as f64 * 100.0).clamp(0.0, 100.0))
}

pub fn parse_loadavg(text: &str) -> Option<(f64, f64, f64)> {
    let mut it = text.split_whitespace();
    Some((
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
    ))
}

/// PSI `some avg10=` d'un fichier /proc/pressure/{memory,cpu,io}.
pub fn parse_pressure_some_avg10(text: &str) -> Option<f64> {
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        if parts.next() != Some("some") {
            continue;
        }
        for p in parts {
            if let Some(v) = p.strip_prefix("avg10=") {
                return v.parse().ok();
            }
        }
    }
    None
}

pub fn parse_uptime_s(text: &str) -> Option<u64> {
    let secs: f64 = text.split_whitespace().next()?.parse().ok()?;
    if secs < 0.0 {
        return None;
    }
    Some(secs.floor() as u64)
}

/// Points de montage réels depuis /proc/mounts (types pseudo-fs exclus).
pub fn parse_mounts(text: &str) -> Vec<String> {
    const PSEUDO: &[&str] = &[
        "proc",
        "sysfs",
        "devpts",
        "mqueue",
        "cgroup",
        "cgroup2",
        "pstore",
        "bpf",
        "tracefs",
        "debugfs",
        "securityfs",
        "fusectl",
        "configfs",
        "ramfs",
        "autofs",
        "binfmt_misc",
        "hugetlbfs",
        "devtmpfs",
        "tmpfs",
        "nsfs",
    ];
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 3 || PSEUDO.contains(&parts[2]) {
            continue;
        }
        // /proc/mounts échappe les espaces en \040.
        let mount = parts[1].replace("\\040", " ");
        if !out.contains(&mount) {
            out.push(mount);
        }
    }
    out
}

fn pct(part: u64, total: u64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    part as f64 / total as f64 * 100.0
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// RAM segmentée depuis meminfo (voir en-tête du module pour la preuve).
pub fn memory_from_meminfo(mem: &MemInfo) -> MemorySnapshot {
    let kb = |v: u64| v.saturating_mul(1024);
    let physical = kb(mem.mem_total_kb);
    // Balloon borné : jamais plus que MemTotal − MemAvailable, sinon les
    // segments ne sommeraient plus au physique.
    let balloon_kb = mem
        .balloon_kb
        .unwrap_or(0)
        .min(mem.mem_total_kb.saturating_sub(mem.mem_available_kb));
    let available = kb(mem.mem_available_kb.min(mem.mem_total_kb));
    let balloon = kb(balloon_kb);
    let working = physical.saturating_sub(available).saturating_sub(balloon);
    let envelope_total = physical.saturating_sub(balloon);
    MemorySnapshot {
        physical_total_bytes: physical,
        mem_total_bytes: physical,
        working_bytes: working,
        available_bytes: available,
        balloon_host_bytes: balloon,
        balloon_source: if mem.balloon_kb.is_some() {
            "/proc/meminfo Balloon".into()
        } else {
            "absent de /proc/meminfo (0)".into()
        },
        segments_pct: SegmentsPct {
            working: round2(pct(working, physical)),
            available: round2(pct(available, physical)),
            balloon: round2(pct(balloon, physical)),
        },
        envelope: EnvelopeSnapshot {
            label: "enveloppe_effective_secondaire".into(),
            total_bytes: envelope_total,
            mem_total_bytes: physical,
            used_bytes: working,
            available_bytes: available,
            used_pct: if envelope_total == 0 {
                None
            } else {
                Some(round2(pct(working, envelope_total)))
            },
        },
    }
}

/// Textes bruts collectés (fixtures en test, /proc en réel).
#[derive(Debug, Default, Clone)]
pub struct RawTexts {
    pub stat: Option<String>,
    pub meminfo: Option<String>,
    pub loadavg: Option<String>,
    pub pressure_memory: Option<String>,
    pub pressure_cpu: Option<String>,
    pub pressure_io: Option<String>,
    pub uptime: Option<String>,
}

/// Assemble un snapshot depuis des textes purs. Retourne aussi les temps CPU
/// courants pour le delta du prochain échantillon. None si meminfo illisible
/// (pas de snapshot inventé).
pub fn snapshot_from_texts(
    collected_at: String,
    prev_cpu: Option<CpuTimes>,
    raw: &RawTexts,
    disks: Vec<DiskSnapshot>,
    gpu: GpuSnapshot,
) -> Option<(VmSnapshot, Option<CpuTimes>)> {
    let mem = parse_meminfo(raw.meminfo.as_deref()?)?;
    let (cur_cpu, cores) = raw
        .stat
        .as_deref()
        .and_then(parse_proc_stat)
        .map(|(t, c)| (Some(t), c))
        .unwrap_or((None, 0));
    let percent = cur_cpu.and_then(|cur| cpu_percent(prev_cpu, cur));
    let (load1, load5, load15) = raw
        .loadavg
        .as_deref()
        .and_then(parse_loadavg)
        .map(|(a, b, c)| (Some(a), Some(b), Some(c)))
        .unwrap_or((None, None, None));
    let swap_total = mem.swap_total_kb.saturating_mul(1024);
    let swap_used = mem
        .swap_total_kb
        .saturating_sub(mem.swap_free_kb)
        .saturating_mul(1024);
    let snap = VmSnapshot {
        collected_at,
        source: "vm".into(),
        cpu: CpuSnapshot {
            percent: percent.map(round2),
            logical_cores: cores,
            load1,
            load5,
            load15,
        },
        memory: memory_from_meminfo(&mem),
        psi: PsiSnapshot {
            memory_some_avg10: raw
                .pressure_memory
                .as_deref()
                .and_then(parse_pressure_some_avg10),
            cpu_some_avg10: raw
                .pressure_cpu
                .as_deref()
                .and_then(parse_pressure_some_avg10),
            io_some_avg10: raw
                .pressure_io
                .as_deref()
                .and_then(parse_pressure_some_avg10),
        },
        swap: SwapSnapshot {
            total_bytes: swap_total,
            used_bytes: swap_used,
            used_pct: if swap_total == 0 {
                None
            } else {
                Some(round2(pct(swap_used, swap_total)))
            },
        },
        disks,
        uptime_s: raw.uptime.as_deref().and_then(parse_uptime_s),
        gpu,
        tools: Vec::new(),
    };
    Some((snap, cur_cpu))
}

// ---------------------------------------------------------------- collecteur IO

/// Collecteur Linux : lit sous `root` (`/` en réel, fixture en test).
/// Une lecture ratée = champ None/absent, jamais un crash.
pub struct VmCollector {
    root: PathBuf,
    prev_cpu: Option<CpuTimes>,
    /// Cache versions d'outils : mesurées au plus toutes les 10 min,
    /// le publish snapshot reste à 2-5 s sans spawn par cycle.
    tools_cache: Vec<ToolVersion>,
    tools_measured_at: Option<Instant>,
}

impl Default for VmCollector {
    fn default() -> Self {
        Self::new(Path::new("/"))
    }
}

impl VmCollector {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            prev_cpu: None,
            tools_cache: Vec::new(),
            tools_measured_at: None,
        }
    }

    fn read(&self, rel: &str) -> Option<String> {
        std::fs::read_to_string(self.root.join(rel)).ok()
    }

    pub fn collect(&mut self) -> Option<VmSnapshot> {
        let raw = RawTexts {
            stat: self.read("proc/stat"),
            meminfo: self.read("proc/meminfo"),
            loadavg: self.read("proc/loadavg"),
            pressure_memory: self.read("proc/pressure/memory"),
            pressure_cpu: self.read("proc/pressure/cpu"),
            pressure_io: self.read("proc/pressure/io"),
            uptime: self.read("proc/uptime"),
        };
        let disks = self.collect_disks();
        let gpu = self.detect_gpu();
        let (mut snap, cur) =
            snapshot_from_texts(crate::protocol::now_iso(), self.prev_cpu, &raw, disks, gpu)?;
        self.prev_cpu = cur;
        // Versions d'outils : mesure réelle seulement sur la racine VM
        // (pas en fixture), cache 10 min.
        if self.root == Path::new("/") {
            let stale = self
                .tools_measured_at
                .map(|t| t.elapsed() > Duration::from_secs(600))
                .unwrap_or(true);
            if stale {
                self.tools_cache = measure_tools();
                self.tools_measured_at = Some(Instant::now());
            }
            snap.tools = self.tools_cache.clone();
        }
        Some(snap)
    }

    fn collect_disks(&self) -> Vec<DiskSnapshot> {
        let Some(mounts) = self.read("proc/mounts") else {
            return Vec::new();
        };
        // En fixture (root != /), les chemins de montage sont ceux de la
        // machine de test : on ne statvfs que la racine réelle.
        if self.root != Path::new("/") {
            return Vec::new();
        }
        let mut out: Vec<DiskSnapshot> = Vec::new();
        for mount in parse_mounts(&mounts) {
            // Bind-mounts de fichiers (/etc/hosts…) : pas des disques.
            if !Path::new(&mount).is_dir() {
                continue;
            }
            if let Some(d) = disk_snapshot(&mount) {
                // Dédup bind-mounts même fs : chemin le plus court gagne
                // (/home/<utilisateur> plutôt que /run/<vm>/resume).
                match out
                    .iter_mut()
                    .find(|e| e.total_bytes == d.total_bytes && e.used_bytes == d.used_bytes)
                {
                    Some(existing) => {
                        if d.mount.len() < existing.mount.len() {
                            *existing = d;
                        }
                    }
                    None => out.push(d),
                }
            }
        }
        out.sort_by(|a, b| a.mount.cmp(&b.mount));
        out
    }

    /// GPU honnête : /dev/nvidia* présent => détecté (métriques plus tard),
    /// sinon « GPU absent ». nvidia-smi seul sans device ne suffit pas.
    fn detect_gpu(&self) -> GpuSnapshot {
        let dev = self.root.join("dev");
        let present = std::fs::read_dir(&dev)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .any(|e| e.file_name().to_string_lossy().starts_with("nvidia"))
            })
            .unwrap_or(false);
        if present {
            GpuSnapshot {
                present: true,
                label: "GPU détecté (métriques non collectées)".into(),
            }
        } else {
            GpuSnapshot::absent()
        }
    }
}

#[cfg(unix)]
fn disk_snapshot(mount: &str) -> Option<DiskSnapshot> {
    use std::ffi::CString;
    let cpath = CString::new(mount).ok()?;
    // SAFETY: statvfs sur un chemin NUL-terminé valide, struct zéro-init.
    let mut vfs: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(cpath.as_ptr(), &mut vfs) } != 0 {
        return None;
    }
    let frsize = vfs.f_frsize as u64;
    if frsize == 0 {
        return None;
    }
    let total = (vfs.f_blocks as u64).saturating_mul(frsize);
    if total == 0 {
        return None;
    }
    // used = total − f_bfree (réservés root comptent utilisés, comme df) ;
    // free = f_bavail (disponible non-root). Même convention qu'eve-bridge.
    let used = total.saturating_sub((vfs.f_bfree as u64).saturating_mul(frsize));
    let free = (vfs.f_bavail as u64).saturating_mul(frsize);
    Some(DiskSnapshot {
        mount: mount.to_string(),
        total_bytes: total,
        used_bytes: used,
        free_bytes: free,
        used_pct: Some(round2(pct(used, total))),
    })
}

#[cfg(not(unix))]
fn disk_snapshot(_mount: &str) -> Option<DiskSnapshot> {
    None
}

// ---------------------------------------------------------------- côté Core

struct Stored {
    snapshot: VmSnapshot,
    received_at: Instant,
    received_at_iso: String,
}

/// Dernier snapshot VM côté Core. stale/age/offline calculés à la lecture
/// depuis l'instant de réception Core (pas l'horloge de la VM).
#[derive(Default)]
pub struct VmMonitor {
    last: Mutex<Option<Stored>>,
}

impl VmMonitor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Porte d'écriture : scope monitor:write ET kind agent-vm uniquement.
    /// iPhone (monitor:read) et tout autre kind = 403 forbidden_scope.
    /// Sans TLS, écriture distante refusée comme agents (loopback seul).
    pub fn publish(
        &self,
        principal: &Principal,
        peer: SocketAddr,
        tls_active: bool,
        payload: &Value,
    ) -> Result<Value, ApiError> {
        principal.require("monitor:write")?;
        if principal.kind != "agent-vm" {
            return Err(
                ApiError::forbidden_scope("monitor:write").with_details(json!({
                    "reason": "agent_vm_only", "client_kind": principal.kind
                })),
            );
        }
        if !tls_active && !peer.ip().is_loopback() {
            return Err(
                ApiError::forbidden_scope("monitor:write").with_details(json!({
                    "reason": "write_loopback_only_tls_pending", "peer": peer.ip().to_string()
                })),
            );
        }
        let snapshot: VmSnapshot = serde_json::from_value(payload.clone()).map_err(|e| {
            ApiError::new("validation_failed", "Snapshot VM illisible")
                .with_details(json!({ "cause": e.to_string() }))
        })?;
        validate_snapshot(&snapshot)?;
        let stored = Stored {
            snapshot,
            received_at: Instant::now(),
            received_at_iso: crate::protocol::now_iso(),
        };
        let view = view_of(Some(&stored), Instant::now());
        *self.last.lock().unwrap() = Some(stored);
        Ok(view)
    }

    pub fn view(&self) -> Value {
        self.view_at(Instant::now())
    }

    pub fn view_at(&self, now: Instant) -> Value {
        let last = self.last.lock().unwrap();
        view_of(last.as_ref(), now)
    }
}

fn validate_snapshot(s: &VmSnapshot) -> Result<(), ApiError> {
    let bad = |msg: &str| ApiError::new("validation_failed", msg);
    if s.source != "vm" {
        return Err(bad("source doit valoir \"vm\""));
    }
    if s.collected_at.is_empty() {
        return Err(bad("collected_at requis"));
    }
    let m = &s.memory;
    if m.physical_total_bytes == 0 {
        return Err(bad("physical_total_bytes doit être > 0"));
    }
    let seg_sum = m.segments_pct.working + m.segments_pct.available + m.segments_pct.balloon;
    if !(99.0..=101.0).contains(&seg_sum) {
        return Err(bad("segments_pct doit sommer à 100 (±1)"));
    }
    if s.tools.len() > 32
        || s.tools
            .iter()
            .any(|t| t.name.is_empty() || t.name.len() > 64 || t.version.len() > 128)
    {
        return Err(bad("tools hors bornes (max 32, nom/version bornés)"));
    }
    for (name, v) in [
        ("cpu.percent", s.cpu.percent),
        ("swap.used_pct", s.swap.used_pct),
        ("envelope.used_pct", m.envelope.used_pct),
    ] {
        if let Some(v) = v {
            if !(0.0..=100.0).contains(&v) {
                return Err(bad(&format!("{name} hors 0..100")));
            }
        }
    }
    Ok(())
}

fn view_of(stored: Option<&Stored>, now: Instant) -> Value {
    match stored {
        None => json!({
            "source": "vm",
            "collected_at": Value::Null,
            "snapshot": Value::Null,
            "received_at": Value::Null,
            "age_s": Value::Null,
            "stale": true,
            "offline": true,
            "stale_after_s": STALE_AFTER.as_secs(),
            "coalesce_key": "monitor-vm",
        }),
        Some(st) => {
            let age = now.saturating_duration_since(st.received_at);
            let stale = age > STALE_AFTER;
            let mut view = serde_json::to_value(&st.snapshot).unwrap_or(Value::Null);
            if let Some(obj) = view.as_object_mut() {
                obj.insert("received_at".into(), json!(st.received_at_iso));
                obj.insert("age_s".into(), json!(round2(age.as_secs_f64())));
                obj.insert("stale".into(), json!(stale));
                obj.insert("offline".into(), json!(stale));
                obj.insert("stale_after_s".into(), json!(STALE_AFTER.as_secs()));
                obj.insert("coalesce_key".into(), json!("monitor-vm"));
            }
            view
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEMINFO: &str = include_str!("../tests/fixtures/monitor_vm/meminfo");
    const STAT: &str = include_str!("../tests/fixtures/monitor_vm/stat");
    const STAT2: &str = include_str!("../tests/fixtures/monitor_vm/stat2");

    fn principal(kind: &str, scopes: &[&str]) -> Principal {
        Principal {
            client_id: "test".into(),
            kind: kind.into(),
            scopes: scopes.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn payload() -> Value {
        let raw = RawTexts {
            stat: Some(STAT2.into()),
            meminfo: Some(MEMINFO.into()),
            loadavg: Some(include_str!("../tests/fixtures/monitor_vm/loadavg").into()),
            pressure_memory: Some(
                include_str!("../tests/fixtures/monitor_vm/pressure_memory").into(),
            ),
            pressure_cpu: Some(include_str!("../tests/fixtures/monitor_vm/pressure_cpu").into()),
            pressure_io: Some(include_str!("../tests/fixtures/monitor_vm/pressure_io").into()),
            uptime: Some(include_str!("../tests/fixtures/monitor_vm/uptime").into()),
        };
        let prev = parse_proc_stat(STAT).map(|(t, _)| t);
        let (snap, _) = snapshot_from_texts(
            "2026-12-24T23:20:00.000+01:00".into(),
            prev,
            &raw,
            vec![],
            GpuSnapshot::absent(),
        )
        .unwrap();
        serde_json::to_value(snap).unwrap()
    }

    #[test]
    fn outils_versions_mesurees_parse_et_roundtrip() {
        assert_eq!(
            parse_tool_version("v24.11.1\n").as_deref(),
            Some("v24.11.1")
        );
        assert_eq!(
            parse_tool_version("git version 2.55.0\n").as_deref(),
            Some("git version 2.55.0")
        );
        assert_eq!(parse_tool_version("  \n"), None);
        let mut v = payload();
        v["tools"] = json!([{"name": "Node.js", "version": "v24.11.1"}]);
        let snap: VmSnapshot = serde_json::from_value(v).unwrap();
        assert_eq!(snap.tools.len(), 1);
        assert_eq!(snap.tools[0].name, "Node.js");
        // Snapshot hérité sans tools : défaut vide, jamais inventé.
        let legacy: VmSnapshot = serde_json::from_value(payload()).unwrap();
        assert!(legacy.tools.is_empty());
    }

    #[test]
    fn ram_segmentee_physique_8go_somme_100() {
        let mem = parse_meminfo(MEMINFO).unwrap();
        assert_eq!(mem.mem_total_kb, 8_189_768);
        assert_eq!(mem.balloon_kb, Some(6_304_952));
        let m = memory_from_meminfo(&mem);
        // Physique = MemTotal (balloon déjà dedans), pas MemTotal+Balloon.
        assert_eq!(m.physical_total_bytes, 8_189_768 * 1024);
        assert_eq!(m.balloon_host_bytes, 6_304_952 * 1024);
        assert_eq!(m.available_bytes, 234_644 * 1024);
        assert_eq!(m.working_bytes, (8_189_768 - 6_304_952 - 234_644) * 1024);
        assert_eq!(
            m.working_bytes + m.available_bytes + m.balloon_host_bytes,
            m.physical_total_bytes
        );
        let sum = m.segments_pct.working + m.segments_pct.available + m.segments_pct.balloon;
        assert!((sum - 100.0).abs() < 0.05, "somme segments={sum}");
        assert!((m.segments_pct.balloon - 76.99).abs() < 0.05);
        // Enveloppe effective secondaire = MemTotal − Balloon.
        assert_eq!(m.envelope.total_bytes, (8_189_768 - 6_304_952) * 1024);
        assert_eq!(m.envelope.used_bytes, m.working_bytes);
        assert!((m.envelope.used_pct.unwrap() - 87.55).abs() < 0.1);
        assert_eq!(m.balloon_source, "/proc/meminfo Balloon");
    }

    #[test]
    fn ram_sans_balloon() {
        let txt = "MemTotal:        8000000 kB\nMemAvailable:    4000000 kB\nSwapTotal:             0 kB\nSwapFree:              0 kB\n";
        let m = memory_from_meminfo(&parse_meminfo(txt).unwrap());
        assert_eq!(m.balloon_host_bytes, 0);
        assert_eq!(m.segments_pct.balloon, 0.0);
        assert_eq!(m.segments_pct.working, 50.0);
        assert_eq!(m.envelope.total_bytes, m.physical_total_bytes);
    }

    #[test]
    fn cpu_delta_psi_load_uptime_fixtures() {
        let p = payload();
        // STAT->STAT2 : dtotal=300, didle=100, busy=200 => 66.67 %
        assert!((p["cpu"]["percent"].as_f64().unwrap() - 66.67).abs() < 0.01);
        assert_eq!(p["cpu"]["logical_cores"], 2);
        assert_eq!(p["cpu"]["load1"], 0.42);
        assert_eq!(p["psi"]["memory_some_avg10"], 1.25);
        assert_eq!(p["psi"]["cpu_some_avg10"], 2.5);
        assert_eq!(p["psi"]["io_some_avg10"], 4.44);
        assert_eq!(p["uptime_s"], 4636);
        assert_eq!(p["gpu"]["present"], false);
        assert_eq!(p["gpu"]["label"], "GPU absent");
        assert_eq!(p["source"], "vm");
        // Premier échantillon : percent null honnête.
        let raw = RawTexts {
            stat: Some(STAT.into()),
            meminfo: Some(MEMINFO.into()),
            ..Default::default()
        };
        let (snap, _) =
            snapshot_from_texts("t".into(), None, &raw, vec![], GpuSnapshot::absent()).unwrap();
        assert_eq!(snap.cpu.percent, None);
        assert_eq!(snap.psi.memory_some_avg10, None);
    }

    #[test]
    fn mounts_reels_seulement() {
        let mounts = parse_mounts(include_str!("../tests/fixtures/monitor_vm/mounts"));
        assert_eq!(mounts, vec!["/".to_string(), "/mnt/donnees".to_string()]);
    }

    #[test]
    fn publish_gate_kind_scope_tls() {
        let mon = VmMonitor::new();
        let loopback: SocketAddr = "127.0.0.1:1234".parse().unwrap();
        let remote: SocketAddr = std::net::SocketAddr::from(([100, 100, 1, 1], 1234));
        // iPhone read-only : 403 même avec un payload valide.
        let e = mon
            .publish(
                &principal("iphone", &["monitor:read"]),
                loopback,
                true,
                &payload(),
            )
            .unwrap_err();
        assert_eq!(e.http_status(), 403);
        // Bon scope, mauvais kind : 403.
        let e = mon
            .publish(
                &principal("dashboard-pc", &["monitor:write"]),
                loopback,
                true,
                &payload(),
            )
            .unwrap_err();
        assert_eq!(e.code, "forbidden_scope");
        assert_eq!(e.details["reason"], "agent_vm_only");
        // Agent VM distant sans TLS : 403 ; avec TLS : OK.
        let e = mon
            .publish(
                &principal("agent-vm", &["monitor:write"]),
                remote,
                false,
                &payload(),
            )
            .unwrap_err();
        assert_eq!(e.details["reason"], "write_loopback_only_tls_pending");
        let view = mon
            .publish(
                &principal("agent-vm", &["monitor:write"]),
                remote,
                true,
                &payload(),
            )
            .unwrap();
        assert_eq!(view["stale"], false);
        assert_eq!(view["offline"], false);
    }

    #[test]
    fn stale_offline_apres_10s_et_vide_honnete() {
        let mon = VmMonitor::new();
        let empty = mon.view();
        assert_eq!(empty["offline"], true);
        assert_eq!(empty["stale"], true);
        assert!(empty["snapshot"].is_null());
        let loopback: SocketAddr = "127.0.0.1:1234".parse().unwrap();
        mon.publish(
            &principal("agent-vm", &["monitor:write"]),
            loopback,
            false,
            &payload(),
        )
        .unwrap();
        let fresh = mon.view_at(Instant::now() + Duration::from_secs(5));
        assert_eq!(fresh["stale"], false);
        assert!(fresh["age_s"].as_f64().unwrap() >= 5.0);
        let old = mon.view_at(Instant::now() + Duration::from_secs(11));
        assert_eq!(old["stale"], true);
        assert_eq!(old["offline"], true);
        // Les dernières valeurs restent visibles mais étiquetées stale.
        assert_eq!(old["source"], "vm");
        assert!(old["memory"]["physical_total_bytes"].as_u64().unwrap() > 0);
    }

    #[test]
    fn snapshot_invalide_refuse() {
        let mon = VmMonitor::new();
        let loopback: SocketAddr = "127.0.0.1:1234".parse().unwrap();
        let mut bad = payload();
        bad["memory"]["segments_pct"]["balloon"] = json!(10.0);
        let e = mon
            .publish(
                &principal("agent-vm", &["monitor:write"]),
                loopback,
                true,
                &bad,
            )
            .unwrap_err();
        assert_eq!(e.code, "validation_failed");
        let mut bad2 = payload();
        bad2["source"] = json!("pc");
        assert!(mon
            .publish(
                &principal("agent-vm", &["monitor:write"]),
                loopback,
                true,
                &bad2
            )
            .is_err());
    }
}
