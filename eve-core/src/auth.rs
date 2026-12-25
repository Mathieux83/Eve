//! Auth forte par appareil (§8) : jeton scopé révocable, hash SHA-256 au repos,
//! comparaison constant-time, jamais journalisé. mTLS = durcissement ultérieur (D2).
use crate::protocol::ApiError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};
use std::time::SystemTime;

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

/// Scopes effectifs d'un client iphone : lecture Dashboard
/// (agents/plans/monitor/chat/run, vues redigees cote run) + chat:write
/// seule ecriture autorisee (envoi/edition/suppression douce/pieces
/// jointes, auteur mathieux). Jamais panel (contenu config
/// personnel/infra, liste = size+sha256), jamais pty (sortie terminal),
/// jamais autre ecriture ni admin. Applique a l'authentification : un
/// scope sensible fuite dans clients.json reste ineffectif
/// (fail-closed), sans dependre du provisioning. chat:write n'est
/// effectif que s'il est provisionne (init-client sans --rotate,
/// token preserve) : un ancien registre lecture seule le reste.
pub const IPHONE_SCOPES: [&str; 6] = [
    "agents:read",
    "plans:read",
    "monitor:read",
    "chat:read",
    "chat:write",
    "run:read",
];

/// Scopes effectifs selon le kind : iphone clampe a IPHONE_SCOPES
/// (ordre canonique), kind inconnu = aucun scope (fail-closed),
/// dashboard-pc/agent-vm inchanges.
pub fn effective_scopes(kind: &str, scopes: &[String]) -> Vec<String> {
    match kind {
        "iphone" => IPHONE_SCOPES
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
        // authenticate) ne passe jamais un scope hors IPHONE_SCOPES,
        // admin compris ; kind inconnu = rien.
        let kind_ok = match self.kind.as_str() {
            "iphone" => IPHONE_SCOPES.contains(&scope),
            "dashboard-pc" | "agent-vm" => true,
            _ => false,
        };
        // admin ne vaut jamais pour iphone : seul un scope explicitement
        // accorde dans IPHONE_SCOPES passe (chat:write comprise).
        let granted = self
            .scopes
            .iter()
            .any(|s| s == scope || (self.kind != "iphone" && s == "admin"));
        if kind_ok && granted {
            Ok(())
        } else {
            Err(ApiError::forbidden_scope(scope))
        }
    }
}

/// Source fichier du registre clients : rechargement a chaud quand
/// clients.json change (provisioning/rotation/revocation pendant que
/// Core tourne), sans redemarrage. Stamp = (mtime, taille).
#[derive(Debug)]
struct ClientsSource {
    path: PathBuf,
    stamp: Mutex<Option<(SystemTime, u64)>>,
}

#[derive(Debug, Default)]
pub struct AuthStore {
    clients: RwLock<Vec<ClientRecord>>,
    source: Option<ClientsSource>,
}

