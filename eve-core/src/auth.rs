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

/// Scopes effectifs d'un client iphone : lecture Dashboard uniquement.
/// agents/plans/monitor/chat/run en lecture (vues redigees cote run),
/// jamais panel (contenu config personnel/infra, liste = size+sha256),
/// jamais pty (sortie terminal), jamais ecriture ni admin. Applique a
/// l'authentification : un scope sensible fuite dans clients.json reste
/// ineffectif (fail-closed), sans dependre du provisioning.
pub const IPHONE_READ_SCOPES: [&str; 5] = [
    "agents:read",
    "plans:read",
    "monitor:read",
    "chat:read",
    "run:read",
];

/// Scopes effectifs selon le kind : iphone clampe a IPHONE_READ_SCOPES
/// (ordre canonique), kind inconnu = aucun scope (fail-closed),
/// dashboard-pc/agent-vm inchanges.
pub fn effective_scopes(kind: &str, scopes: &[String]) -> Vec<String> {
    match kind {
        "iphone" => IPHONE_READ_SCOPES
            .iter()
            .filter(|s| scopes.iter().any(|x| x == *s))
            .map(|s| s.to_string())
            .collect(),
        "dashboard-pc" | "agent-vm" => scopes.to_vec(),
        _ => Vec::new(),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Principal {
    pub client_id: String,
    pub kind: String,
    pub scopes: Vec<String>,
}
impl Principal {
    pub fn require(&self, scope: &str) -> Result<(), ApiError> {
        // Defense en profondeur : un Principal iphone (meme construit hors
        // authenticate) ne passe jamais un scope hors lecture, admin
        // compris ; kind inconnu = rien.
        let kind_ok = match self.kind.as_str() {
            "iphone" => IPHONE_READ_SCOPES.contains(&scope),
            "dashboard-pc" | "agent-vm" => true,
            _ => false,
        };
        if kind_ok && self.scopes.iter().any(|s| s == scope || s == "admin") {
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
            scopes: effective_scopes(&c.kind, &c.scopes),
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
    #[test]
    fn iphone_scopes_effectifs_lecture_seule_meme_si_fuite_config() {
        // Pire cas : admin + ecritures + panel/pty fuites dans clients.json.
        let leaked = [
            "run:write",
            "admin",
            "agents:read",
            "panel:read",
            "pty:write",
            "plans:read",
            "chat:write",
            "monitor:read",
            "chat:read",
            "run:read",
            "agents:write",
            "panel:write",
            "pty:read",
        ];
        let store = AuthStore::from_records(vec![ClientRecord {
            client_id: "iphone".into(),
            kind: "iphone".into(),
            token_sha256: hash_token("secret-iphone-leak"),
            scopes: leaked.iter().map(|s| s.to_string()).collect(),
            revoked: false,
        }]);
        let p = store
            .authenticate(Some("secret-iphone-leak"), Some("iphone"))
            .unwrap();
        assert_eq!(p.scopes, IPHONE_READ_SCOPES.to_vec());
        for ok in IPHONE_READ_SCOPES {
            assert!(p.require(ok).is_ok(), "{ok} devrait etre accorde");
        }
        for denied in [
            "admin",
            "agents:write",
            "plans:write",
            "monitor:write",
            "chat:write",
            "run:write",
            "panel:read",
            "panel:write",
            "panel:execute",
            "pty:read",
            "pty:write",
            "pty:execute",
        ] {
            assert_eq!(
                p.require(denied).unwrap_err().http_status(),
                403,
                "{denied} devrait etre refuse a iphone"
            );
        }
    }
    #[test]
    fn iphone_principal_construit_main_admin_ineffectif() {
        // Defense en profondeur : meme un Principal iphone construit hors
        // authenticate() ne peut pas passer un scope hors lecture.
        let p = Principal {
            client_id: "iphone".into(),
            kind: "iphone".into(),
            scopes: vec!["admin".into(), "panel:read".into(), "run:read".into()],
        };
        assert!(p.require("run:read").is_ok());
        assert_eq!(p.require("panel:read").unwrap_err().http_status(), 403);
        assert_eq!(p.require("admin").unwrap_err().http_status(), 403);
        assert_eq!(p.require("run:write").unwrap_err().http_status(), 403);
    }
    #[test]
    fn kind_inconnu_aucun_scope_effectif() {
        let store = AuthStore::from_records(vec![ClientRecord {
            client_id: "mystere".into(),
            kind: "inconnu".into(),
            token_sha256: hash_token("secret-mystere"),
            scopes: vec!["admin".into(), "agents:read".into()],
            revoked: false,
        }]);
        let p = store.authenticate(Some("secret-mystere"), None).unwrap();
        assert!(p.scopes.is_empty(), "scopes effectifs: {:?}", p.scopes);
        assert_eq!(p.require("agents:read").unwrap_err().http_status(), 403);
    }
    #[test]
    fn dashboard_scopes_inchanges() {
        let p = store()
            .authenticate(Some("secret-dash"), Some("dashboard-pc"))
            .unwrap();
        assert_eq!(p.scopes, vec!["agents:read".to_string()]);
    }
}
