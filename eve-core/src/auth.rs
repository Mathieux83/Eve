//! Auth forte par appareil (§8) : jeton scopé révocable, hash SHA-256 au repos,
//! comparaison constant-time, jamais journalisé. mTLS = durcissement ultérieur (D2).
use crate::protocol::ApiError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientRecord {
    pub client_id: String,
    #[serde(default = "default_kind")]
    pub kind: String, // dashboard-pc | agent-vm | iphone
    /// SHA-256 hex du jeton. Le jeton en clair n'est jamais stocké côté Core.
    pub token_sha256: String,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub revoked: bool,
}
fn default_kind() -> String {
    "dashboard-pc".into()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Principal {
    pub client_id: String,
    pub kind: String,
    pub scopes: Vec<String>,
}
impl Principal {
    pub fn require(&self, scope: &str) -> Result<(), ApiError> {
        if self.scopes.iter().any(|s| s == scope || s == "admin") {
            Ok(())
        } else {
            Err(ApiError::forbidden_scope(scope))
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct AuthStore {
    clients: Vec<ClientRecord>,
}

pub fn hash_token(token: &str) -> String {
    let mut h = Sha256::new();
    h.update(token.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Comparaison constant-time sur les hash (longueur fixe 64 hex).
fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

impl AuthStore {
    pub fn load(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self::default()); // aucun client : tout est refusé (fail-closed)
        }
        let text = std::fs::read_to_string(path).map_err(|e| format!("clients illisible: {e}"))?;
        let clients: Vec<ClientRecord> =
            serde_json::from_str(&text).map_err(|e| format!("clients.json invalide: {e}"))?;
        Ok(Self { clients })
    }
    pub fn from_records(clients: Vec<ClientRecord>) -> Self {
        Self { clients }
    }
    pub fn is_empty(&self) -> bool {
        self.clients.is_empty()
    }

    /// Authentifie un jeton. `expected_client` (hello) doit correspondre si fourni.
    /// Parcours complet sans sortie anticipée sur le hash (pas d'oracle temporel).
    pub fn authenticate(
        &self,
        token: Option<&str>,
        expected_client: Option<&str>,
    ) -> Result<Principal, ApiError> {
        let token = token
            .filter(|t| !t.is_empty())
            .ok_or_else(ApiError::unauthorized)?;
        let hash = hash_token(token);
        let mut found: Option<&ClientRecord> = None;
        for c in &self.clients {
            if ct_eq(&c.token_sha256, &hash) {
                found = Some(c);
            }
        }
        let c = found.ok_or_else(ApiError::unauthorized)?;
        if c.revoked {
            return Err(ApiError::unauthorized());
        }
        if let Some(expected) = expected_client {
            if expected != c.client_id {
                return Err(ApiError::unauthorized());
            }
        }
        Ok(Principal {
            client_id: c.client_id.clone(),
            kind: c.kind.clone(),
            scopes: c.scopes.clone(),
        })
    }
}

/// Génère un jeton 256 bits hex (affiché une fois à la création, jamais journalisé par Core).
pub fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    rand::fill(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn store() -> AuthStore {
        AuthStore::from_records(vec![
            ClientRecord {
                client_id: "dashboard-pc".into(),
                kind: "dashboard-pc".into(),
                token_sha256: hash_token("secret-dash"),
                scopes: vec!["agents:read".into()],
                revoked: false,
            },
            ClientRecord {
                client_id: "iphone".into(),
                kind: "iphone".into(),
                token_sha256: hash_token("secret-iphone"),
                scopes: vec!["agents:read".into()],
                revoked: false,
            },
            ClientRecord {
                client_id: "revoque".into(),
                kind: "agent-vm".into(),
                token_sha256: hash_token("secret-rev"),
                scopes: vec!["admin".into()],
                revoked: true,
            },
            ClientRecord {
                client_id: "sans-scope".into(),
                kind: "dashboard-pc".into(),
                token_sha256: hash_token("secret-vide"),
                scopes: vec![],
                revoked: false,
            },
        ])
    }
    #[test]
    fn bon_jeton_bon_client() {
        let p = store()
            .authenticate(Some("secret-dash"), Some("dashboard-pc"))
            .unwrap();
        assert!(p.require("agents:read").is_ok());
        assert_eq!(
            p.require("run:execute").unwrap_err().code,
            "forbidden_scope"
        );
    }
    #[test]
    fn refus_sans_mauvais_revoque_mauvais_client() {
        let s = store();
        assert_eq!(s.authenticate(None, None).unwrap_err().code, "unauthorized");
        assert_eq!(
            s.authenticate(Some(""), None).unwrap_err().code,
            "unauthorized"
        );
        assert_eq!(
            s.authenticate(Some("mauvais"), None).unwrap_err().code,
            "unauthorized"
        );
        assert_eq!(
            s.authenticate(Some("secret-rev"), None).unwrap_err().code,
            "unauthorized"
        );
        assert_eq!(
            s.authenticate(Some("secret-dash"), Some("iphone"))
                .unwrap_err()
                .code,
            "unauthorized"
        );
    }
    #[test]
    fn scope_absent_refuse() {
        let p = store().authenticate(Some("secret-vide"), None).unwrap();
        assert_eq!(p.require("agents:read").unwrap_err().http_status(), 403);
    }
}