fn stamp_of(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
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
        let clients = if !path.exists() {
            Vec::new() // aucun client : tout est refuse (fail-closed)
        } else {
            let text =
                std::fs::read_to_string(path).map_err(|e| format!("clients illisible: {e}"))?;
            serde_json::from_str(&text).map_err(|e| format!("clients.json invalide: {e}"))?
        };
        Ok(Self {
            clients: RwLock::new(clients),
            source: Some(ClientsSource {
                path: path.to_path_buf(),
                stamp: Mutex::new(stamp_of(path)),
            }),
        })
    }
    pub fn from_records(clients: Vec<ClientRecord>) -> Self {
        Self {
            clients: RwLock::new(clients),
            source: None,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.clients.read().map(|c| c.is_empty()).unwrap_or(true)
    }

    /// Recharge clients.json s'il a change depuis le dernier chargement.
    /// Fichier illisible/invalide (ecriture partielle) : dernier registre
    /// valide conserve et log serveur, jamais de verrouillage total ;
    /// la prochaine edition (stamp different) retentera.
    fn maybe_reload(&self) {
        let Some(source) = &self.source else { return };
        let stamp = stamp_of(&source.path);
        let mut known = match source.stamp.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        if *known == stamp {
            return;
        }
        *known = stamp;
        let parsed = std::fs::read_to_string(&source.path)
            .map_err(|e| e.to_string())
            .and_then(|text| {
                serde_json::from_str::<Vec<ClientRecord>>(&text).map_err(|e| e.to_string())
            });
        match parsed {
            Ok(clients) => {
                if let Ok(mut guard) = self.clients.write() {
                    *guard = clients;
                }
                eprintln!(
                    "[eve-core] registre clients recharge a chaud ({} clients)",
                    self.clients.read().map(|c| c.len()).unwrap_or(0)
                );
            }
            Err(e) => eprintln!(
                "[eve-core] rechargement clients refuse, registre precedent conserve: {e}"
            ),
        }
    }

    /// Authentifie un jeton. `expected_client` (hello) doit correspondre si fourni.
    /// Parcours complet sans sortie anticipee sur le hash (pas d'oracle temporel).
    pub fn authenticate(
        &self,
        token: Option<&str>,
        expected_client: Option<&str>,
    ) -> Result<Principal, ApiError> {
        self.authenticate_reason(token, expected_client)
            .map_err(|(e, _)| e)
    }

    /// Meme authentification, avec raison interne pour les logs serveur
    /// uniquement (token_absent|token_inconnu|client_revoque|
    /// client_mismatch) : l'erreur rendue au client reste toujours
    /// "unauthorized", sans oracle. Diagnostic 25/12 : un token perime
    /// en localStorage iPhone etait indistinguable des autres refus.
    pub fn authenticate_reason(
        &self,
        token: Option<&str>,
        expected_client: Option<&str>,
    ) -> Result<Principal, (ApiError, &'static str)> {
        self.maybe_reload();
        let token = token
            .filter(|t| !t.is_empty())
            .ok_or_else(|| (ApiError::unauthorized(), "token_absent"))?;
        let hash = hash_token(token);
        let clients = self
            .clients
            .read()
            .map_err(|_| (ApiError::unauthorized(), "token_inconnu"))?;
        let mut found: Option<&ClientRecord> = None;
        for c in clients.iter() {
            if ct_eq(&c.token_sha256, &hash) {
                found = Some(c);
            }
        }
        let c = found.ok_or_else(|| (ApiError::unauthorized(), "token_inconnu"))?;
        if c.revoked {
            return Err((ApiError::unauthorized(), "client_revoque"));
        }
        if let Some(expected) = expected_client {
            if expected != c.client_id {
                return Err((ApiError::unauthorized(), "client_mismatch"));
            }
        }
        Ok(Principal {
            client_id: c.client_id.clone(),
            kind: c.kind.clone(),
            scopes: effective_scopes(&c.kind, &c.scopes),
        })
    }
}

/// Resultat d'un provisioning init-client.
#[derive(Debug)]
pub struct Provisioned {
    pub clients: Vec<ClientRecord>,
    /// Jeton en clair uniquement s'il vient d'etre genere (nouveau
    /// client ou --rotate explicite) ; None = token existant preserve.
    pub new_token: Option<String>,
    pub preserved: bool,
    pub revoked: bool,
    pub scopes: Vec<String>,
}

