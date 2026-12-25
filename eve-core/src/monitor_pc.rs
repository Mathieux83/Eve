//! Monitoring PC réel (point 3.1) : collecte Win32 native, aucune dépendance.
//! CPU GetSystemTimes, RAM GlobalMemoryStatusEx, disques fixes
//! GetLogicalDrives/GetDriveTypeW/GetDiskFreeSpaceExW, uptime GetTickCount64,
//! processus Eve Toolhelp32 + K32GetProcessMemoryInfo/GetProcessTimes, ports
//! TCP en écoute GetExtendedTcpTable (IPv4+IPv6), services SCM.
//! Snapshot éphémère : jamais journalisé (hub publish_coalesced_ephemeral).
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Instant;

pub const CPU_THRESHOLD_PCT: f64 = 85.0;
pub const MEMORY_THRESHOLD_PCT: f64 = 90.0;
pub const DISK_THRESHOLD_PCT: f64 = 90.0;
/// Au-delà, un snapshot est marqué stale (collecte normale toutes les 2 s).
pub const STALE_AFTER_S: f64 = 5.0;
pub const SERVICES: [&str; 4] = ["EveChatServer", "EveConsoleWeb", "Tailscale", "sshd"];

/// Collecteur stateful : deltas CPU système et par processus entre collectes.
#[derive(Default)]
pub struct Collector {
    prev_cpu: Option<(u64, u64, Instant)>, // idle, kernel+user (100 ns), instant
    prev_proc: HashMap<u32, (u64, Instant)>, // pid -> temps CPU total 100 ns
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// % CPU système depuis deux lectures GetSystemTimes (kernel inclut idle).
fn cpu_percent(prev_idle: u64, prev_total: u64, idle: u64, total: u64) -> Option<f64> {
    let d_total = total.checked_sub(prev_total)?;
    let d_idle = idle.checked_sub(prev_idle)?;
    if d_total == 0 || d_idle > d_total {
        return None;
    }
    Some(round1((1.0 - d_idle as f64 / d_total as f64) * 100.0))
}

/// Processus Eve : `eve`, `eve-*`, `eve_*`, `eve.*` (pas Everything.exe).
fn is_eve_process(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    stem == "eve"
        || stem.starts_with("eveconsole")
        || stem.starts_with("evedashboard")
        || stem
            .strip_prefix("eve")
            .is_some_and(|rest| rest.starts_with(['-', '_', '.']))
}

fn service_status_name(state: u32) -> &'static str {
    match state {
        1 => "stopped",
        2 => "start_pending",
        3 => "stop_pending",
        4 => "running",
        5 => "continue_pending",
        6 => "pause_pending",
        7 => "paused",
        _ => "unknown",
    }
}

fn warnings(cpu: Option<f64>, memory_pct: f64, disks: &[Value], services: &[Value]) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(p) = cpu {
        if p >= CPU_THRESHOLD_PCT {
            out.push(json!(format!("CPU à {p} % (seuil {CPU_THRESHOLD_PCT} %)")));
        }
    }
    if memory_pct >= MEMORY_THRESHOLD_PCT {
        out.push(json!(format!(
            "Mémoire à {memory_pct} % (seuil {MEMORY_THRESHOLD_PCT} %)"
        )));
    }
    for d in disks {
        let pct = d["used_pct"].as_f64().unwrap_or(0.0);
        if pct >= DISK_THRESHOLD_PCT {
            out.push(json!(format!(
                "Disque {} à {pct} % (seuil {DISK_THRESHOLD_PCT} %)",
                d["mount"].as_str().unwrap_or("?")
            )));
        }
    }
    for s in services {
        let status = s["status"].as_str().unwrap_or("unknown");
        if status != "running" {
            out.push(json!(format!(
                "Service {} : {status}",
                s["name"].as_str().unwrap_or("?")
            )));
        }
    }
    out
}

impl Collector {
    /// Snapshot contrat point 3.1, collecté à l'instant (age ~0, stale=false).
    pub fn snapshot(&mut self) -> Result<Value, String> {
        let started = Instant::now();
        let raw = win::collect(self)?;
        let age_s = started.elapsed().as_secs_f64();
        Ok(json!({
            "source": "pc",
            "collected_at": crate::protocol::now_iso(),
            "online": true,
            "stale": age_s > STALE_AFTER_S,
            "age_s": (age_s * 100.0).round() / 100.0,
            "cpu": {
                "percent": raw.cpu_percent,
                "logical_cores": raw.logical_cores,
            },
            "memory": {
                "total_bytes": raw.memory_total,
                "used_bytes": raw.memory_total.saturating_sub(raw.memory_available),
                "available_bytes": raw.memory_available,
                "used_pct": raw.memory_used_pct,
            },
            "disks": raw.disks,
            "uptime_s": raw.uptime_s,
            "processes": raw.processes,
            "services": raw.services,
            "thresholds": {
                "cpu_pct": CPU_THRESHOLD_PCT,
                "memory_pct": MEMORY_THRESHOLD_PCT,
                "disk_pct": DISK_THRESHOLD_PCT,
            },
            "warnings": raw.warnings,
        }))
    }
}

