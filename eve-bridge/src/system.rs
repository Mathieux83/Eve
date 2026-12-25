//! Collecte système de la machine de l'agent depuis /proc + statvfs.
//! Fonctions de parsing pures sur &str, testées sur fixtures.
//! Une lecture ratée produit un champ null/absent, jamais un crash.

use std::ffi::CString;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CpuTimes {
    pub total: u64,
    /// idle + iowait
    pub idle_all: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CpuSample {
    pub global: CpuTimes,
    pub per_core: Vec<CpuTimes>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MemInfo {
    pub mem_total_kb: u64,
    pub mem_available_kb: u64,
    pub balloon_kb: Option<u64>,
    pub swap_total_kb: u64,
    pub swap_free_kb: u64,
    pub zswap_kb: Option<u64>,
    pub zswapped_kb: Option<u64>,
}

impl MemInfo {
    /// total_effectif = MemTotal − Balloon (repli MemTotal si Balloon absent).
    pub fn total_effective_kb(&self) -> u64 {
        match self.balloon_kb {
            Some(b) if b < self.mem_total_kb => self.mem_total_kb - b,
            _ => self.mem_total_kb,
        }
    }
    /// utilisé_effectif = total_effectif − MemAvailable (jamais le Balloon).
    pub fn used_effective_kb(&self) -> u64 {
        self.total_effective_kb()
            .saturating_sub(self.mem_available_kb)
    }
    pub fn mem_used_effective_pct(&self) -> Option<f64> {
        let total = self.total_effective_kb();
        if total == 0 {
            return None;
        }
        Some(self.used_effective_kb() as f64 / total as f64 * 100.0)
    }
    pub fn swap_used_pct(&self) -> Option<f64> {
        if self.swap_total_kb == 0 {
            return None;
        }
        let used = self.swap_total_kb.saturating_sub(self.swap_free_kb);
        Some(used as f64 / self.swap_total_kb as f64 * 100.0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiskInfo {
    pub mount: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GpuInfo {
    pub name: String,
    pub usage_pct: f64,
    pub vram_used_mb: u64,
    pub vram_total_mb: u64,
    pub temp_c: u64,
}

fn parse_cpu_line(parts: &[&str]) -> Option<CpuTimes> {
    // parts[0] = "cpu"/"cpuN", puis user nice system idle iowait irq softirq steal guest guest_nice
    let mut total: u64 = 0;
    let mut idle: u64 = 0;
    let mut iowait: u64 = 0;
    for (i, p) in parts.iter().skip(1).enumerate() {
        let v: u64 = p.parse().ok()?;
        // guest (8) ⊂ user et guest_nice (9) ⊂ nice : exclus du total
        // pour ne pas double-compter (proc(5)).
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
    if parts.len() < 6 {
        return None;
    }
    Some(CpuTimes {
        total,
        idle_all: idle.saturating_add(iowait),
    })
}

pub fn parse_proc_stat(text: &str) -> Option<CpuSample> {
    let mut global: Option<CpuTimes> = None;
    let mut per_core: Vec<CpuTimes> = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.is_empty() {
            continue;
        }
        if parts[0] == "cpu" {
            global = parse_cpu_line(&parts);
        } else if parts[0].starts_with("cpu")
            && parts[0][3..].chars().all(|c| c.is_ascii_digit())
            && parts[0].len() > 3
        {
            if let Some(t) = parse_cpu_line(&parts) {
                per_core.push(t);
            }
        }
    }
    Some(CpuSample {
        global: global?,
        per_core,
    })
}

pub fn cpu_pct(prev: &CpuTimes, cur: &CpuTimes) -> Option<f64> {
    let dtotal = cur.total.checked_sub(prev.total)?;
    if dtotal == 0 {
        return None;
    }
    let didle = cur.idle_all.checked_sub(prev.idle_all)?;
    let dbusy = dtotal.saturating_sub(didle);
    Some(dbusy as f64 / dtotal as f64 * 100.0)
}

/// Une entrée par cœur de `cur` : longueur toujours == cores, null si
/// le delta est invalide (premier échantillon, cœur nouveau, reset).
/// Schéma : per_core_pct = (number|null)[] de longueur cores.
pub fn cpu_percentages(
    prev: Option<&CpuSample>,
    cur: &CpuSample,
) -> (Option<f64>, Vec<Option<f64>>) {
    let Some(prev) = prev else {
        return (None, vec![None; cur.per_core.len()]);
    };
    let global = cpu_pct(&prev.global, &cur.global);
    let per: Vec<Option<f64>> = cur
        .per_core
        .iter()
        .enumerate()
        .map(|(i, c)| prev.per_core.get(i).and_then(|p| cpu_pct(p, c)))
        .collect();
    (global, per)
}

fn meminfo_value(text: &str, key: &str) -> Option<u64> {
    for line in text.lines() {
        let Some(rest) = line.strip_prefix(key) else {
            continue;
        };
        // Préfixe partagé (ex. "Zswap" dans "Zswapped:") : continuer
        // la recherche au lieu d'abandonner.
        let Some(rest) = rest.strip_prefix(':') else {
            continue;
        };
        let Some(num) = rest.split_whitespace().next() else {
            continue;
        };
        if let Ok(v) = num.parse() {
            return Some(v);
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
        zswap_kb: meminfo_value(text, "Zswap"),
        zswapped_kb: meminfo_value(text, "Zswapped"),
    })
}

pub fn parse_pressure_some_avg60(text: &str) -> Option<f64> {
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        if parts.next() != Some("some") {
            continue;
        }
        for p in parts {
            if let Some(v) = p.strip_prefix("avg60=") {
                return v.parse().ok();
            }
        }
    }
    None
}

/// Seuil RAM (amendement balloon) : attention si
/// MemAvailable / total_effectif < 10 % ET PSI memory some avg60 > 5 %.
pub fn ram_pressure_alert(mem: &MemInfo, psi_mem_some_avg60: Option<f64>) -> bool {
    let total = mem.total_effective_kb();
    if total == 0 {
        return false;
    }
    let avail_ratio = mem.mem_available_kb as f64 / total as f64;
    avail_ratio < 0.10 && psi_mem_some_avg60.map(|p| p > 5.0).unwrap_or(false)
}

pub fn parse_loadavg(text: &str) -> Option<(f64, f64, f64)> {
    let mut it = text.split_whitespace();
    Some((
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
    ))
}

pub fn parse_uptime_s(text: &str) -> Option<u64> {
    let first = text.split_whitespace().next()?;
    let secs: f64 = first.parse().ok()?;
    if secs < 0.0 {
        return None;
    }
    Some(secs.floor() as u64)
}

pub fn count_processes_from_names<'a>(names: impl Iterator<Item = &'a str>) -> usize {
    names
        .filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        .count()
}

/// Déduplication par device (st_dev) : première entrée gagne.
pub fn dedup_disks(entries: Vec<(u64, DiskInfo)>) -> Vec<DiskInfo> {
    let mut seen: Vec<u64> = Vec::new();
    let mut out: Vec<DiskInfo> = Vec::new();
    for (dev, disk) in entries {
        if seen.contains(&dev) {
            continue;
        }
        seen.push(dev);
        out.push(disk);
    }
    out
}

pub fn parse_nvidia_smi_csv(text: &str) -> Option<GpuInfo> {
    let line = text.lines().find(|l| !l.trim().is_empty())?;
    let parts: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
    if parts.len() < 5 || parts[0].is_empty() {
        return None;
    }
    Some(GpuInfo {
        name: parts[0].to_string(),
        usage_pct: parts[1].parse().ok()?,
        vram_used_mb: parts[2].parse().ok()?,
        vram_total_mb: parts[3].parse().ok()?,
        temp_c: parts[4].parse().ok()?,
    })
}

pub fn gpu_json(output: Option<&str>) -> serde_json::Value {
    match output.and_then(parse_nvidia_smi_csv) {
        Some(g) => serde_json::json!({
            "name": g.name,
            "usage_pct": g.usage_pct,
            "vram_used_mb": g.vram_used_mb,
            "vram_total_mb": g.vram_total_mb,
            "temp_c": g.temp_c,
        }),
        None => serde_json::Value::Null,
    }
}

/// Calcul disque depuis statvfs : (total, used, free) en octets.
/// free_bytes = f_bavail × frsize (disponible non-root, blocs réservés
/// exclus) ; used_bytes = total − f_bfree × frsize (cohérent avec df,
/// les blocs réservés comptent comme utilisés). None si frsize == 0.
pub fn disk_bytes_from_statvfs(
    blocks: u64,
    bfree: u64,
    bavail: u64,
    frsize: u64,
) -> Option<(u64, u64, u64)> {
    if frsize == 0 {
        return None;
    }
    let total = blocks.saturating_mul(frsize);
    let used = total.saturating_sub(bfree.saturating_mul(frsize));
    let free = bavail.saturating_mul(frsize);
    Some((total, used, free))
}

/// statvfs + stat(st_dev) via libc. None si échec.
fn statvfs_disk(path: &str, mount: &str) -> Option<(u64, DiskInfo)> {
    let cpath = CString::new(path).ok()?;
    // SAFETY: cpath CString NUL-termine vivant pendant les appels ;
    // structs zero-init, champs lus seulement si le retour est 0.
    unsafe {
        let mut st: libc::stat = std::mem::zeroed();
        if libc::stat(cpath.as_ptr(), &mut st) != 0 {
            return None;
        }
        let dev = st.st_dev as u64;
        let mut vfs: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(cpath.as_ptr(), &mut vfs) != 0 {
            return None;
        }
        let (total, used, free) = disk_bytes_from_statvfs(
            vfs.f_blocks as u64,
            vfs.f_bfree as u64,
            vfs.f_bavail as u64,
            vfs.f_frsize as u64,
        )?;
        Some((
            dev,
            DiskInfo {
                mount: mount.to_string(),
                total_bytes: total,
                used_bytes: used,
                free_bytes: free,
            },
        ))
    }
}

fn collect_disks() -> Vec<DiskInfo> {
    let home = crate::config::Config::from_env().home_dir;
    let mut entries: Vec<(u64, DiskInfo)> = Vec::new();
    if let Some(e) = statvfs_disk("/", "/") {
        entries.push(e);
    }
    if !home.as_os_str().is_empty() {
        if let Some(e) = statvfs_disk(&home.to_string_lossy(), "~") {
            entries.push(e);
        }
    }
    dedup_disks(entries)
}

/// Attend un enfant jusqu'au deadline, draine stdout avant le wait
/// final, et kill+wait sur toutes les sorties d'erreur (timeout,
/// échec, try_wait en erreur) : aucun zombie ni process orphelin.
pub fn collect_child_output(mut child: std::process::Child, timeout: Duration) -> Option<String> {
    use std::io::Read as _;
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut out = String::new();
                if let Some(mut so) = child.stdout.take() {
                    let _ = so.read_to_string(&mut out);
                }
                let _ = child.wait();
                if !status.success() {
                    return None;
                }
                return Some(out);
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// nvidia-smi absent/échec/timeout 2 s → None (gpu: null, cas nominal VM).
fn collect_gpu_text() -> Option<String> {
    let child = std::process::Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu",
            "--format=csv,noheader,nounits",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    collect_child_output(child, Duration::from_secs(2))
}

fn read_or_none(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn hostname() -> String {
    read_or_none("/proc/sys/kernel/hostname")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

/// None si le répertoire est illisible (→ null JSON, jamais 0 trompeur).
pub fn count_processes_in_dir(path: &str) -> Option<usize> {
    let rd = std::fs::read_dir(path).ok()?;
    let names: Vec<String> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    Some(count_processes_from_names(names.iter().map(|s| s.as_str())))
}

fn process_count() -> Option<usize> {
    count_processes_in_dir("/proc")
}

pub struct SystemCollector {
    pub prev_cpu: Option<CpuSample>,
}

impl Default for SystemCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemCollector {
    pub fn new() -> Self {
        Self { prev_cpu: None }
    }

    /// Collecte complète → objet `system` conforme au schéma spec §F1
    /// (+ champs amendement balloon/PSI). Ne panique jamais.
    pub fn collect(&mut self) -> serde_json::Value {
        let stat_text = read_or_none("/proc/stat");
        let cur_cpu = stat_text.as_deref().and_then(parse_proc_stat);
        let (global_pct, per_core_pct, cores) = match &cur_cpu {
            Some(cur) => {
                let (g, per) = cpu_percentages(self.prev_cpu.as_ref(), cur);
                let cores = cur.per_core.len();
                self.prev_cpu = Some(cur.clone());
                (g, per, cores)
            }
            None => (None, Vec::new(), 0),
        };

        let (load1, load5, load15) = read_or_none("/proc/loadavg")
            .as_deref()
            .and_then(parse_loadavg)
            .map(|(a, b, c)| (Some(a), Some(b), Some(c)))
            .unwrap_or((None, None, None));

        let mem = read_or_none("/proc/meminfo")
            .as_deref()
            .and_then(parse_meminfo);
        let psi_mem = read_or_none("/proc/pressure/memory")
            .as_deref()
            .and_then(parse_pressure_some_avg60);
        let psi_cpu = read_or_none("/proc/pressure/cpu")
            .as_deref()
            .and_then(parse_pressure_some_avg60);

        let memory = match &mem {
            Some(m) => serde_json::json!({
                "total_kb": m.mem_total_kb,
                "mem_total_kb": m.mem_total_kb,
                "available_kb": m.mem_available_kb,
                "mem_available_kb": m.mem_available_kb,
                "balloon_kb": m.balloon_kb,
                "total_effective_kb": m.total_effective_kb(),
                "used_kb": m.used_effective_kb(),
                "used_effective_kb": m.used_effective_kb(),
                "mem_used_effective_pct": m.mem_used_effective_pct(),
                "swap_total_kb": m.swap_total_kb,
                "swap_free_kb": m.swap_free_kb,
                "swap_used_pct": m.swap_used_pct(),
                "zswap_kb": m.zswap_kb,
                "zswapped_kb": m.zswapped_kb,
                "psi_memory_some_avg60": psi_mem,
                "psi_cpu_some_avg60": psi_cpu,
                "ram_pressure_alert": ram_pressure_alert(m, psi_mem),
            }),
            None => serde_json::json!({
                "total_kb": null,
                "mem_total_kb": null,
                "available_kb": null,
                "mem_available_kb": null,
                "balloon_kb": null,
                "total_effective_kb": null,
                "used_kb": null,
                "used_effective_kb": null,
                "mem_used_effective_pct": null,
                "swap_total_kb": null,
                "swap_free_kb": null,
                "swap_used_pct": null,
                "zswap_kb": null,
                "zswapped_kb": null,
                "psi_memory_some_avg60": psi_mem,
                "psi_cpu_some_avg60": psi_cpu,
                "ram_pressure_alert": false,
            }),
        };

        let disks: Vec<serde_json::Value> = collect_disks()
            .iter()
            .map(|d| {
                serde_json::json!({
                    "mount": d.mount,
                    "total_bytes": d.total_bytes,
                    "used_bytes": d.used_bytes,
                    "free_bytes": d.free_bytes,
                })
            })
            .collect();

        let gpu_text = collect_gpu_text();
        let gpu = gpu_json(gpu_text.as_deref());

        serde_json::json!({
            "schema": 1,
            "generated_at": chrono::Local::now().to_rfc3339(),
            "host": {
                "hostname": hostname(),
                "os": "Linux",
                "uptime_s": read_or_none("/proc/uptime").as_deref().and_then(parse_uptime_s),
                "processes": process_count(),
            },
            "cpu": {
                "cores": cores,
                "global_pct": global_pct,
                "per_core_pct": per_core_pct,
                "load1": load1,
                "load5": load5,
                "load15": load15,
            },
            "memory": memory,
            "disks": disks,
            "gpu": gpu,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT1: &str = "cpu  100 0 100 800 100 0 0 0 0 0\ncpu0 60 0 40 400 50 0 0 0 0 0\ncpu1 40 0 60 400 50 0 0 0 0 0\nintr 0\n";
    const STAT2: &str = "cpu  200 0 200 900 100 0 0 0 0 0\ncpu0 110 0 90 450 50 0 0 0 0 0\ncpu1 90 0 110 450 50 0 0 0 0 0\nintr 0\n";
    // global: total1=1100 idle=900 ; total2=1400 idle=1000 ; dtotal=300 dbusy=200 -> 66.666..%
    // cpu0: t1=550 i=450 ; t2=700 i=500 ; d=150 busy=100 -> 66.666..%
    // cpu1: t1=550 i=450 ; t2=700 i=500 ; d=150 busy=100 -> 66.666..%

    #[test]
    fn parse_proc_stat_delta_cpu() {
        let s1 = parse_proc_stat(STAT1).unwrap();
        let s2 = parse_proc_stat(STAT2).unwrap();
        assert_eq!(s2.per_core.len(), 2);
        let (g, per) = cpu_percentages(Some(&s1), &s2);
        assert!((g.unwrap() - 66.6667).abs() < 0.01, "global={g:?}");
        assert_eq!(per.len(), 2);
        assert!((per[0].unwrap() - 66.6667).abs() < 0.01);
        assert!((per[1].unwrap() - 66.6667).abs() < 0.01);
    }

    #[test]
    fn guest_guest_nice_exclus_du_total() {
        // guest (idx 8) ⊂ user, guest_nice (idx 9) ⊂ nice : les sommer
        // double-compte. Totaux corrects : 1100 -> 1400 (comme STAT1/2).
        let g1 = "cpu  100 0 100 800 100 0 0 0 50 10\ncpu0 60 0 40 400 50 0 0 0 30 5\ncpu1 40 0 60 400 50 0 0 0 20 5\n";
        let g2 = "cpu  200 0 200 900 100 0 0 0 100 20\ncpu0 110 0 90 450 50 0 0 0 60 10\ncpu1 90 0 110 450 50 0 0 0 40 10\n";
        let s1 = parse_proc_stat(g1).unwrap();
        let s2 = parse_proc_stat(g2).unwrap();
        assert_eq!(s1.global.total, 1100);
        assert_eq!(s2.global.total, 1400);
        let (g, _per) = cpu_percentages(Some(&s1), &s2);
        assert!((g.unwrap() - 66.6667).abs() < 0.01, "global={g:?}");
    }

    #[test]
    fn parse_meminfo_zswapped_avant_zswap() {
        // Zswapped avant Zswap : la recherche de "Zswap" ne doit pas
        // abandonner sur le préfixe partagé de "Zswapped:".
        let txt = "MemTotal:        8000000 kB\nMemAvailable:    4000000 kB\nZswapped:         359640 kB\nZswap:            132312 kB\n";
        let m = parse_meminfo(txt).unwrap();
        assert_eq!(m.zswap_kb, Some(132312));
        assert_eq!(m.zswapped_kb, Some(359640));
    }

    #[test]
    fn parse_proc_stat_premier_echantillon_null() {
        let s1 = parse_proc_stat(STAT1).unwrap();
        let (g, per) = cpu_percentages(None, &s1);
        assert_eq!(g, None);
        // Longueur toujours == cores, entrées null sans delta valide.
        assert_eq!(per, vec![None, None]);
    }

    #[test]
    fn per_core_longueur_cores_reset_et_manquant() {
        // cpu1 reset (total régresse) -> null à son indice, pas de
        // compression ; cpu2 nouveau (absent de prev) -> null.
        let cur = "cpu  200 0 200 900 100 0 0 0 0 0\ncpu0 110 0 90 450 50 0 0 0 0 0\ncpu1 10 0 10 100 10 0 0 0 0 0\ncpu2 5 0 5 100 0 0 0 0 0 0\n";
        let s1 = parse_proc_stat(STAT1).unwrap();
        let s2 = parse_proc_stat(cur).unwrap();
        let (_g, per) = cpu_percentages(Some(&s1), &s2);
        assert_eq!(per.len(), 3);
        assert!((per[0].unwrap() - 66.6667).abs() < 0.01);
        assert_eq!(per[1], None);
        assert_eq!(per[2], None);
    }

    #[test]
    fn disque_free_bavail_used_bfree() {
        // blocks=1000, bfree=400 (réservé root inclus), bavail=300.
        let (total, used, free) = disk_bytes_from_statvfs(1000, 400, 300, 4096).unwrap();
        assert_eq!(total, 4_096_000);
        assert_eq!(used, 4_096_000 - 400 * 4096);
        assert_eq!(free, 300 * 4096);
        assert_eq!(disk_bytes_from_statvfs(1000, 400, 300, 0), None);
    }

    #[test]
    fn process_count_echec_null_pas_zero() {
        assert_eq!(count_processes_in_dir("/nonexistent-eve-xyz"), None);
        let dir = std::env::temp_dir().join(format!("eve-proc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("1")).unwrap();
        std::fs::create_dir_all(dir.join("42")).unwrap();
        std::fs::create_dir_all(dir.join("self")).unwrap();
        let n = count_processes_in_dir(dir.to_str().unwrap());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(n, Some(2));
    }

    #[test]
    fn gpu_child_succes_echec_timeout() {
        let ok = std::process::Command::new("sh")
            .args(["-c", "echo bonjour"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        assert_eq!(
            collect_child_output(ok, Duration::from_secs(2)).as_deref(),
            Some("bonjour\n")
        );
        let ko = std::process::Command::new("sh")
            .args(["-c", "exit 3"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        assert_eq!(collect_child_output(ko, Duration::from_secs(2)), None);
        let lent = std::process::Command::new("sh")
            .args(["-c", "sleep 5"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let t0 = std::time::Instant::now();
        assert_eq!(collect_child_output(lent, Duration::from_millis(200)), None);
        assert!(
            t0.elapsed() < Duration::from_secs(3),
            "timeout non respecté"
        );
    }

    const MEM_BASELINE: &str = "MemTotal:        8189768 kB\nMemFree:          154960 kB\nMemAvailable:     234644 kB\nSwapTotal:       1048572 kB\nSwapFree:         554024 kB\nZswap:            132312 kB\nZswapped:         359640 kB\nBalloon:         6304952 kB\n";

    #[test]
    fn parse_meminfo_balloon_baseline() {
        let m = parse_meminfo(MEM_BASELINE).unwrap();
        assert_eq!(m.mem_total_kb, 8189768);
        assert_eq!(m.balloon_kb, Some(6304952));
        assert_eq!(m.mem_available_kb, 234644);
        assert_eq!(m.total_effective_kb(), 8189768 - 6304952);
        let pct = m.mem_used_effective_pct().unwrap();
        assert!((pct - 87.6).abs() < 0.5, "pct={pct}");
        assert_eq!(m.zswapped_kb, Some(359640));
        let swap = m.swap_used_pct().unwrap();
        assert!((swap - 47.16).abs() < 0.5, "swap={swap}");
    }

    #[test]
    fn parse_meminfo_sans_balloon() {
        let txt = "MemTotal:        8000000 kB\nMemAvailable:    4000000 kB\nSwapTotal:             0 kB\nSwapFree:              0 kB\n";
        let m = parse_meminfo(txt).unwrap();
        assert_eq!(m.balloon_kb, None);
        assert_eq!(m.total_effective_kb(), 8000000);
        assert!((m.mem_used_effective_pct().unwrap() - 50.0).abs() < 0.01);
        assert_eq!(m.swap_used_pct(), None);
    }

    #[test]
    fn seuils_ram_pression_reelle() {
        let m = parse_meminfo(MEM_BASELINE).unwrap();
        // available/effectif = 234644/1884816 = 12.45% >= 10% -> pas d'alerte meme PSI eleve
        assert!(!ram_pressure_alert(&m, Some(20.0)));
        // cas pression reelle : available 5% effectif + PSI 6% -> alerte
        let low = MemInfo {
            mem_available_kb: 90000,
            ..m.clone()
        };
        assert!(ram_pressure_alert(&low, Some(6.0)));
        // PSI faible -> pas d'alerte malgre available bas
        assert!(!ram_pressure_alert(&low, Some(0.5)));
        assert!(!ram_pressure_alert(&low, None));
    }

    #[test]
    fn parse_pressure_memory() {
        let txt = "some avg10=0.00 avg60=0.10 avg300=0.12 total=5825323\nfull avg10=0.00 avg60=0.10 avg300=0.12 total=5331770\n";
        assert!((parse_pressure_some_avg60(txt).unwrap() - 0.10).abs() < 0.001);
        assert_eq!(parse_pressure_some_avg60(""), None);
    }

    #[test]
    fn parse_loadavg_uptime_processus() {
        assert_eq!(
            parse_loadavg("0.42 0.35 0.28 1/456 27167\n"),
            Some((0.42, 0.35, 0.28))
        );
        assert_eq!(parse_uptime_s("4636.02 16629.77\n"), Some(4636));
        assert_eq!(
            count_processes_from_names(["1", "42", "self", "123", "cpuinfo"].into_iter()),
            3
        );
    }

    #[test]
    fn statvfs_disques_dedup() {
        let d = |mount: &str| DiskInfo {
            mount: mount.to_string(),
            total_bytes: 100,
            used_bytes: 40,
            free_bytes: 60,
        };
        let out = dedup_disks(vec![(42, d("/")), (42, d("~"))]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].mount, "/");
        let out2 = dedup_disks(vec![(42, d("/")), (99, d("~"))]);
        assert_eq!(out2.len(), 2);
    }

    #[test]
    fn gpu_absent_null() {
        assert_eq!(gpu_json(None), serde_json::Value::Null);
        assert_eq!(gpu_json(Some("")), serde_json::Value::Null);
    }

    #[test]
    fn gpu_parse_nvidia_smi_fixture() {
        let g = parse_nvidia_smi_csv("NVIDIA GeForce RTX 4060 Ti, 37, 2048, 8192, 55\n").unwrap();
        assert_eq!(g.name, "NVIDIA GeForce RTX 4060 Ti");
        assert!((g.usage_pct - 37.0).abs() < 0.01);
        assert_eq!(g.vram_used_mb, 2048);
        assert_eq!(g.vram_total_mb, 8192);
        assert_eq!(g.temp_c, 55);
        let j = gpu_json(Some("NVIDIA GeForce RTX 4060 Ti, 37, 2048, 8192, 55\n"));
        assert_eq!(j["vram_total_mb"], 8192);
    }
}
