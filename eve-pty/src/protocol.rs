//! Protocole JSON texte du relay PTY : validation pure, testée unitairement.
//! Aucune fonction ici ne loggue quoi que ce soit (token et contenu interdits).

use base64::{engine::general_purpose::STANDARD, Engine as _};

/// Taille maximale d'une frame texte, en octets.
pub const MAX_FRAME: usize = 65_536;
pub const COLS_MIN: u64 = 20;
pub const COLS_MAX: u64 = 300;
pub const ROWS_MIN: u64 = 5;
pub const ROWS_MAX: u64 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Browser,
    Agent,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Browser => "browser",
            Role::Agent => "agent",
        }
    }
    pub fn peer(self) -> Role {
        match self {
            Role::Browser => Role::Agent,
            Role::Agent => Role::Browser,
        }
    }
}

/// Comparaison en temps constant (la longueur fuit, pas le contenu).
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = (a.len() ^ b.len()) as u32;
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).copied().unwrap_or(0) as u32;
        let y = b.get(i).copied().unwrap_or(0) as u32;
        diff |= x ^ y;
    }
    diff == 0
}

/// Origin navigateur : absent accepté (client non-navigateur), sinon
/// uniquement le dashboard Vite local.
pub fn origin_allowed(origin: Option<&str>) -> bool {
    match origin {
        None => true,
        Some("http://127.0.0.1:5173") | Some("http://localhost:5173") => true,
        Some(_) => false,
    }
}

fn parse(text: &str) -> Result<serde_json::Value, String> {
    if text.len() > MAX_FRAME {
        return Err("frame trop grande".into());
    }
    serde_json::from_str(text).map_err(|_| "json invalide".to_string())
}

fn kind(v: &serde_json::Value) -> Result<&str, String> {
    v.get("type")
        .and_then(|t| t.as_str())
        .ok_or_else(|| "type absent".to_string())
}

/// Valide la première frame : auth, rôle du listener, token constant-time.
pub fn validate_auth(text: &str, expected: Role, token: &str) -> Result<(), String> {
    let v = parse(text)?;
    if kind(&v)? != "auth" {
        return Err("première frame non auth".into());
    }
    if v.get("role").and_then(|r| r.as_str()) != Some(expected.as_str()) {
        return Err("rôle incompatible avec le listener".into());
    }
    let given = v
        .get("token")
        .and_then(|t| t.as_str())
        .ok_or_else(|| "token absent".to_string())?;
    if !ct_eq(given.as_bytes(), token.as_bytes()) {
        return Err("token invalide".into());
    }
    Ok(())
}

fn dims(v: &serde_json::Value) -> Result<(u16, u16), String> {
    let cols = v
        .get("cols")
        .and_then(|c| c.as_u64())
        .ok_or("cols absent")?;
    let rows = v
        .get("rows")
        .and_then(|r| r.as_u64())
        .ok_or("rows absent")?;
    if !(COLS_MIN..=COLS_MAX).contains(&cols) || !(ROWS_MIN..=ROWS_MAX).contains(&rows) {
        return Err("dimensions hors bornes".into());
    }
    Ok((cols as u16, rows as u16))
}

fn data_b64(v: &serde_json::Value) -> Result<Vec<u8>, String> {
    let s = v
        .get("data_b64")
        .and_then(|d| d.as_str())
        .ok_or("data_b64 absent")?;
    let decoded = STANDARD
        .decode(s)
        .map_err(|_| "base64 invalide".to_string())?;
    if decoded.len() > MAX_FRAME {
        return Err("données trop grandes".into());
    }
    Ok(decoded)
}

/// Valide une frame à relayer selon sa direction. Le relay forward le texte
/// d'origine sans le logger ; l'agent réutilise les mêmes parseurs.
pub fn validate_forward(text: &str, from: Role) -> Result<(), String> {
    let v = parse(text)?;
    match (from, kind(&v)?) {
        (Role::Browser, "open") | (Role::Browser, "resize") => {
            dims(&v)?;
        }
        (Role::Browser, "input") => {
            data_b64(&v)?;
        }
        (Role::Browser, "close") => {}
        (Role::Agent, "output") => {
            data_b64(&v)?;
        }
        (Role::Agent, "exit") => {
            let code = v
                .get("code")
                .and_then(|c| c.as_i64())
                .ok_or("code absent")?;
            if !(0..=255).contains(&code) {
                return Err("code hors bornes".into());
            }
        }
        (Role::Agent, "error") => {
            let e = v
                .get("error")
                .and_then(|e| e.as_str())
                .ok_or("error absent")?;
            if e.is_empty() || e.len() > 200 {
                return Err("error hors bornes".into());
            }
        }
        _ => return Err("type interdit dans cette direction".into()),
    }
    Ok(())
}