struct Raw {
    cpu_percent: Option<f64>,
    logical_cores: usize,
    memory_total: u64,
    memory_available: u64,
    memory_used_pct: f64,
    disks: Vec<Value>,
    uptime_s: u64,
    processes: Vec<Value>,
    services: Vec<Value>,
    warnings: Vec<Value>,
}

#[cfg(not(windows))]
mod win {
    use super::{Collector, Raw};
    pub fn collect(_c: &mut Collector) -> Result<Raw, String> {
        Err("monitoring PC : Windows uniquement (Eve Core tourne sur le PC)".into())
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::c_void;

    type Handle = *mut c_void;

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    impl FileTime {
        fn ticks(&self) -> u64 {
            ((self.high as u64) << 32) | self.low as u64
        }
    }

    #[repr(C)]
    #[derive(Default)]
    struct MemoryStatusEx {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }

    #[repr(C)]
    struct ProcessEntry32W {
        size: u32,
        cnt_usage: u32,
        pid: u32,
        default_heap_id: usize,
        module_id: u32,
        threads: u32,
        parent_pid: u32,
        pri_class_base: i32,
        flags: u32,
        exe_file: [u16; 260],
    }

    #[repr(C)]
    #[derive(Default)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set: usize,
        working_set: usize,
        quota_peak_paged_pool: usize,
        quota_paged_pool: usize,
        quota_peak_non_paged_pool: usize,
        quota_non_paged_pool: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    #[repr(C)]
    #[derive(Default)]
    struct ServiceStatusProcess {
        service_type: u32,
        current_state: u32,
        controls_accepted: u32,
        win32_exit_code: u32,
        service_specific_exit_code: u32,
        check_point: u32,
        wait_hint: u32,
        process_id: u32,
        service_flags: u32,
    }

    #[rustfmt::skip]
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(status: *mut MemoryStatusEx) -> i32;
        fn GetLogicalDrives() -> u32;
        fn GetDriveTypeW(root: *const u16) -> u32;
        fn GetDiskFreeSpaceExW(root: *const u16, free_caller: *mut u64, total: *mut u64, total_free: *mut u64) -> i32;
        fn GetTickCount64() -> u64;
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> Handle;
        fn Process32FirstW(snapshot: Handle, entry: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(snapshot: Handle, entry: *mut ProcessEntry32W) -> i32;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        fn K32GetProcessMemoryInfo(process: Handle, counters: *mut ProcessMemoryCounters, cb: u32) -> i32;
        fn GetProcessTimes(process: Handle, creation: *mut FileTime, exit: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
        fn CloseHandle(handle: Handle) -> i32;
        fn GetLastError() -> u32;
    }

    #[rustfmt::skip]
    #[link(name = "iphlpapi")]
    extern "system" {
        fn GetExtendedTcpTable(table: *mut c_void, size: *mut u32, order: i32, af: u32, class: u32, reserved: u32) -> u32;
    }

    #[rustfmt::skip]
    #[link(name = "advapi32")]
    extern "system" {
        fn OpenSCManagerW(machine: *const u16, database: *const u16, access: u32) -> Handle;
        fn OpenServiceW(scm: Handle, name: *const u16, access: u32) -> Handle;
        fn QueryServiceStatusEx(service: Handle, level: u32, buffer: *mut u8, size: u32, needed: *mut u32) -> i32;
        fn CloseServiceHandle(handle: Handle) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn system_cpu(c: &mut Collector) -> Option<f64> {
        // Échantillon partagé eve-system-times (audit Nice 9) ;
        // total = kernel + user (kernel inclut idle).
        let read =
            || eve_system_times::system_times().map(|(idle, kernel, user)| (idle, kernel + user));
        let (idle, total) = read()?;
        let now = Instant::now();
        let percent = match c.prev_cpu {
            Some((p_idle, p_total, at)) if now.duration_since(at).as_secs_f64() >= 0.2 => {
                cpu_percent(p_idle, p_total, idle, total)
            }
            _ => {
                // Première collecte (ou trop rapprochée) : échantillon court
                // pour un % réel dès le premier snapshot.
                std::thread::sleep(std::time::Duration::from_millis(150));
                let (idle2, total2) = read()?;
                c.prev_cpu = Some((idle2, total2, Instant::now()));
                return cpu_percent(idle, total, idle2, total2);
            }
        };
        c.prev_cpu = Some((idle, total, now));
        percent
    }

    fn disks() -> Vec<Value> {
        // SAFETY: aucun pointeur, masque de lecteurs en retour.
        let mask = unsafe { GetLogicalDrives() };
        let mut out = Vec::new();
        for i in 0..26u32 {
            if mask & (1 << i) == 0 {
                continue;
            }
            let letter = (b'A' + i as u8) as char;
            let root = wide(&format!("{letter}:\\"));
            // DRIVE_FIXED = 3 : disques fixes uniquement (pas USB/réseau/CD).
            // SAFETY: root wide NUL-termine, vivant pendant l'appel.
            if unsafe { GetDriveTypeW(root.as_ptr()) } != 3 {
                continue;
            }
            let (mut free_caller, mut total, mut free) = (0u64, 0u64, 0u64);
            // SAFETY: root NUL-termine ; pointeurs vers des u64 locaux,
            // lus seulement si le retour est non nul.
            if unsafe {
                GetDiskFreeSpaceExW(root.as_ptr(), &mut free_caller, &mut total, &mut free)
            } == 0
                || total == 0
            {
                continue;
            }
            let used = total.saturating_sub(free);
            out.push(json!({
                "mount": format!("{letter}:"),
                "total_bytes": total,
                "used_bytes": used,
                "free_bytes": free,
                "used_pct": round1(used as f64 / total as f64 * 100.0),
            }));
        }
        out
    }

    /// Ports TCP en écoute par pid (IPv4 + IPv6), triés et dédupliqués.
    fn listening_ports() -> HashMap<u32, Vec<u16>> {
        let mut map: HashMap<u32, Vec<u16>> = HashMap::new();
        for af in [2u32, 23] {
            // AF_INET, AF_INET6 ; table OWNER_PID_ALL = 5.
            let mut size: u32 = 0;
            // SAFETY: premier appel taille seule (table null documente),
            // size pointeur valide vers un u32 local.
            let rc = unsafe { GetExtendedTcpTable(std::ptr::null_mut(), &mut size, 0, af, 5, 0) };
            if rc != 122 || size == 0 {
                continue; // ERROR_INSUFFICIENT_BUFFER attendu au premier appel
            }
            let mut buf = vec![0u8; size as usize];
            // SAFETY: buf alloue size octets, size pointeur valide ;
            // contenu lu seulement si le retour est 0, bornes verifiees.
            if unsafe {
                GetExtendedTcpTable(buf.as_mut_ptr() as *mut c_void, &mut size, 0, af, 5, 0)
            } != 0
            {
                continue;
            }
            if buf.len() < 4 {
                continue;
            }
            let count = u32::from_ne_bytes(buf[0..4].try_into().unwrap()) as usize;
            // Ligne IPv4 MIB_TCPROW_OWNER_PID : 6 u32 (état, addr, port, addr,
            // port, pid). IPv6 MIB_TCP6ROW_OWNER_PID : addr 16 + scope 4 +
            // port 4 + addr 16 + scope 4 + port 4 + état 4 + pid 4 = 56.
            let (row, state_off, port_off, pid_off) = if af == 2 {
                (24, 0, 8, 20)
            } else {
                (56, 48, 20, 52)
            };
            let read_u32 = |off: usize| -> u32 {
                buf.get(off..off + 4)
                    .map(|b| u32::from_ne_bytes(b.try_into().unwrap()))
                    .unwrap_or(0)
            };
            for n in 0..count {
                let base = 4 + n * row;
                if base + row > buf.len() || read_u32(base + state_off) != 2 {
                    continue; // MIB_TCP_STATE_LISTEN uniquement
                }
                let port = (read_u32(base + port_off) as u16).swap_bytes();
                let pid = read_u32(base + pid_off);
                if port != 0 && pid != 0 {
                    map.entry(pid).or_default().push(port);
                }
            }
        }
        for ports in map.values_mut() {
            ports.sort_unstable();
            ports.dedup();
        }
        map
    }

    fn processes(c: &mut Collector, cores: usize) -> Vec<Value> {
        let ports = listening_ports();
        // SAFETY: constantes ; handle verifie null/-1, ferme une fois plus bas.
        let snapshot = unsafe { CreateToolhelp32Snapshot(2, 0) }; // TH32CS_SNAPPROCESS
        if snapshot.is_null() || snapshot as isize == -1 {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut entry = ProcessEntry32W {
            size: std::mem::size_of::<ProcessEntry32W>() as u32,
            cnt_usage: 0,
            pid: 0,
            default_heap_id: 0,
            module_id: 0,
            threads: 0,
            parent_pid: 0,
            pri_class_base: 0,
            flags: 0,
            exe_file: [0; 260],
        };
        // SAFETY: snapshot valide ; entry repr(C), size initialise.
        let mut ok = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
        while ok {
            let len = entry
                .exe_file
                .iter()
                .position(|&ch| ch == 0)
                .unwrap_or(entry.exe_file.len());
            let name = String::from_utf16_lossy(&entry.exe_file[..len]);
            if entry.pid != 0 && is_eve_process(&name) {
                seen.insert(entry.pid);
                out.push(process_value(c, cores, &name, entry.pid, &ports));
            }
            // SAFETY: snapshot valide ; entry repr(C), size inchange par l'API.
            ok = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
        }
        // SAFETY: snapshot valide, ferme exactement une fois.
        unsafe { CloseHandle(snapshot) };
        c.prev_proc.retain(|pid, _| seen.contains(pid));
        out.sort_by_key(|p| p["pid"].as_u64().unwrap_or(0));
        out
    }

    fn process_value(
        c: &mut Collector,
        cores: usize,
        name: &str,
        pid: u32,
        ports: &HashMap<u32, Vec<u16>>,
    ) -> Value {
        let mut memory_bytes = Value::Null;
        let mut cpu_pct = Value::Null;
        let mut started_at = Value::Null;
        // PROCESS_QUERY_LIMITED_INFORMATION : lecture seule, jamais d'action.
        // SAFETY: acces lecture seule, pid enumere ; handle null verifie,
        // ferme une fois plus bas.
        let handle = unsafe { OpenProcess(0x1000, 0, pid) };
        if !handle.is_null() {
            let mut counters = ProcessMemoryCounters {
                cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
                ..Default::default()
            };
            // SAFETY: handle non-null ; counters repr(C), cb = taille exacte.
            if unsafe { K32GetProcessMemoryInfo(handle, &mut counters, counters.cb) } != 0 {
                memory_bytes = json!(counters.working_set as u64);
            }
            let (mut creation, mut exit, mut kernel, mut user) = (
                FileTime::default(),
                FileTime::default(),
                FileTime::default(),
                FileTime::default(),
            );
            // SAFETY: handle non-null ; quatre FILETIME locaux valides.
            if unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) }
                != 0
            {
                let cpu_ticks = kernel.ticks() + user.ticks();
                let now = Instant::now();
                if let Some((prev_ticks, at)) = c.prev_proc.get(&pid) {
                    let elapsed = now.duration_since(*at).as_secs_f64();
                    if elapsed >= 0.2 && cpu_ticks >= *prev_ticks {
                        let used_s = (cpu_ticks - prev_ticks) as f64 / 1e7;
                        cpu_pct = json!(round1(used_s / elapsed / cores.max(1) as f64 * 100.0));
                    }
                }
                c.prev_proc.insert(pid, (cpu_ticks, now));
                // FILETIME (100 ns depuis 1601) -> ISO local.
                let unix_s = (creation.ticks() / 10_000_000) as i64 - 11_644_473_600;
                if let Some(dt) = chrono::DateTime::from_timestamp(unix_s, 0) {
                    started_at = json!(dt
                        .with_timezone(&chrono::Local)
                        .format("%Y-%m-%dT%H:%M:%S%:z")
                        .to_string());
                }
            }
            // SAFETY: handle non-null, ferme exactement une fois.
            unsafe { CloseHandle(handle) };
        }
        json!({
            "name": name,
            "pid": pid,
            "status": "running",
            "cpu_pct": cpu_pct,
            "memory_bytes": memory_bytes,
            "ports": ports.get(&pid).cloned().unwrap_or_default(),
            "started_at": started_at,
        })
    }

    fn services() -> Vec<Value> {
        // SC_MANAGER_CONNECT = 1, SERVICE_QUERY_STATUS = 4 : lecture seule.
        // SAFETY: machine/base null = locales documentees, acces connect lecture.
        let scm = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), 1) };
        let mut out = Vec::new();
        for name in SERVICES {
            let mut status = "unknown";
            let mut pid = Value::Null;
            if !scm.is_null() {
                let wide_name = wide(name);
                // SAFETY: scm non-null verifie ; wide_name NUL-termine vivant.
                let svc = unsafe { OpenServiceW(scm, wide_name.as_ptr(), 4) };
                if svc.is_null() {
                    // SAFETY: aucun pointeur, lu juste apres l'echec OpenServiceW.
                    if unsafe { GetLastError() } == 1060 {
                        status = "not_installed"; // ERROR_SERVICE_DOES_NOT_EXIST
                    }
                } else {
                    let mut info = ServiceStatusProcess::default();
                    let mut needed: u32 = 0;
                    // SAFETY: svc non-null ; info repr(C) a la taille exacte
                    // passee, needed pointeur valide.
                    if unsafe {
                        QueryServiceStatusEx(
                            svc,
                            0, // SC_STATUS_PROCESS_INFO
                            &mut info as *mut _ as *mut u8,
                            std::mem::size_of::<ServiceStatusProcess>() as u32,
                            &mut needed,
                        )
                    } != 0
                    {
                        status = service_status_name(info.current_state);
                        if info.process_id != 0 {
                            pid = json!(info.process_id);
                        }
                    }
                    // SAFETY: svc non-null, ferme exactement une fois.
                    unsafe { CloseServiceHandle(svc) };
                }
            }
            out.push(json!({ "name": name, "status": status, "pid": pid }));
        }
        if !scm.is_null() {
            // SAFETY: scm non-null verifie, ferme exactement une fois.
            unsafe { CloseServiceHandle(scm) };
        }
        out
    }

    pub fn collect(c: &mut Collector) -> Result<Raw, String> {
        let cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        let cpu = system_cpu(c);
        let mut mem = MemoryStatusEx {
            length: std::mem::size_of::<MemoryStatusEx>() as u32,
            ..Default::default()
        };
        // SAFETY: mem repr(C), length initialise a sa taille exacte.
        if unsafe { GlobalMemoryStatusEx(&mut mem) } == 0 || mem.total_phys == 0 {
            return Err("GlobalMemoryStatusEx a échoué".into());
        }
        let memory_used_pct =
            round1((mem.total_phys - mem.avail_phys) as f64 / mem.total_phys as f64 * 100.0);
        let disks = disks();
        let processes = processes(c, cores);
        let services = services();
        let warnings = warnings(cpu, memory_used_pct, &disks, &services);
        Ok(Raw {
            cpu_percent: cpu,
            logical_cores: cores,
            memory_total: mem.total_phys,
            memory_available: mem.avail_phys,
            memory_used_pct,
            disks,
            // SAFETY: aucun pointeur, compteur monotone en retour.
            uptime_s: unsafe { GetTickCount64() } / 1000,
            processes,
            services,
            warnings,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_percent_delta_et_cas_limites() {
        // idle +50, total +100 => 50 % occupé.
        assert_eq!(cpu_percent(0, 0, 50, 100), Some(50.0));
        assert_eq!(cpu_percent(100, 200, 100, 300), Some(100.0));
        assert_eq!(cpu_percent(0, 0, 100, 100), Some(0.0));
        assert_eq!(cpu_percent(0, 100, 0, 100), None); // delta nul
        assert_eq!(cpu_percent(100, 100, 0, 200), None); // compteur reculé
    }

    #[test]
    fn filtre_processus_eve_sans_faux_positif() {
        for name in [
            "eve.exe",
            "eve-core.exe",
            "eve-chat-server.exe",
            "EveConsole.exe",
            "eve_console.exe",
        ] {
            assert!(is_eve_process(name), "{name}");
        }
        for name in ["Everything.exe", "Code.exe", "explorer.exe", "eventvwr.exe"] {
            assert!(!is_eve_process(name), "{name}");
        }
    }

    #[test]
    fn seuils_et_warnings() {
        let disks = vec![json!({"mount": "C:", "used_pct": 95.0})];
        let services = vec![
            json!({"name": "sshd", "status": "running"}),
            json!({"name": "EveConsoleWeb", "status": "not_installed"}),
        ];
        let w = warnings(Some(90.0), 50.0, &disks, &services);
        assert_eq!(w.len(), 3, "{w:?}");
        assert!(warnings(Some(10.0), 10.0, &[], &[]).is_empty());
        assert_eq!(service_status_name(4), "running");
        assert_eq!(service_status_name(1), "stopped");
        assert_eq!(service_status_name(99), "unknown");
    }
}
