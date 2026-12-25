//! Échantillon CPU système partagé (audit Nice 9) : unique
//! implémentation `GetSystemTimes` pour eve-console-app (v5) et
//! eve-core (`monitor_pc`, `run_executor`). Aucun calcul de
//! pourcentage ici : chaque appelant garde sa sémantique propre
//! (arrondis, cas limites, fail-safe).

/// Échantillon `(idle, kernel, user)` en ticks de 100 ns via
/// `GetSystemTimes` (kernel inclut idle). `None` si l'appel échoue
/// ou hors Windows : inconnu, jamais 0.
#[cfg(windows)]
pub fn system_times() -> Option<(u64, u64, u64)> {
    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    extern "system" {
        fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
    }
    let (mut idle, mut kernel, mut user) = (
        FileTime::default(),
        FileTime::default(),
        FileTime::default(),
    );
    // SAFETY: pointeurs valides vers des FILETIME locaux initialisés.
    let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
    if ok == 0 {
        return None;
    }
    let v = |t: &FileTime| ((t.high as u64) << 32) | t.low as u64;
    Some((v(&idle), v(&kernel), v(&user)))
}

/// Hors Windows : aucun échantillon (inconnu, jamais 0).
#[cfg(not(windows))]
pub fn system_times() -> Option<(u64, u64, u64)> {
    None
}

#[cfg(test)]
mod tests {
    use super::system_times;

    #[cfg(windows)]
    #[test]
    fn windows_echantillon_reel_et_monotone() {
        let (idle1, kernel1, user1) = system_times().expect("GetSystemTimes doit repondre");
        let (idle2, kernel2, user2) = system_times().expect("GetSystemTimes doit repondre");
        assert!(kernel1 >= idle1, "kernel inclut idle");
        assert!(idle2 >= idle1 && kernel2 >= kernel1 && user2 >= user1);
    }

    #[cfg(not(windows))]
    #[test]
    fn hors_windows_inconnu() {
        assert_eq!(system_times(), None);
    }
}
