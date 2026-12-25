//! Enveloppe v1 (spec §5.1) et erreurs typées (§7). Aucune logique métier.
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_FRAME_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Command,
    Event,
    Response,
    Error,
    Control,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Actor {
    pub client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<i64>,
}

/// Enveloppe v1. Champ inconnu ignoré (serde par défaut), jamais fatal (§5.1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    pub v: u32,
    pub kind: Kind,
    #[serde(rename = "type")]
    pub typ: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    pub ts: String,
    pub channel: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub causation_id: Option<String>,
    pub actor: Actor,
    #[serde(default)]
    pub payload: Value,
}

impl Envelope {
    pub fn new(kind: Kind, typ: &str, channel: &str, client_id: &str, payload: Value) -> Self {
        Self {
            v: PROTOCOL_VERSION,
            kind,
            typ: typ.to_string(),
            id: new_ulid(),
            seq: None,
            ts: now_iso(),
            channel: channel.to_string(),
            correlation_id: None,
            causation_id: None,
            actor: Actor {
                client_id: client_id.to_string(),
                agent_id: None,
            },
            payload,
        }
    }
    pub fn validate(&self) -> Result<(), ApiError> {
        if self.v != PROTOCOL_VERSION {
            return Err(ApiError::new(
                "protocol_unsupported",
                "Version de protocole non supportée",
            ));
        }
        if self.typ.is_empty() || self.id.is_empty() || self.channel.is_empty() {
            return Err(ApiError::new(
                "validation_failed",
                "Enveloppe incomplète (type/id/channel)",
            ));
        }
        Ok(())
    }
}

/// Erreur typée unique WSS + API (§7) : jamais de secret, jamais de stack trace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    #[serde(default)]
    pub details: Value,
}

impl ApiError {
    pub fn new(code: &str, message: &str) -> Self {
        let retryable = matches!(
            code,
            "rate_limited"
                | "slow_consumer"
                | "resync_required"
                | "internal"
                | "conflict"
                | "panel_agent_offline"
                | "panel_timeout"
                | "pty_agent_offline"
                | "pty_timeout"
        );
        Self {
            code: code.into(),
            message: message.into(),
            retryable,
            details: Value::Null,
        }
    }
    pub fn with_details(mut self, details: Value) -> Self {
        self.details = details;
        self
    }
    pub fn http_status(&self) -> u16 {
        match self.code.as_str() {
            "unauthorized" => 401,
            "forbidden_scope" => 403,
            "protocol_unsupported" => 426,
            "not_implemented" => 501,
            "validation_failed" | "id_out_of_range" | "proof_missing" => 422,
            "not_found" => 404,
            "already_assigned" | "name_taken" | "invalid_transition" | "conflict"
            | "no_free_agent" => 409,
            "skill_not_authorized" | "user_invoked_requires_mathieux" => 403,
            "frame_too_large" | "content_too_large" => 413,
            "panel_agent_offline" | "pty_agent_offline" => 503,
            "panel_timeout" | "pty_timeout" => 504,
            "rate_limited" => 429,
            _ => 500,
        }
    }
    pub fn unauthorized() -> Self {
        Self::new(
            "unauthorized",
            "Authentification absente, invalide ou révoquée",
        )
    }
    pub fn forbidden_scope(scope: &str) -> Self {
        Self::new("forbidden_scope", "Scope insuffisant pour cette opération")
            .with_details(serde_json::json!({ "required_scope": scope }))
    }
    pub fn not_implemented(stage: u32) -> Self {
        Self::new(
            "not_implemented",
            "Type réservé à une étape future, non branché",
        )
        .with_details(serde_json::json!({ "stage": stage }))
    }
}
impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for ApiError {}

/// Étape d'un type réservé (§6.4) ; `None` si type inconnu ou branché.
pub fn reserved_stage(typ: &str) -> Option<u32> {
    if matches!(
        typ,
        "monitor.pc_snapshot" | "monitor.vm_snapshot" | "monitor.vm_publish"
    ) {
        return None; // branchés points 3.1/3.2 ; overview dérivé côté dashboard (3.3)
    }
    let prefix = typ.split('.').next().unwrap_or("");
    match prefix {
        "plans" => None,    // Plans live branchés étape 4 ; agents.* étape 2
        "overview" => None, // Vue d'ensemble dérivée monitor+agents (point 3.3)
        "monitor" => Some(3),
        "chat" => None,  // Chat Core shadow branché étape 5
        "panel" => None, // Panneau Eve fichiers branché étape 6
        "run" => None,   // Eve Run executor shadow branché étape 7
        "pty" => None,   // PTY unifie shadow branche etape 8
        _ => None,
    }
}

/// Horodatage Core ISO 8601 avec offset local (Europe/Paris sur le PC), ms (§5.1).
pub fn now_iso() -> String {
    chrono::Local::now()
        .format("%Y-%m-%dT%H:%M:%S%.3f%:z")
        .to_string()
}

/// ULID 26 caractères Crockford (48 bits temps + 80 bits aléatoires), sans dépendance.
pub fn new_ulid() -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
    let mut out = String::with_capacity(26);
    for i in (0..10).rev() {
        out.push(ALPHABET[((ms >> (i * 5)) & 31) as usize] as char);
    }
    let mut bytes = [0u8; 10];
    rand::fill(&mut bytes);
    // 80 bits -> 16 caractères de 5 bits
    let mut acc: u128 = 0;
    for b in bytes {
        acc = (acc << 8) | b as u128;
    }
    for i in (0..16).rev() {
        out.push(ALPHABET[((acc >> (i * 5)) & 31) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn enveloppe_roundtrip_champ_inconnu_ignore() {
        let raw = r#"{"v":1,"kind":"event","type":"sys.presence_changed","id":"01J","seq":7,
          "ts":"2026-12-24T21:54:24.123+01:00","channel":"sys","actor":{"client_id":"dashboard-pc"},
          "payload":{"online":true},"champ_futur":42}"#;
        let env: Envelope = serde_json::from_str(raw).unwrap();
        assert_eq!(env.seq, Some(7));
        assert!(env.validate().is_ok());
    }
    #[test]
    fn version_inconnue_refusee() {
        let mut e = Envelope::new(Kind::Control, "sys.hello", "sys", "c", Value::Null);
        e.v = 99;
        assert_eq!(e.validate().unwrap_err().code, "protocol_unsupported");
    }
    #[test]
    fn ulid_26_chars_uniques() {
        let a = new_ulid();
        assert_eq!(a.len(), 26);
        assert_ne!(a, new_ulid());
    }
    #[test]
    fn erreurs_http_et_stages() {
        assert_eq!(ApiError::unauthorized().http_status(), 401);
        assert_eq!(ApiError::not_implemented(2).details["stage"], 2);
        assert_eq!(reserved_stage("agents.create"), None);
        assert_eq!(reserved_stage("monitor.pc_snapshot"), None);
        assert_eq!(reserved_stage("monitor.vm_snapshot"), None);
        assert_eq!(reserved_stage("monitor.vm_publish"), None);
        assert_eq!(reserved_stage("overview.summary_changed"), None);
        assert_eq!(reserved_stage("plans.upsert_node"), None);
        assert_eq!(reserved_stage("chat.post"), None);
        assert_eq!(reserved_stage("panel.write"), None);
        assert_eq!(reserved_stage("run.submit"), None);
        assert_eq!(reserved_stage("pty.open"), None);
        assert_eq!(reserved_stage("nimporte.quoi"), None);
    }
}