/// Frame parsée côté agent (browser -> agent).
#[derive(Debug, PartialEq, Eq)]
pub enum BrowserFrame {
    Open { cols: u16, rows: u16 },
    Input(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    Close,
}

pub fn parse_browser_frame(text: &str) -> Result<BrowserFrame, String> {
    validate_forward(text, Role::Browser)?;
    let v = parse(text)?;
    Ok(match kind(&v)? {
        "open" => {
            let (cols, rows) = dims(&v)?;
            BrowserFrame::Open { cols, rows }
        }
        "resize" => {
            let (cols, rows) = dims(&v)?;
            BrowserFrame::Resize { cols, rows }
        }
        "input" => BrowserFrame::Input(data_b64(&v)?),
        _ => BrowserFrame::Close,
    })
}

/// Frame browser prioritaire dans le relay : contrôle de session
/// (open/resize/close) ou input contenant Ctrl+C (0x03). Ces frames
/// passent par le canal contrôle et ne font jamais la queue derrière
/// un flood de sortie ni derrière de l'input ordinaire en attente.
/// À n'appeler qu'après `validate_forward` (frame déjà valide).
pub fn is_priority_frame(text: &str, from: Role) -> bool {
    if from != Role::Browser {
        return false;
    }
    let Ok(v) = parse(text) else {
        return false;
    };
    match kind(&v) {
        Ok("open" | "resize" | "close") => true,
        Ok("input") => data_b64(&v)
            .map(|data| data.contains(&0x03))
            .unwrap_or(false),
        _ => false,
    }
}

pub fn auth_ok_frame() -> String {
    r#"{"type":"auth_ok"}"#.to_string()
}

pub fn error_frame(code: &str) -> String {
    format!(
        r#"{{"type":"error","error":{}}}"#,
        serde_json::to_string(code).unwrap()
    )
}

pub fn output_frame(data: &[u8]) -> String {
    format!(
        r#"{{"type":"output","data_b64":"{}"}}"#,
        STANDARD.encode(data)
    )
}

pub fn exit_frame(code: i32) -> String {
    format!(r#"{{"type":"exit","code":{code}}}"#)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "jeton-de-test";

    fn auth(role: &str, token: &str) -> String {
        format!(r#"{{"type":"auth","role":"{role}","token":"{token}"}}"#)
    }

    #[test]
    fn auth_valide_browser_et_agent() {
        assert!(validate_auth(&auth("browser", TOKEN), Role::Browser, TOKEN).is_ok());
        assert!(validate_auth(&auth("agent", TOKEN), Role::Agent, TOKEN).is_ok());
    }

    #[test]
    fn auth_refuse_mauvais_token_role_et_type() {
        assert!(validate_auth(&auth("browser", "autre"), Role::Browser, TOKEN).is_err());
        assert!(validate_auth(&auth("agent", TOKEN), Role::Browser, TOKEN).is_err());
        assert!(validate_auth(
            r#"{"type":"open","cols":80,"rows":24}"#,
            Role::Browser,
            TOKEN
        )
        .is_err());
        assert!(validate_auth("pas du json", Role::Browser, TOKEN).is_err());
        assert!(
            validate_auth(r#"{"type":"auth","role":"browser"}"#, Role::Browser, TOKEN).is_err()
        );
    }

    #[test]
    fn auth_refuse_frame_trop_grande() {
        let big = auth("browser", &"x".repeat(MAX_FRAME));
        assert!(validate_auth(&big, Role::Browser, TOKEN).is_err());
    }

    #[test]
    fn ct_eq_compare_tout() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"abcd"));
        assert!(!ct_eq(b"", b"a"));
    }

    #[test]
    fn origin_browser_bornee() {
        assert!(origin_allowed(None));
        assert!(origin_allowed(Some("http://127.0.0.1:5173")));
        assert!(origin_allowed(Some("http://localhost:5173")));
        assert!(!origin_allowed(Some("http://127.0.0.1:9999")));
        assert!(!origin_allowed(Some("https://exemple.test")));
        assert!(!origin_allowed(Some("null")));
    }

    #[test]
    fn forward_browser_valide() {
        for f in [
            r#"{"type":"open","cols":80,"rows":24}"#,
            r#"{"type":"open","cols":20,"rows":5}"#,
            r#"{"type":"open","cols":300,"rows":100}"#,
            r#"{"type":"resize","cols":120,"rows":40}"#,
            r#"{"type":"input","data_b64":"bHMK"}"#,
            r#"{"type":"close"}"#,
        ] {
            assert!(validate_forward(f, Role::Browser).is_ok(), "{f}");
        }
    }

    #[test]
    fn forward_browser_refuse() {
        for f in [
            r#"{"type":"open","cols":19,"rows":24}"#,
            r#"{"type":"open","cols":301,"rows":24}"#,
            r#"{"type":"open","cols":80,"rows":4}"#,
            r#"{"type":"open","cols":80,"rows":101}"#,
            r#"{"type":"open","cols":80.5,"rows":24}"#,
            r#"{"type":"open"}"#,
            r#"{"type":"input","data_b64":"!!!"}"#,
            r#"{"type":"input"}"#,
            r#"{"type":"output","data_b64":"bHMK"}"#,
            r#"{"type":"exit","code":0}"#,
            r#"{"type":"auth","role":"browser","token":"x"}"#,
            r#"{"type":"inconnu"}"#,
            r#"{}"#,
        ] {
            assert!(validate_forward(f, Role::Browser).is_err(), "{f}");
        }
    }

    #[test]
    fn forward_agent_valide_et_refuse() {
        for f in [
            r#"{"type":"output","data_b64":"aGVsbG8="}"#,
            r#"{"type":"exit","code":0}"#,
            r#"{"type":"exit","code":137}"#,
            r#"{"type":"error","error":"pty_failed"}"#,
        ] {
            assert!(validate_forward(f, Role::Agent).is_ok(), "{f}");
        }
        for f in [
            r#"{"type":"output","data_b64":"%%%"}"#,
            r#"{"type":"exit","code":-1}"#,
            r#"{"type":"exit","code":256}"#,
            r#"{"type":"exit"}"#,
            r#"{"type":"error","error":""}"#,
            r#"{"type":"input","data_b64":"bHMK"}"#,
            r#"{"type":"open","cols":80,"rows":24}"#,
        ] {
            assert!(validate_forward(f, Role::Agent).is_err(), "{f}");
        }
    }

    #[test]
    fn forward_refuse_frame_trop_grande() {
        let big = format!(
            r#"{{"type":"input","data_b64":"{}"}}"#,
            "QQ==".repeat(20_000)
        );
        assert!(big.len() > MAX_FRAME);
        assert!(validate_forward(&big, Role::Browser).is_err());
    }

    #[test]
    fn frames_browser_prioritaires() {
        for f in [
            r#"{"type":"open","cols":80,"rows":24}"#,
            r#"{"type":"resize","cols":120,"rows":40}"#,
            r#"{"type":"close"}"#,
            // Ctrl+C seul (0x03) et au milieu d'un collage.
            r#"{"type":"input","data_b64":"Aw=="}"#,
            r#"{"type":"input","data_b64":"YQNi"}"#,
        ] {
            assert!(is_priority_frame(f, Role::Browser), "{f}");
        }
        for f in [
            r#"{"type":"input","data_b64":"bHMK"}"#,
            r#"{"type":"input","data_b64":""}"#,
            r#"{"type":"output","data_b64":"aGVsbG8="}"#,
            "pas du json",
        ] {
            assert!(!is_priority_frame(f, Role::Browser), "{f}");
        }
        // Côté agent, tout reste data : l'ordre output -> exit est préservé.
        assert!(!is_priority_frame(
            r#"{"type":"exit","code":0}"#,
            Role::Agent
        ));
        assert!(!is_priority_frame(
            r#"{"type":"error","error":"pty_failed"}"#,
            Role::Agent
        ));
    }

    #[test]
    fn frames_relay() {
        assert_eq!(auth_ok_frame(), r#"{"type":"auth_ok"}"#);
        assert_eq!(
            error_frame("agent_offline"),
            r#"{"type":"error","error":"agent_offline"}"#
        );
    }
}