/// Provisionne un client sans casser l'appairage existant : par defaut
/// le token d'un client deja present est PRESERVE (seuls kind/scopes
/// sont mis a jour) ; la regeneration exige rotate=true explicite.
/// Regression 25/12 : ajouter run:read a iphone avait regenere le
/// token, l'ancien reste en localStorage iPhone -> unauthorized boucle.
/// Kind iphone : scopes vides = les 6 scopes Dashboard canoniques
/// (5 lectures + chat:write), scopes fournis clampes a ces 6
/// (panel/pty/autre ecriture/admin jamais accordes).
pub fn provision_client(
    mut clients: Vec<ClientRecord>,
    client_id: &str,
    kind: &str,
    scopes_csv: &str,
    rotate: bool,
) -> Result<Provisioned, String> {
    if !matches!(kind, "dashboard-pc" | "agent-vm" | "iphone") {
        return Err(format!(
            "kind inconnu: {kind} (dashboard-pc|agent-vm|iphone)"
        ));
    }
    let provided: Vec<String> = scopes_csv
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let scopes: Vec<String> = if kind == "iphone" {
        if provided.is_empty() {
            IPHONE_SCOPES.iter().map(|s| s.to_string()).collect()
        } else {
            let clamped: Vec<String> = IPHONE_SCOPES
                .iter()
                .filter(|s| provided.iter().any(|x| x == *s))
                .map(|s| s.to_string())
                .collect();
            if clamped.is_empty() {
                return Err("scopes iphone invalides : aucun scope Dashboard autorise".into());
            }
            clamped
        }
    } else {
        provided
    };
    let existing = clients.iter().position(|c| c.client_id == client_id);
    let (new_token, preserved, revoked) = match existing {
        Some(i) if !rotate => {
            clients[i].kind = kind.into();
            clients[i].scopes = scopes.clone();
            (None, true, clients[i].revoked)
        }
        _ => {
            let token = generate_token();
            clients.retain(|c| c.client_id != client_id);
            clients.push(ClientRecord {
                client_id: client_id.into(),
                kind: kind.into(),
                token_sha256: hash_token(&token),
                scopes: scopes.clone(),
                revoked: false,
            });
            (Some(token), false, false)
        }
    };
    Ok(Provisioned {
        clients,
        new_token,
        preserved,
        revoked,
        scopes,
    })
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
    fn iphone_scopes_effectifs_chat_write_seule_ecriture_meme_si_fuite() {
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
        assert_eq!(p.scopes, IPHONE_SCOPES.to_vec());
        for ok in IPHONE_SCOPES {
            assert!(p.require(ok).is_ok(), "{ok} devrait etre accorde");
        }
        for denied in [
            "admin",
            "agents:write",
            "plans:write",
            "monitor:write",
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
        // authenticate() ne peut pas passer un scope hors IPHONE_SCOPES,
        // et admin seul ne lui accorde rien (chat:write comprise).
        let p = Principal {
            client_id: "iphone".into(),
            kind: "iphone".into(),
            scopes: vec!["admin".into(), "panel:read".into(), "run:read".into()],
        };
        assert!(p.require("run:read").is_ok());
        assert_eq!(p.require("panel:read").unwrap_err().http_status(), 403);
        assert_eq!(p.require("admin").unwrap_err().http_status(), 403);
        assert_eq!(p.require("run:write").unwrap_err().http_status(), 403);
        assert_eq!(p.require("chat:write").unwrap_err().http_status(), 403);
        let admin_seul = Principal {
            client_id: "iphone".into(),
            kind: "iphone".into(),
            scopes: vec!["admin".into()],
        };
        assert_eq!(
            admin_seul.require("chat:write").unwrap_err().http_status(),
            403
        );
        assert_eq!(
            admin_seul.require("run:read").unwrap_err().http_status(),
            403
        );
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

    #[test]
    fn provision_preserve_token_existant_ajout_run_read() {
        // Regression 25/12 18:21 : ajouter run:read via init-client a
        // regenere le token, l'iPhone garde l'ancien en localStorage ->
        // unauthorized en boucle. Sans --rotate, le token est preserve.
        let existing = vec![ClientRecord {
            client_id: "iphone".into(),
            kind: "iphone".into(),
            token_sha256: hash_token("ancien-token-iphone"),
            scopes: vec![
                "agents:read".into(),
                "plans:read".into(),
                "monitor:read".into(),
                "chat:read".into(),
            ],
            revoked: false,
        }];
        let out = provision_client(
            existing,
            "iphone",
            "iphone",
            "agents:read,plans:read,monitor:read,chat:read,chat:write,run:read",
            false,
        )
        .unwrap();
        assert!(out.preserved);
        assert!(out.new_token.is_none());
        let store = AuthStore::from_records(out.clients);
        let p = store
            .authenticate(Some("ancien-token-iphone"), Some("iphone"))
            .unwrap();
        assert_eq!(p.scopes, IPHONE_SCOPES.to_vec());
    }

    #[test]
    fn provision_rotate_explicite_invalide_ancien() {
        let existing = vec![ClientRecord {
            client_id: "iphone".into(),
            kind: "iphone".into(),
            token_sha256: hash_token("ancien"),
            scopes: vec![],
            revoked: false,
        }];
        let out = provision_client(existing, "iphone", "iphone", "", true).unwrap();
        assert!(!out.preserved);
        let nouveau = out.new_token.clone().unwrap();
        assert_eq!(nouveau.len(), 64);
        let store = AuthStore::from_records(out.clients);
        let (e, reason) = store
            .authenticate_reason(Some("ancien"), Some("iphone"))
            .unwrap_err();
        assert_eq!(e.code, "unauthorized");
        assert_eq!(reason, "token_inconnu");
        assert!(store.authenticate(Some(&nouveau), Some("iphone")).is_ok());
    }

    #[test]
    fn provision_iphone_scopes_canoniques_et_clampes() {
        // Scopes vides -> les 6 scopes canoniques (chat:write incluse,
        // run:read aussi : son absence a declenche la rotation du 25/12).
        let out = provision_client(vec![], "iphone", "iphone", "", false).unwrap();
        assert_eq!(out.scopes, IPHONE_SCOPES.to_vec());
        // Scopes sensibles fournis -> clampes : chat:write seule
        // ecriture, jamais panel/pty/admin.
        let out = provision_client(
            vec![],
            "iphone",
            "iphone",
            "agents:read,panel:read,pty:read,chat:write,admin,run:read",
            false,
        )
        .unwrap();
        assert_eq!(
            out.scopes,
            vec![
                "agents:read".to_string(),
                "chat:write".to_string(),
                "run:read".to_string()
            ]
        );
        // Que des scopes invalides -> erreur explicite, pas de client muet.
        assert!(provision_client(vec![], "iphone", "iphone", "panel:read", false).is_err());
        assert!(provision_client(vec![], "x", "kind-inconnu", "", false).is_err());
    }

    #[test]
    fn raisons_refus_distinctes_meme_erreur_client() {
        let s = store();
        assert_eq!(
            s.authenticate_reason(None, None).unwrap_err().1,
            "token_absent"
        );
        assert_eq!(
            s.authenticate_reason(Some("mauvais"), None).unwrap_err().1,
            "token_inconnu"
        );
        assert_eq!(
            s.authenticate_reason(Some("secret-rev"), None)
                .unwrap_err()
                .1,
            "client_revoque"
        );
        assert_eq!(
            s.authenticate_reason(Some("secret-dash"), Some("iphone"))
                .unwrap_err()
                .1,
            "client_mismatch"
        );
        for (tok, exp) in [(None, None), (Some("mauvais"), None)] {
            assert_eq!(
                s.authenticate_reason(tok, exp).unwrap_err().0.code,
                "unauthorized"
            );
        }
    }

    #[test]
    fn reload_clients_sans_redemarrage() {
        // Provisioning pendant que Core tourne : le nouveau registre doit
        // etre pris en compte sans restart (sinon QR neuf refuse).
        let dir = std::env::temp_dir().join(format!("eve-auth-reload-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("clients.json");
        let v1 = vec![ClientRecord {
            client_id: "iphone".into(),
            kind: "iphone".into(),
            token_sha256: hash_token("token-v1"),
            scopes: vec!["agents:read".into()],
            revoked: false,
        }];
        std::fs::write(&path, serde_json::to_string(&v1).unwrap()).unwrap();
        let store = AuthStore::load(&path).unwrap();
        assert!(store.authenticate(Some("token-v1"), Some("iphone")).is_ok());
        // Rotation externe (init-client --rotate) : taille differente
        // pour un stamp (mtime,len) distinct meme a mtime egal.
        let v2 = vec![ClientRecord {
            client_id: "iphone".into(),
            kind: "iphone".into(),
            token_sha256: hash_token("token-v2"),
            scopes: IPHONE_SCOPES.iter().map(|s| s.to_string()).collect(),
            revoked: false,
        }];
        std::fs::write(&path, serde_json::to_string_pretty(&v2).unwrap()).unwrap();
        let p = store
            .authenticate(Some("token-v2"), Some("iphone"))
            .unwrap();
        assert_eq!(p.scopes, IPHONE_SCOPES.to_vec());
        assert_eq!(
            store
                .authenticate_reason(Some("token-v1"), Some("iphone"))
                .unwrap_err()
                .1,
            "token_inconnu"
        );
        // Fichier corrompu : dernier registre valide conserve (pas de
        // verrouillage total sur une ecriture partielle), log serveur.
        std::fs::write(&path, "{json casse plus long que le precedent........").unwrap();
        assert!(store.authenticate(Some("token-v2"), Some("iphone")).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
