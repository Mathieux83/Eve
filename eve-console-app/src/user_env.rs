//! Variables d'installation EVE_* : environnement du processus
//! d'abord, sinon registre utilisateur Windows (HKCU\Environment).
//!
//! Cause (26/12/2026) : une app lancee depuis un Explorer demarre
//! avant la pose des variables User herite d'un environnement sans
//! EVE_* ; le chat retombait sur 127.0.0.1:8765 alors que le serveur
//! ecoute sur l'IP Tailscale. HKCU\Environment est la source durable
//! de ces variables : on le relit a chaque appel, sans dependance
//! (FFI Win32 directe sur advapi32, aucune crate ajoutee).
//!
//! Reserve aux variables de configuration release (hotes WS/web,
//! dossiers EVE_CHAT_DIR / EVE_DATA_DIR). Les hooks dev/preuves
//! (EVE_CONSOLE_EVE_DIR, EVE_CONSOLE_VIEW, EVE_T11..T13...) restent
//! lus dans le processus uniquement, pour ne pas casser l'isolation
//! des instances de preuve.

/// Choix pur : valeur processus non vide d'abord, sinon registre.
fn pick_env(process: Option<&str>, registry: Option<&str>) -> Option<String> {
    process
        .filter(|v| !v.trim().is_empty())
        .or_else(|| registry.filter(|v| !v.trim().is_empty()))
        .map(str::to_string)
}

/// Variable d'installation `name` : processus, sinon
/// HKCU\Environment (Windows), sinon None (defaut de l'appelant).
pub(crate) fn user_env_var(name: &str) -> Option<String> {
    let process = std::env::var(name).ok();
    if process.as_deref().is_some_and(|v| !v.trim().is_empty()) {
        return process;
    }
    pick_env(process.as_deref(), registry_env_var(name).as_deref())
}

/// Decode une valeur registre chaine : UTF-16LE, NUL terminal
/// optionnel, types REG_SZ (1) et REG_EXPAND_SZ (2) uniquement.
#[cfg(any(windows, test))]
fn parse_reg_string(bytes: &[u8], reg_type: u32) -> Option<String> {
    if !matches!(reg_type, 1 | 2) || bytes.len() % 2 == 1 {
        return None;
    }
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    String::from_utf16(&units[..end])
        .ok()
        .filter(|s| !s.trim().is_empty())
}

#[cfg(windows)]
fn registry_env_var(name: &str) -> Option<String> {
    use std::ffi::{c_void, OsStr};
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(
            hkey: *mut c_void,
            sub_key: *const u16,
            value: *const u16,
            flags: u32,
            reg_type: *mut u32,
            data: *mut c_void,
            size: *mut u32,
        ) -> i32;
    }

    const HKEY_CURRENT_USER: usize = 0x8000_0001;
    // RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ. Sans RRF_NOEXPAND,
    // RegGetValueW developpe les %VAR% des REG_EXPAND_SZ, comme le
    // ferait un environnement fraichement construit.
    const FLAGS: u32 = 0x0000_0002 | 0x0000_0004;
    const ERROR_MORE_DATA: i32 = 234;
    const MAX_BYTES: u32 = 1024 * 1024;

    let sub_key: Vec<u16> = OsStr::new("Environment").encode_wide().chain([0]).collect();
    let value: Vec<u16> = OsStr::new(name).encode_wide().chain([0]).collect();
    let hkey = HKEY_CURRENT_USER as *mut c_void;

    let mut size: u32 = 0;
    // SAFETY: chaines NUL-terminees valides ci-dessus ; data nul avec
    // size pointeur = requete de taille documentee de RegGetValueW.
    let status = unsafe {
        RegGetValueW(
            hkey,
            sub_key.as_ptr(),
            value.as_ptr(),
            FLAGS,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        )
    };
    if (status != 0 && status != ERROR_MORE_DATA) || size == 0 || size > MAX_BYTES {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let mut reg_type: u32 = 0;
    // SAFETY: buf fait exactement `size` octets, reg_type et size
    // sont des pointeurs valides. Si la valeur a grossi entre les
    // deux appels, statut ERROR_MORE_DATA -> None, l'appelant
    // (boucle de reconnexion) relira au prochain essai.
    let status = unsafe {
        RegGetValueW(
            hkey,
            sub_key.as_ptr(),
            value.as_ptr(),
            FLAGS,
            &mut reg_type,
            buf.as_mut_ptr() as *mut c_void,
            &mut size,
        )
    };
    if status != 0 {
        return None;
    }
    buf.truncate(size as usize);
    parse_reg_string(&buf, reg_type)
}

#[cfg(not(windows))]
fn registry_env_var(_name: &str) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::{parse_reg_string, pick_env};

    fn utf16le(s: &str, nul: bool) -> Vec<u8> {
        let mut bytes: Vec<u8> = s.encode_utf16().flat_map(u16::to_le_bytes).collect();
        if nul {
            bytes.extend([0, 0]);
        }
        bytes
    }

    #[test]
    fn pick_env_processus_gagne_sur_registre() {
        assert_eq!(
            pick_env(Some("192.0.2.10:8765"), Some("198.51.100.7:8765")).as_deref(),
            Some("192.0.2.10:8765")
        );
    }

    #[test]
    fn pick_env_fallback_registre_si_processus_absent_ou_vide() {
        // Cas reel : Explorer anterieur aux variables User.
        assert_eq!(
            pick_env(None, Some("192.0.2.10:8765")).as_deref(),
            Some("192.0.2.10:8765")
        );
        assert_eq!(
            pick_env(Some(""), Some("192.0.2.10:8765")).as_deref(),
            Some("192.0.2.10:8765")
        );
        assert_eq!(
            pick_env(Some("  "), Some("192.0.2.10:8765")).as_deref(),
            Some("192.0.2.10:8765")
        );
    }

    #[test]
    fn pick_env_none_si_aucune_source() {
        assert_eq!(pick_env(None, None), None);
        assert_eq!(pick_env(Some(""), Some(" ")), None);
    }

    #[test]
    fn parse_reg_string_sz_et_expand() {
        assert_eq!(
            parse_reg_string(&utf16le("192.0.2.10:8765", true), 1).as_deref(),
            Some("192.0.2.10:8765")
        );
        assert_eq!(
            parse_reg_string(&utf16le("192.0.2.10:8766", true), 2).as_deref(),
            Some("192.0.2.10:8766")
        );
        // Sans NUL terminal et avec accent UTF-16.
        assert_eq!(
            parse_reg_string(&utf16le("hote", false), 1).as_deref(),
            Some("hote")
        );
        assert_eq!(
            parse_reg_string(&utf16le("h\u{f4}te", true), 1).as_deref(),
            Some("h\u{f4}te")
        );
    }

    #[test]
    fn parse_reg_string_rejets() {
        // REG_DWORD (4), longueur impaire, chaine vide.
        assert_eq!(parse_reg_string(&[1, 0, 0, 0], 4), None);
        assert_eq!(parse_reg_string(&[65, 0, 66], 1), None);
        assert_eq!(parse_reg_string(&[0, 0], 1), None);
        assert_eq!(parse_reg_string(&[], 1), None);
    }

    /// Preuve reelle sur le PC de Mathieux (variable User posee) :
    /// lance manuellement, jamais dans la suite normale.
    #[cfg(windows)]
    #[test]
    #[ignore = "lit le vrai HKCU\\Environment du PC"]
    fn registre_reel_eve_console_ws_host() {
        let v = super::registry_env_var("EVE_CONSOLE_WS_HOST")
            .expect("EVE_CONSOLE_WS_HOST present dans HKCU\\Environment");
        assert!(v.contains(':'), "hote:port attendu, recu {v}");
    }
}
