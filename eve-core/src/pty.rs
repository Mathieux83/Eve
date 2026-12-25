//! PTY unifie etape 8 shadow (plan section 5.3 + etape 8) : canal `pty`
//! du WSS Core, agent-vm seul executant (shell VM dans l'agent unique,
//! point 8.1), dashboard seul controleur, iPhone aucun acces meme si un
//! scope fuit. Le relay separe 8767/8768 reste le fallback prod : rien
//! n'est ferme ni retire ici, bascule/retrait = etape 9 sur go explicite.
//!
//! Transport des octets : base64 dans l'enveloppe JSON v1 (precedent
//! eve-pty relay + pieces jointes chat), chunks bornes sous la frame
//! 64 Kio. La sortie n'est JAMAIS journalisee (hub) ni diffusee aux
//! abonnes du canal : unicast au seul controleur, scrollback borne en
//! memoire Core pour la reconnexion sans doublon. Seuls les evenements
//! d'etat (opened/exited/detached, sans contenu) passent par le hub.
//! Point 8.2 (PTY PC ConPTY via pont session) : cible `pc` branchee
//! en shadow - le pont session utilisateur possede les sessions
//! ConPTY (aucune fenetre), Core lui parle par le flux fichiers
//! pty-pc/ de la file shadow (voir session_bridge::pty_pc_tick et le
//! client transport). Meme broker, meme scrollback, meme controleur
//! unique pour les deux cibles.
use crate::auth::Principal;
use crate::protocol::{ApiError, Envelope, Kind};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

pub const CHANNEL: &str = "pty";
/// Bornes dimensions : memes que xterm dashboard et eve-pty protocol.
pub const COLS_MIN: u64 = 20;
pub const COLS_MAX: u64 = 300;
pub const ROWS_MIN: u64 = 5;
pub const ROWS_MAX: u64 = 100;
/// Entree max par commande (octets decodes) ; Jade decoupe les collages.
pub const MAX_INPUT_BYTES: usize = 32 * 1024;
/// Sortie max par chunk agent (octets bruts avant base64 ~43 Kio < 64 Kio).
pub const MAX_OUTPUT_CHUNK: usize = 24 * 1024;
/// Scrollback memoire par session (anneau, plus vieux octets jettes).
pub const SCROLLBACK_BYTES: usize = 256 * 1024;
/// File unicast vers le controleur : pleine = detache slow_consumer,
/// session et scrollback survivent pour reconnexion.
pub const CONTROLLER_QUEUE: usize = 64;
/// File Core -> agent (commandes + entrees) : bornee, jamais illimitee.
pub const AGENT_QUEUE: usize = 256;
/// Sessions simultanees (total / par proprietaire) : borne RAM VM.
pub const MAX_SESSIONS: usize = 8;
pub const MAX_SESSIONS_PER_OWNER: usize = 4;
/// Tombstone session terminee : scrollback consultable puis purge.
pub const TOMBSTONE_TTL: Duration = Duration::from_secs(600);

fn forbidden(scope: &str, reason: &str, kind: &str) -> ApiError {
    ApiError::forbidden_scope(scope).with_details(json!({
        "reason": reason, "client_kind": kind,
    }))
}

/// Lecture (abonnement canal, list/get, scrollback API) : dashboard-pc
/// `pty:read` uniquement. iPhone aucun acces, agent-vm jamais lecteur
/// (il execute), meme si un scope fuit dans leur config.
pub fn read_gate(principal: &Principal) -> Result<(), ApiError> {
    if principal.kind != "dashboard-pc" {
        let reason = if principal.kind == "iphone" {
            "iphone_aucun_acces_pty"
        } else {
            "dashboard_only_pty"
        };
        return Err(forbidden("pty:read", reason, &principal.kind));
    }
    principal.require("pty:read")
}

/// Ecriture (open/input/resize/close) : dashboard-pc `pty:write`,
/// iPhone aucun acces, sans TLS loopback seul (comme panel/run).
pub fn write_gate(principal: &Principal, peer: SocketAddr, tls: bool) -> Result<(), ApiError> {
    if principal.kind != "dashboard-pc" {
        let reason = if principal.kind == "iphone" {
            "iphone_aucun_acces_pty"
        } else {
            "dashboard_only_pty"
        };
        return Err(forbidden("pty:write", reason, &principal.kind));
    }
    principal.require("pty:write")?;
    if !tls && !peer.ip().is_loopback() {
        return Err(ApiError::forbidden_scope("pty:write").with_details(json!({
            "reason": "write_loopback_only_tls_pending", "peer": peer.ip().to_string(),
        })));
    }
    Ok(())
}

/// Executant (enregistrement + evenements agent) : agent-vm
/// `pty:execute` uniquement. Un dashboard/iPhone qui envoie un
/// `pty.output` est un spoof refuse, jamais pris pour l'agent.
pub fn executor_gate(principal: &Principal) -> Result<(), ApiError> {
    if principal.kind != "agent-vm" {
        return Err(forbidden(
            "pty:execute",
            "agent_vm_seul_executant",
            &principal.kind,
        ));
    }
    principal.require("pty:execute")
}

pub fn parse_dims(payload: &Value) -> Result<(u16, u16), ApiError> {
    let cols = payload.get("cols").and_then(|v| v.as_u64()).unwrap_or(80);
    let rows = payload.get("rows").and_then(|v| v.as_u64()).unwrap_or(24);
    if !(COLS_MIN..=COLS_MAX).contains(&cols) || !(ROWS_MIN..=ROWS_MAX).contains(&rows) {
        return Err(ApiError::new(
            "validation_failed",
            "Dimensions PTY hors bornes (cols 20-300, rows 5-100)",
        )
        .with_details(json!({ "cols": cols, "rows": rows })));
    }
    Ok((cols as u16, rows as u16))
}

/// Id de session fourni par le client (idempotence reconnexion) :
/// 8-64 caracteres [A-Za-z0-9_-], jamais un chemin.
pub fn valid_session_id(id: &str) -> bool {
    (8..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn parse_target(payload: &Value) -> Result<String, ApiError> {
    match payload
        .get("target")
        .and_then(|v| v.as_str())
        .unwrap_or("vm")
    {
        "vm" => Ok("vm".into()),
        "pc" => Ok("pc".into()),
        other => Err(ApiError::new("validation_failed", "Cible PTY inconnue")
            .with_details(json!({ "target": other }))),
    }
}

/// Decode `data_b64` borne. Vide refuse (aucune frappe a envoyer).
pub fn decode_input(payload: &Value) -> Result<Vec<u8>, ApiError> {
    let raw = payload
        .get("data_b64")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ApiError::new("validation_failed", "data_b64 requis (base64)"))?;
    if raw.is_empty() {
        return Err(ApiError::new("validation_failed", "data_b64 vide"));
    }
    let bytes = crate::chat::base64_decode(raw)
        .map_err(|_| ApiError::new("validation_failed", "data_b64 base64 invalide"))?;
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(ApiError::new(
            "frame_too_large",
            "Entree PTY trop grande (32 Kio max par commande)",
        )
        .with_details(json!({ "bytes": bytes.len(), "max": MAX_INPUT_BYTES })));
    }
    Ok(bytes)
}

struct Session {
    id: String,
    target: String,
    owner: String,
    cols: u16,
    rows: u16,
    pid: Option<i64>,
    state: &'static str, // opening | open | closing | exited
    exit_code: Option<i64>,
    exit_reason: Option<String>,
    created_at: String,
    ended_at: Option<Instant>,
    last_activity: Instant,
    scrollback: Vec<u8>,
    scrollback_dropped: u64,
    pty_seq: u64,
    output_bytes: u64,
    dropped_to_controller: u64,
    controller: Option<(u64, mpsc::Sender<Envelope>)>,
    /// Chunk sortie en attente (backpressure : le transport met la
    /// lecture agent en pause, detache seulement si ca dure).
    pending_controller: Option<Envelope>,
    pending_open: Option<oneshot::Sender<Result<Value, ApiError>>>,
}

impl Session {
    fn view(&self, executor_online: bool) -> Value {
        json!({
            "session_id": self.id, "target": self.target, "owner": self.owner,
            "cols": self.cols, "rows": self.rows, "pid": self.pid,
            "state": self.state, "exit_code": self.exit_code,
            "exit_reason": self.exit_reason, "created_at": self.created_at,
            "controller_attached": self.controller.is_some(),
            "agent_online": executor_online, "executor_online": executor_online, "pty_seq": self.pty_seq,
            "output_bytes": self.output_bytes,
            "scrollback_bytes": self.scrollback.len(),
            "scrollback_dropped": self.scrollback_dropped,
            "dropped_to_controller": self.dropped_to_controller,
            "shadow": true,
        })
    }
    fn push_scrollback(&mut self, data: &[u8]) {
        self.scrollback.extend_from_slice(data);
        if self.scrollback.len() > SCROLLBACK_BYTES {
            let excess = self.scrollback.len() - SCROLLBACK_BYTES;
            self.scrollback.drain(..excess);
            self.scrollback_dropped += excess as u64;
        }
    }
    /// Chunks de rejeu scrollback (16 Kio bruts) pour le controleur.
    fn replay_envelopes(&self) -> Vec<Envelope> {
        self.scrollback
            .chunks(16 * 1024)
            .map(|chunk| {
                Envelope::new(
                    Kind::Event,
                    "pty.output",
                    CHANNEL,
                    "eve-core",
                    json!({
                        "session_id": self.id, "pty_seq": self.pty_seq,
                        "data_b64": crate::chat::base64_encode(chunk),
                        "replay": true, "shadow": true,
                    }),
                )
            })
            .collect()
    }
}

/// Resultat de `begin_open` : soit rattachement a une session vivante
/// (aucun second shell, rejeu scrollback), soit demande a forwarder a
/// l'agent avec reponse correlee a attendre.
pub enum OpenPlan {
    Reattached {
        view: Value,
        replay: Vec<Envelope>,
    },
    Forward {
        session_id: String,
        target: String,
        env: Box<Envelope>,
        resp_rx: oneshot::Receiver<Result<Value, ApiError>>,
    },
}

/// Broker Core <-> agent-vm PTY + registre des sessions/controleurs.
/// Un seul agent fait foi (le plus recent), un seul controleur par
/// session (la connexion qui a ouvert/rattache ; une autre connexion
/// du meme proprietaire peut rattacher seulement si detachee).
#[derive(Default)]
pub struct PtyBroker {
    agent: Option<(String, u64, mpsc::Sender<Envelope>)>,
    /// Executant PC (point 8.2) : client flux fichiers vers le pont
    /// session, enregistre par le transport au demarrage Core.
    pc_bridge: Option<(u64, mpsc::Sender<Envelope>)>,
    next_pc_session: u64,
    sessions: HashMap<String, Session>,
    next_agent_session: u64,
}

impl PtyBroker {
    pub fn register_agent(&mut self, client_id: &str) -> (u64, mpsc::Receiver<Envelope>) {
        let (tx, rx) = mpsc::channel(AGENT_QUEUE);
        self.next_agent_session += 1;
        let gen = self.next_agent_session;
        self.agent = Some((client_id.to_string(), gen, tx));
        (gen, rx)
    }
    pub fn unregister_agent(&mut self, gen: u64) {
        if matches!(&self.agent, Some((_, g, _)) if *g == gen) {
            self.agent = None;
        }
    }
    pub fn agent_online(&self) -> bool {
        self.agent.is_some()
    }
    pub fn agent_client_id(&self) -> Option<String> {
        self.agent.as_ref().map(|(id, _, _)| id.clone())
    }
    pub fn register_pc_bridge(&mut self) -> (u64, mpsc::Receiver<Envelope>) {
        let (tx, rx) = mpsc::channel(AGENT_QUEUE);
        self.next_pc_session += 1;
        let gen = self.next_pc_session;
        self.pc_bridge = Some((gen, tx));
        (gen, rx)
    }
    pub fn unregister_pc_bridge(&mut self, gen: u64) {
        if matches!(&self.pc_bridge, Some((g, _)) if *g == gen) {
            self.pc_bridge = None;
        }
    }
    pub fn pc_bridge_online(&self) -> bool {
        self.pc_bridge.is_some()
    }
    pub fn executor_online(&self, target: &str) -> bool {
        if target == "pc" {
            self.pc_bridge_online()
        } else {
            self.agent_online()
        }
    }
    pub fn session_target(&self, session_id: &str) -> Option<String> {
        self.sessions.get(session_id).map(|s| s.target.clone())
    }
    fn pc_tx(&self) -> Result<mpsc::Sender<Envelope>, ApiError> {
        self.pc_bridge
            .as_ref()
            .map(|(_, tx)| tx.clone())
            .ok_or_else(|| {
                ApiError::new(
                    "pty_pc_bridge_offline",
                    "Pont session PC hors ligne : PTY PC ConPTY indisponible, v5 et relay intacts",
                )
                .with_details(json!({ "stage": 8, "point": "8.2", "target": "pc" }))
            })
    }
    /// Envoie une commande a l'executant de la cible (agent VM ou
    /// pont PC), file bornee dans les deux cas.
    pub fn send_executor(&self, target: &str, env: Envelope) -> Result<(), ApiError> {
        if target == "pc" {
            let tx = self.pc_tx()?;
            tx.try_send(env).map_err(|e| match e {
                mpsc::error::TrySendError::Full(_) => {
                    ApiError::new("rate_limited", "File PTY PC vers pont pleine, reessayer")
                }
                mpsc::error::TrySendError::Closed(_) => ApiError::new(
                    "pty_pc_bridge_offline",
                    "Pont session PC deconnecte : PTY PC indisponible",
                ),
            })
        } else {
            self.send_agent(env)
        }
    }
    fn agent_tx(&self) -> Result<mpsc::Sender<Envelope>, ApiError> {
        self.agent
            .as_ref()
            .map(|(_, _, tx)| tx.clone())
            .ok_or_else(|| {
                ApiError::new(
                    "pty_agent_offline",
                    "Agent VM hors ligne : PTY Core indisponible, relay 8767/8768 conserve en fallback",
                )
            })
    }
    /// Envoie une commande a l'agent (file bornee). Pleine/fermee =
    /// erreur typee, jamais d'attente illimitee ni de perte silencieuse.
    pub fn send_agent(&self, env: Envelope) -> Result<(), ApiError> {
        let tx = self.agent_tx()?;
        tx.try_send(env).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => {
                ApiError::new("rate_limited", "File PTY vers agent pleine, reessayer")
            }
            mpsc::error::TrySendError::Closed(_) => ApiError::new(
                "pty_agent_offline",
                "Agent VM deconnecte : PTY Core indisponible, relay conserve",
            ),
        })
    }

    pub fn snapshot(&self) -> Value {
        let mut sessions: Vec<Value> = self
            .sessions
            .values()
            .map(|s| s.view(self.executor_online(&s.target)))
            .collect();
        sessions.sort_by(|a, b| {
            a["session_id"]
                .as_str()
                .unwrap_or("")
                .cmp(b["session_id"].as_str().unwrap_or(""))
        });
        json!({
            "sessions": sessions, "agent_online": self.agent_online(),
            "agent_client_id": self.agent_client_id(),
            "pc_bridge_online": self.pc_bridge_online(),
            "relay_fallback": "8767/8768_conserve", "shadow": true,
        })
    }
    pub fn health(&self) -> Value {
        json!({
            "agent_online": self.agent_online(),
            "agent_client_id": self.agent_client_id(),
            "pc_bridge_online": self.pc_bridge_online(),
            "pc_sessions": self.sessions.values().filter(|s| s.target == "pc" && s.state != "exited").count(),
            "sessions": self.sessions.values().filter(|s| s.state != "exited").count(),
            "sessions_total": self.sessions.len(),
            "relay_fallback": "8767/8768_conserve", "shadow": true,
        })
    }
    pub fn list(&self, owner: &str) -> Value {
        let mut sessions: Vec<Value> = self
            .sessions
            .values()
            .filter(|s| s.owner == owner)
            .map(|s| s.view(self.executor_online(&s.target)))
            .collect();
        sessions.sort_by(|a, b| {
            a["created_at"]
                .as_str()
                .unwrap_or("")
                .cmp(b["created_at"].as_str().unwrap_or(""))
        });
        json!({ "ok": true, "sessions": sessions, "agent_online": self.agent_online(),
            "agent_client_id": self.agent_client_id(),
            "pc_bridge_online": self.pc_bridge_online(), "shadow": true })
    }
    pub fn get(&self, owner: &str, session_id: &str) -> Result<Value, ApiError> {
        let s = self.owned(owner, session_id)?;
        Ok(
            json!({ "ok": true, "session": s.view(self.executor_online(&s.target)), "shadow": true }),
        )
    }
    pub fn scrollback(&self, owner: &str, session_id: &str) -> Result<Value, ApiError> {
        let s = self.owned(owner, session_id)?;
        Ok(json!({
            "ok": true, "session_id": s.id, "pty_seq": s.pty_seq,
            "data_b64": crate::chat::base64_encode(&s.scrollback),
            "bytes": s.scrollback.len(), "dropped": s.scrollback_dropped,
            "state": s.state, "shadow": true,
        }))
    }
    fn owned(&self, owner: &str, session_id: &str) -> Result<&Session, ApiError> {
        // Session d'autrui = introuvable (aucune fuite d'existence).
        self.sessions
            .get(session_id)
            .filter(|s| s.owner == owner)
            .ok_or_else(|| ApiError::new("not_found", "Session PTY inconnue"))
    }
    fn owned_mut(&mut self, owner: &str, session_id: &str) -> Result<&mut Session, ApiError> {
        self.sessions
            .get_mut(session_id)
            .filter(|s| s.owner == owner)
            .ok_or_else(|| ApiError::new("not_found", "Session PTY inconnue"))
    }

    /// Ouvre ou rattache. `conn_id`+`controller_tx` = connexion WSS du
    /// demandeur (file unicast sortie). Idempotent par (owner, id).
    pub fn begin_open(
        &mut self,
        owner: &str,
        session_id: Option<&str>,
        cols: u16,
        rows: u16,
        conn_id: u64,
        controller_tx: mpsc::Sender<Envelope>,
    ) -> Result<OpenPlan, ApiError> {
        self.begin_open_target(owner, session_id, "vm", cols, rows, conn_id, controller_tx)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn begin_open_target(
        &mut self,
        owner: &str,
        session_id: Option<&str>,
        target: &str,
        cols: u16,
        rows: u16,
        conn_id: u64,
        controller_tx: mpsc::Sender<Envelope>,
    ) -> Result<OpenPlan, ApiError> {
        if let Some(id) = session_id {
            if !valid_session_id(id) {
                return Err(ApiError::new(
                    "validation_failed",
                    "session_id invalide (8-64 caracteres [A-Za-z0-9_-])",
                ));
            }
            let executor_online = self.executor_online(target);
            if let Some(s) = self.sessions.get_mut(id) {
                if s.owner != owner {
                    return Err(ApiError::new("not_found", "Session PTY inconnue"));
                }
                if s.target != target {
                    return Err(ApiError::new(
                        "conflict",
                        "Session PTY existante sur une autre cible",
                    )
                    .with_details(json!({
                        "session_id": id, "reason": "target_mismatch",
                        "target": s.target,
                    })));
                }
                if s.state == "exited" {
                    return Err(ApiError::new(
                        "conflict",
                        "Session PTY terminee : ouvrir un nouvel id",
                    )
                    .with_details(json!({ "session_id": id, "exit_code": s.exit_code })));
                }
                if let Some((other_conn, _)) = &s.controller {
                    if *other_conn != conn_id {
                        return Err(ApiError::new(
                            "conflict",
                            "Session deja controlee par une autre connexion (un seul controleur)",
                        )
                        .with_details(json!({
                            "session_id": id, "reason": "single_controller",
                        })));
                    }
                }
                // Rattachement : meme shell, rejeu scrollback, resize si
                // les dimensions ont change pendant la deconnexion.
                let resized = s.cols != cols || s.rows != rows;
                s.cols = cols;
                s.rows = rows;
                s.controller = Some((conn_id, controller_tx));
                s.last_activity = Instant::now();
                let replay = s.replay_envelopes();
                let mut view = s.view(executor_online);
                view["reattached"] = json!(true);
                if resized && executor_online {
                    let env = Envelope::new(
                        Kind::Command,
                        "pty.resize",
                        CHANNEL,
                        "eve-core",
                        json!({ "session_id": id, "cols": cols, "rows": rows }),
                    );
                    let _ = self.send_executor(target, env);
                }
                return Ok(OpenPlan::Reattached { view, replay });
            }
        }
        // Nouvelle session : bornes avant tout spawn.
        let live = self
            .sessions
            .values()
            .filter(|s| s.state != "exited")
            .count();
        let mine = self
            .sessions
            .values()
            .filter(|s| s.owner == owner && s.state != "exited")
            .count();
        if live >= MAX_SESSIONS || mine >= MAX_SESSIONS_PER_OWNER {
            return Err(
                ApiError::new("rate_limited", "Trop de sessions PTY simultanees")
                    .with_details(json!({ "live": live, "mine": mine })),
            );
        }
        // Executant requis avant de creer l'etat (aucune session fantome).
        if target == "pc" {
            self.pc_tx()?;
        } else {
            self.agent_tx()?;
        }
        let id = session_id
            .map(|s| s.to_string())
            .unwrap_or_else(crate::protocol::new_ulid);
        let (resp_tx, resp_rx) = oneshot::channel();
        self.sessions.insert(
            id.clone(),
            Session {
                id: id.clone(),
                target: target.to_string(),
                owner: owner.to_string(),
                cols,
                rows,
                pid: None,
                state: "opening",
                exit_code: None,
                exit_reason: None,
                created_at: crate::protocol::now_iso(),
                ended_at: None,
                last_activity: Instant::now(),
                scrollback: Vec::new(),
                scrollback_dropped: 0,
                pty_seq: 0,
                output_bytes: 0,
                dropped_to_controller: 0,
                controller: Some((conn_id, controller_tx)),
                pending_controller: None,
                pending_open: Some(resp_tx),
            },
        );
        let env = Envelope::new(
            Kind::Command,
            "pty.open",
            CHANNEL,
            "eve-core",
            json!({
                "session_id": id, "target": target, "cols": cols, "rows": rows,
                "owner": owner,
            }),
        );
        Ok(OpenPlan::Forward {
            session_id: id,
            target: target.to_string(),
            env: Box::new(env),
            resp_rx,
        })
    }

    /// Envoi agent echoue ou timeout d'ouverture : la session reste en
    /// `opening` si l'agent a pu la recevoir (rattachement possible,
    /// aucun doublon) ; supprimee seulement si jamais envoyee.
    pub fn cancel_open(&mut self, session_id: &str, sent: bool) {
        if sent {
            if let Some(s) = self.sessions.get_mut(session_id) {
                s.pending_open = None;
            }
        } else {
            self.sessions.remove(session_id);
        }
    }

    fn check_controller(s: &Session, conn_id: u64) -> Result<(), ApiError> {
        match &s.controller {
            Some((c, _)) if *c == conn_id => Ok(()),
            Some(_) => Err(ApiError::new(
                "conflict",
                "Session controlee par une autre connexion (un seul controleur)",
            )
            .with_details(json!({ "reason": "single_controller" }))),
            None => Err(ApiError::new(
                "conflict",
                "Aucun controleur attache : rattacher via pty.open d'abord",
            )
            .with_details(json!({ "reason": "no_controller" }))),
        }
    }

    /// Entree clavier du controleur -> agent. Retourne la vue ack.
    pub fn input(
        &mut self,
        owner: &str,
        conn_id: u64,
        session_id: &str,
        data: &[u8],
    ) -> Result<Value, ApiError> {
        let target = {
            let s = self.owned_mut(owner, session_id)?;
            if s.state == "exited" {
                return Err(ApiError::new("conflict", "Session PTY terminee"));
            }
            Self::check_controller(s, conn_id)?;
            s.last_activity = Instant::now();
            s.target.clone()
        };
        let env = Envelope::new(
            Kind::Command,
            "pty.input",
            CHANNEL,
            "eve-core",
            json!({
                "session_id": session_id,
                "data_b64": crate::chat::base64_encode(data),
            }),
        );
        match self.send_executor(&target, env) {
            Ok(()) => Ok(json!({
                "ok": true, "session_id": session_id, "queued": true,
                "bytes": data.len(), "shadow": true,
            })),
            Err(e) if e.code == "rate_limited" => Ok(json!({
                "ok": true, "session_id": session_id, "queued": false,
                "dropped_bytes": data.len(), "reason": "executor_queue_full",
                "shadow": true,
            })),
            Err(e) => Err(e),
        }
    }

    pub fn resize(
        &mut self,
        owner: &str,
        conn_id: u64,
        session_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<Value, ApiError> {
        let target = {
            let s = self.owned_mut(owner, session_id)?;
            if s.state == "exited" {
                return Err(ApiError::new("conflict", "Session PTY terminee"));
            }
            Self::check_controller(s, conn_id)?;
            s.cols = cols;
            s.rows = rows;
            s.last_activity = Instant::now();
            s.target.clone()
        };
        let env = Envelope::new(
            Kind::Command,
            "pty.resize",
            CHANNEL,
            "eve-core",
            json!({ "session_id": session_id, "cols": cols, "rows": rows }),
        );
        self.send_executor(&target, env)?;
        Ok(json!({
            "ok": true, "session_id": session_id, "cols": cols, "rows": rows,
            "shadow": true,
        }))
    }

    /// Fermeture demandee par le proprietaire (controleur ou detache) :
    /// l'agent termine le groupe, `pty.exited` finalise. Idempotent.
    pub fn close(&mut self, owner: &str, session_id: &str) -> Result<Value, ApiError> {
        let (already, target) = {
            let s = self.owned_mut(owner, session_id)?;
            let already = if s.state == "exited" {
                true
            } else {
                s.state = "closing";
                s.last_activity = Instant::now();
                false
            };
            (already, s.target.clone())
        };
        if !already {
            let env = Envelope::new(
                Kind::Command,
                "pty.close",
                CHANNEL,
                "eve-core",
                json!({ "session_id": session_id, "reason": "dashboard_close" }),
            );
            // Executant hors ligne : ack honnete quand meme, la
            // session mourra avec lui ou a la reconnexion.
            let _ = self.send_executor(&target, env);
        }
        Ok(json!({
            "ok": true, "session_id": session_id, "closing": !already,
            "target": target,
            "agent_online": self.agent_online(),
            "executor_online": self.executor_online(&target), "shadow": true,
        }))
    }

    /// Connexion WSS fermee : detache le controleur, sessions vivantes
    /// conservees pour rattachement (timeout idle cote agent).
    pub fn detach_connection(&mut self, conn_id: u64) -> Vec<String> {
        let mut detached = Vec::new();
        for s in self.sessions.values_mut() {
            if matches!(&s.controller, Some((c, _)) if *c == conn_id) {
                s.controller = None;
                s.pending_controller = None;
                detached.push(s.id.clone());
            }
        }
        detached
    }

    // --- Evenements agent (executor_gate verifie par le transport) ---
    // Chaque handler retourne les evenements d'etat a publier sur le
    // hub (canal pty, sans contenu) ; la sortie part en unicast ici.

    pub fn on_opened(&mut self, payload: &Value) -> Vec<(String, Value)> {
        let id = payload
            .get("session_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let agent_online = self
            .session_target(&id)
            .map(|target| self.executor_online(&target))
            .unwrap_or(false);
        let Some(s) = self.sessions.get_mut(&id) else {
            return Vec::new();
        };
        s.pid = payload.get("pid").and_then(|v| v.as_i64());
        if let Some(cols) = payload.get("cols").and_then(|v| v.as_u64()) {
            s.cols = cols as u16;
        }
        if let Some(rows) = payload.get("rows").and_then(|v| v.as_u64()) {
            s.rows = rows as u16;
        }
        if s.state == "opening" {
            s.state = "open";
        }
        s.last_activity = Instant::now();
        let view = s.view(agent_online);
        if let Some(tx) = s.pending_open.take() {
            let _ = tx.send(Ok(json!({
                "ok": true, "session": view, "reattached": false, "shadow": true,
            })));
        }
        vec![(
            "pty.opened".into(),
            json!({ "session": view, "shadow": true }),
        )]
    }

    pub fn on_agent_error(&mut self, payload: &Value) -> Vec<(String, Value)> {
        let id = payload
            .get("session_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let err = payload
            .get("error")
            .cloned()
            .and_then(|v| serde_json::from_value::<ApiError>(v).ok())
            .unwrap_or_else(|| ApiError::new("internal", "Erreur PTY agent illisible"));
        let mut events = Vec::new();
        if let Some(mut s) = self.sessions.remove(&id) {
            if let Some(tx) = s.pending_open.take() {
                let _ = tx.send(Err(err.clone()));
            }
            events.push((
                "pty.error".into(),
                json!({
                    "session_id": id, "code": err.code, "shadow": true,
                }),
            ));
        }
        events
    }

    /// Sortie agent : anneau scrollback + unicast controleur. Doublon
    /// (pty_seq deja vu) jette, trou compte mais livre (jamais de blocage
    /// du flux), controleur lent detache sans perdre la session.
    /// Retourne (evenements etat, backpressure) : si la file
    /// controleur est pleine, le chunk est conserve et le transport
    /// met la lecture agent en pause (TCP) au lieu de detacher un
    /// controleur actif sur une rafale. Detachement slow_consumer
    /// seulement si la pause dure (voir detach_slow_controllers).
    pub fn on_output(&mut self, payload: &Value) -> (Vec<(String, Value)>, bool) {
        let id = payload
            .get("session_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let seq = payload.get("pty_seq").and_then(|v| v.as_u64()).unwrap_or(0);
        let data = payload
            .get("data_b64")
            .and_then(|v| v.as_str())
            .and_then(|raw| {
                if raw.is_empty() {
                    Some(Vec::new())
                } else {
                    crate::chat::base64_decode(raw).ok()
                }
            })
            .unwrap_or_default();
        if data.is_empty() || data.len() > MAX_OUTPUT_CHUNK {
            return (Vec::new(), false);
        }
        let Some(s) = self.sessions.get_mut(&id) else {
            return (Vec::new(), false);
        };
        if seq != 0 && seq <= s.pty_seq {
            return (Vec::new(), false); // doublon reconnexion/rejeu agent
        }
        s.pty_seq = seq;
        s.output_bytes += data.len() as u64;
        s.last_activity = Instant::now();
        s.push_scrollback(&data);
        let mut backpressure = false;
        if let Some((_, tx)) = &s.controller {
            let env = Envelope::new(
                Kind::Event,
                "pty.output",
                CHANNEL,
                "eve-core",
                json!({
                    "session_id": id, "pty_seq": seq,
                    "data_b64": crate::chat::base64_encode(&data),
                    "replay": false, "shadow": true,
                }),
            );
            if s.pending_controller.is_some() {
                // Le transport aurait du mettre la lecture en pause :
                // chunk deja en attente, celui-ci reste au scrollback.
                s.dropped_to_controller += data.len() as u64;
                backpressure = true;
            } else if tx.try_send(env.clone()).is_err() {
                s.pending_controller = Some(env);
                backpressure = true;
            }
        }
        (Vec::new(), backpressure)
    }

    /// Reessaie les chunks en attente ; true s'il en reste (pause
    /// lecture agent maintenue par le transport).
    pub fn flush_pending_controllers(&mut self) -> bool {
        let mut remaining = false;
        for s in self.sessions.values_mut() {
            if let Some(env) = &s.pending_controller {
                let sent = match &s.controller {
                    Some((_, tx)) => tx.try_send(env.clone()).is_ok(),
                    None => true,
                };
                if sent {
                    s.pending_controller = None;
                } else {
                    remaining = true;
                }
            }
        }
        remaining
    }

    /// Pause trop longue : detache les controleurs lents
    /// (slow_consumer), sessions + scrollback conserves.
    pub fn detach_slow_controllers(&mut self) -> Vec<(String, Value)> {
        let mut events = Vec::new();
        for s in self.sessions.values_mut() {
            if s.pending_controller.take().is_some() {
                if let Some((conn_id, _)) = s.controller.take() {
                    events.push((
                        "pty.controller_detached".into(),
                        json!({
                            "session_id": s.id, "reason": "slow_consumer",
                            "conn_id": conn_id, "shadow": true,
                        }),
                    ));
                }
            }
        }
        events
    }

    pub fn on_exited(&mut self, payload: &Value) -> Vec<(String, Value)> {
        let id = payload
            .get("session_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let agent_online = self
            .session_target(&id)
            .map(|target| self.executor_online(&target))
            .unwrap_or(false);
        let Some(s) = self.sessions.get_mut(&id) else {
            return Vec::new();
        };
        if s.state == "exited" {
            return Vec::new();
        }
        s.state = "exited";
        s.exit_code = payload.get("exit_code").and_then(|v| v.as_i64());
        s.exit_reason = payload
            .get("reason")
            .and_then(|v| v.as_str())
            .map(|r| r.to_string());
        s.ended_at = Some(Instant::now());
        s.last_activity = Instant::now();
        let view = s.view(agent_online);
        if let Some(tx) = s.pending_open.take() {
            let _ = tx.send(Err(ApiError::new(
                "conflict",
                "Session PTY terminee pendant l'ouverture",
            )
            .with_details(json!({ "session_id": id, "exit_code": s.exit_code }))));
        }
        // Unicast controleur + evenement hub (etat seul, sans contenu).
        if let Some((_, tx)) = &s.controller {
            let env = Envelope::new(
                Kind::Event,
                "pty.exited",
                CHANNEL,
                "eve-core",
                json!({ "session": view, "shadow": true }),
            );
            let _ = tx.try_send(env);
        }
        vec![(
            "pty.exited".into(),
            json!({ "session": view, "shadow": true }),
        )]
    }

    /// Annonce agent a la (re)connexion : adopte les sessions inconnues
    /// (Core redemarre, shells survivants), reconcilie les sessions que
    /// l'agent ne connait plus (mortes avec l'ancien agent).
    pub fn on_announce(&mut self, payload: &Value) -> Vec<(String, Value)> {
        let announced: Vec<Value> = payload
            .get("sessions")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let mut seen: Vec<String> = Vec::new();
        for item in &announced {
            let Some(id) = item.get("session_id").and_then(|v| v.as_str()) else {
                continue;
            };
            if !valid_session_id(id) {
                continue;
            }
            seen.push(id.to_string());
            let owner = item
                .get("owner")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            match self.sessions.get_mut(id) {
                Some(s) => {
                    s.pid = item.get("pid").and_then(|v| v.as_i64()).or(s.pid);
                    if s.state == "opening" {
                        s.state = "open";
                        let view = s.view(true);
                        if let Some(tx) = s.pending_open.take() {
                            let _ = tx.send(Ok(json!({
                                "ok": true, "session": view,
                                "reattached": true, "shadow": true,
                            })));
                        }
                    }
                    s.last_activity = Instant::now();
                }
                None => {
                    if owner.is_empty() || self.sessions.len() >= MAX_SESSIONS * 2 {
                        continue;
                    }
                    self.sessions.insert(
                        id.to_string(),
                        Session {
                            id: id.to_string(),
                            target: "vm".to_string(),
                            owner,
                            cols: item.get("cols").and_then(|v| v.as_u64()).unwrap_or(80) as u16,
                            rows: item.get("rows").and_then(|v| v.as_u64()).unwrap_or(24) as u16,
                            pid: item.get("pid").and_then(|v| v.as_i64()),
                            state: "open",
                            exit_code: None,
                            exit_reason: None,
                            created_at: crate::protocol::now_iso(),
                            ended_at: None,
                            last_activity: Instant::now(),
                            scrollback: Vec::new(),
                            scrollback_dropped: 0,
                            pty_seq: item.get("pty_seq").and_then(|v| v.as_u64()).unwrap_or(0),
                            output_bytes: 0,
                            dropped_to_controller: 0,
                            controller: None,
                            pending_controller: None,
                            pending_open: None,
                        },
                    );
                }
            }
        }
        // Sessions vivantes absentes de l'annonce : mortes cote agent.
        let mut events = Vec::new();
        for s in self.sessions.values_mut() {
            // Cible PC exclue : l'annonce agent VM ne connait pas les
            // sessions ConPTY du pont, elle ne doit pas les tuer.
            if s.target == "vm" && s.state != "exited" && !seen.contains(&s.id) {
                s.state = "exited";
                s.exit_reason = Some("agent_sans_session".into());
                s.ended_at = Some(Instant::now());
                if let Some(tx) = s.pending_open.take() {
                    let _ = tx.send(Err(ApiError::new(
                        "pty_agent_offline",
                        "Session absente de l'annonce agent apres reconnexion",
                    )));
                }
                let view = s.view(true);
                if let Some((_, tx)) = &s.controller {
                    let env = Envelope::new(
                        Kind::Event,
                        "pty.exited",
                        CHANNEL,
                        "eve-core",
                        json!({ "session": view, "shadow": true }),
                    );
                    let _ = tx.try_send(env);
                }
                events.push((
                    "pty.exited".into(),
                    json!({ "session": view, "shadow": true }),
                ));
            }
        }
        events.push((
            "pty.agent_online".into(),
            json!({
                "agent_online": true, "sessions": seen.len(), "shadow": true,
            }),
        ));
        events
    }

    /// Scrollback pousse par l'agent apres annonce (adoption) : remplace
    /// l'anneau seulement s'il est au moins aussi recent (anti-doublon).
    pub fn on_scrollback(&mut self, payload: &Value) -> Vec<(String, Value)> {
        let id = payload
            .get("session_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let seq = payload.get("pty_seq").and_then(|v| v.as_u64()).unwrap_or(0);
        let data = payload
            .get("data_b64")
            .and_then(|v| v.as_str())
            .and_then(|raw| {
                if raw.is_empty() {
                    Some(Vec::new())
                } else {
                    crate::chat::base64_decode(raw).ok()
                }
            })
            .unwrap_or_default();
        if data.len() > MAX_OUTPUT_CHUNK {
            return Vec::new();
        }
        if let Some(s) = self.sessions.get_mut(&id) {
            // Premier chunk d'une serie : payload.reset=true si l'anneau
            // Core est vide ou plus vieux que le scrollback agent.
            let reset = payload
                .get("reset")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if reset && (s.scrollback.is_empty() || seq >= s.pty_seq) {
                s.scrollback.clear();
                s.scrollback_dropped = payload.get("dropped").and_then(|v| v.as_u64()).unwrap_or(0);
            }
            if seq >= s.pty_seq {
                s.push_scrollback(&data);
                if payload
                    .get("final")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                {
                    s.pty_seq = seq;
                }
            }
        }
        Vec::new()
    }

    /// Purge tombstones expires (tick transport 1 s).
    pub fn tick(&mut self) -> usize {
        let before = self.sessions.len();
        self.sessions.retain(|_, s| {
            s.state != "exited" || s.ended_at.is_some_and(|at| at.elapsed() < TOMBSTONE_TTL)
        });
        before - self.sessions.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn principal(kind: &str, scopes: &[&str]) -> Principal {
        Principal {
            client_id: kind.into(),
            kind: kind.into(),
            scopes: scopes.iter().map(|s| s.to_string()).collect(),
        }
    }
    fn peer() -> SocketAddr {
        "127.0.0.1:50000".parse().unwrap()
    }
    fn broker_with_agent() -> (PtyBroker, mpsc::Receiver<Envelope>) {
        let mut b = PtyBroker::default();
        let (_gen, rx) = b.register_agent("agent-vm");
        (b, rx)
    }

    #[test]
    fn portes_scopes_iphone_agent_tls() {
        let dash = principal("dashboard-pc", &["pty:read", "pty:write"]);
        let iphone = principal("iphone", &["pty:read", "pty:write", "pty:execute"]);
        let vm = principal("agent-vm", &["pty:execute"]);
        let none = principal("dashboard-pc", &[]);
        assert!(read_gate(&dash).is_ok());
        assert!(write_gate(&dash, peer(), true).is_ok());
        // iPhone aucun acces meme scopes fuites.
        assert_eq!(
            read_gate(&iphone).unwrap_err().details["reason"],
            "iphone_aucun_acces_pty"
        );
        assert_eq!(
            write_gate(&iphone, peer(), true).unwrap_err().code,
            "forbidden_scope"
        );
        assert_eq!(executor_gate(&iphone).unwrap_err().code, "forbidden_scope");
        // Agent execute, ne lit/n'ouvre pas ; dashboard n'execute pas.
        assert!(executor_gate(&vm).is_ok());
        assert!(read_gate(&vm).is_err());
        assert!(write_gate(&vm, peer(), true).is_err());
        assert!(executor_gate(&dash).is_err());
        // Sans scope / sans TLS hors loopback.
        assert_eq!(read_gate(&none).unwrap_err().code, "forbidden_scope");
        let tailnet: SocketAddr = std::net::SocketAddr::from(([100, 100, 1, 1], 50000));
        assert_eq!(
            write_gate(&dash, tailnet, false).unwrap_err().details["reason"],
            "write_loopback_only_tls_pending"
        );
        assert!(write_gate(&dash, tailnet, true).is_ok());
    }

    #[test]
    fn validation_dims_id_target_input() {
        assert_eq!(parse_dims(&json!({})).unwrap(), (80, 24));
        assert!(parse_dims(&json!({"cols": 19, "rows": 24})).is_err());
        assert!(parse_dims(&json!({"cols": 80, "rows": 101})).is_err());
        assert!(valid_session_id("01JXYZ-abc_123"));
        assert!(!valid_session_id("court"));
        assert!(!valid_session_id("../etc/passwd"));
        assert_eq!(parse_target(&json!({})).unwrap(), "vm");
        assert_eq!(parse_target(&json!({"target": "pc"})).unwrap(), "pc");
        assert!(parse_target(&json!({"target": "mars"})).is_err());
        assert_eq!(decode_input(&json!({"data_b64": "bHMK"})).unwrap(), b"ls\n");
        assert!(decode_input(&json!({"data_b64": ""})).is_err());
        assert!(decode_input(&json!({"data_b64": "!!!"})).is_err());
        assert!(decode_input(&json!({})).is_err());
    }

    #[tokio::test]
    async fn open_forward_opened_reattach_sans_doublon() {
        let (mut b, mut agent_rx) = broker_with_agent();
        let (tx, mut ctrl_rx) = mpsc::channel(CONTROLLER_QUEUE);
        let plan = b
            .begin_open(
                "dashboard-pc",
                Some("session-test-1"),
                100,
                30,
                1,
                tx.clone(),
            )
            .unwrap();
        let resp_rx = match plan {
            OpenPlan::Forward { env, resp_rx, .. } => {
                b.send_agent(*env).unwrap();
                resp_rx
            }
            OpenPlan::Reattached { .. } => panic!("premier open = forward"),
        };
        let forwarded = agent_rx.recv().await.unwrap();
        assert_eq!(forwarded.typ, "pty.open");
        assert_eq!(forwarded.payload["owner"], "dashboard-pc");
        b.on_opened(&json!({
            "session_id": "session-test-1", "pid": 4242, "cols": 100, "rows": 30,
        }));
        let resp = resp_rx.await.unwrap().unwrap();
        assert_eq!(resp["session"]["pid"], 4242);
        // Sortie : unicast controleur + scrollback.
        let (_, bp) = b.on_output(&json!({
            "session_id": "session-test-1", "pty_seq": 1,
            "data_b64": crate::chat::base64_encode(b"bonjour\r\n"),
        }));
        assert!(!bp);
        let out = ctrl_rx.recv().await.unwrap();
        assert_eq!(out.typ, "pty.output");
        // Doublon seq : jete, rien de plus au controleur.
        let (_, bp) = b.on_output(&json!({
            "session_id": "session-test-1", "pty_seq": 1,
            "data_b64": crate::chat::base64_encode(b"bonjour\r\n"),
        }));
        assert!(!bp);
        assert!(ctrl_rx.try_recv().is_err());
        // Autre connexion : conflit controleur unique.
        let (tx2, _rx2) = mpsc::channel(CONTROLLER_QUEUE);
        let err = b
            .begin_open("dashboard-pc", Some("session-test-1"), 100, 30, 2, tx2)
            .err()
            .unwrap();
        assert_eq!(err.details["reason"], "single_controller");
        // Deconnexion puis rattachement : meme session, rejeu, aucun
        // second pty.open vers l'agent.
        assert_eq!(b.detach_connection(1).len(), 1);
        let (tx3, _rx3) = mpsc::channel(CONTROLLER_QUEUE);
        match b
            .begin_open("dashboard-pc", Some("session-test-1"), 100, 30, 3, tx3)
            .unwrap()
        {
            OpenPlan::Reattached { view, replay } => {
                assert_eq!(view["reattached"], true);
                assert_eq!(view["pid"], 4242);
                assert_eq!(replay.len(), 1);
                assert_eq!(
                    crate::chat::base64_decode(replay[0].payload["data_b64"].as_str().unwrap())
                        .unwrap(),
                    b"bonjour\r\n"
                );
            }
            OpenPlan::Forward { .. } => panic!("rattachement attendu, pas de doublon"),
        }
        assert!(agent_rx.try_recv().is_err());
        // Autre proprietaire : introuvable.
        let (tx4, _rx4) = mpsc::channel(CONTROLLER_QUEUE);
        assert_eq!(
            b.begin_open("autre", Some("session-test-1"), 80, 24, 4, tx4)
                .err()
                .unwrap()
                .code,
            "not_found"
        );
    }

    #[tokio::test]
    async fn open_sans_agent_refuse_sans_fantome() {
        let mut b = PtyBroker::default();
        let (tx, _rx) = mpsc::channel(CONTROLLER_QUEUE);
        let err = b
            .begin_open("dashboard-pc", Some("session-test-2"), 80, 24, 1, tx)
            .err()
            .unwrap();
        assert_eq!(err.code, "pty_agent_offline");
        assert_eq!(b.snapshot()["sessions"].as_array().unwrap().len(), 0);
    }

    #[tokio::test]
    async fn controleur_lent_backpressure_puis_detache_session_survit() {
        let (mut b, _agent_rx) = broker_with_agent();
        let (tx, mut ctrl_rx) = mpsc::channel(1);
        let _ = b
            .begin_open("dashboard-pc", Some("session-test-3"), 80, 24, 1, tx)
            .unwrap();
        b.on_opened(&json!({"session_id": "session-test-3", "pid": 7}));
        let (_, bp) = b.on_output(&json!({
            "session_id": "session-test-3", "pty_seq": 1,
            "data_b64": crate::chat::base64_encode(b"x"),
        }));
        assert!(!bp);
        // File pleine (1) : backpressure, controleur toujours attache.
        let (_, bp) = b.on_output(&json!({
            "session_id": "session-test-3", "pty_seq": 2,
            "data_b64": crate::chat::base64_encode(b"y"),
        }));
        assert!(bp);
        assert!(b.flush_pending_controllers());
        // Le controleur draine : le chunk en attente part, aucun detache.
        let _ = ctrl_rx.recv().await.unwrap();
        assert!(!b.flush_pending_controllers());
        let out = ctrl_rx.recv().await.unwrap();
        assert_eq!(
            crate::chat::base64_decode(out.payload["data_b64"].as_str().unwrap()).unwrap(),
            b"y"
        );
        // Pause qui dure : detachement slow_consumer, session survit.
        let _ = b.on_output(&json!({
            "session_id": "session-test-3", "pty_seq": 3,
            "data_b64": crate::chat::base64_encode(b"z"),
        }));
        let (_, bp) = b.on_output(&json!({
            "session_id": "session-test-3", "pty_seq": 4,
            "data_b64": crate::chat::base64_encode(b"w"),
        }));
        assert!(bp);
        let events = b.detach_slow_controllers();
        assert_eq!(events[0].0, "pty.controller_detached");
        assert_eq!(events[0].1["reason"], "slow_consumer");
        let view = b.get("dashboard-pc", "session-test-3").unwrap();
        assert_eq!(view["session"]["controller_attached"], false);
        assert_eq!(view["session"]["state"], "open");
        // Scrollback complet malgre le detachement.
        let sb = b.scrollback("dashboard-pc", "session-test-3").unwrap();
        assert_eq!(
            crate::chat::base64_decode(sb["data_b64"].as_str().unwrap()).unwrap(),
            b"xyzw"
        );
    }

    #[tokio::test]
    async fn announce_adopte_et_reconcilie() {
        let (mut b, _agent_rx) = broker_with_agent();
        let (tx, _rx) = mpsc::channel(CONTROLLER_QUEUE);
        let _ = b
            .begin_open("dashboard-pc", Some("session-vivante"), 80, 24, 1, tx)
            .unwrap();
        b.on_opened(&json!({"session_id": "session-vivante", "pid": 11}));
        // Reconnexion agent : annonce une session inconnue (adoption,
        // Core redemarre) et omet la vivante (morte avec l'ancien agent).
        let events = b.on_announce(&json!({"sessions": [{
            "session_id": "session-adoptee", "owner": "dashboard-pc",
            "pid": 99, "cols": 120, "rows": 40, "pty_seq": 5,
        }]}));
        assert!(events.iter().any(|(t, _)| t == "pty.exited"));
        let adopted = b.get("dashboard-pc", "session-adoptee").unwrap();
        assert_eq!(adopted["session"]["pid"], 99);
        assert_eq!(adopted["session"]["state"], "open");
        let dead = b.get("dashboard-pc", "session-vivante").unwrap();
        assert_eq!(dead["session"]["state"], "exited");
        assert_eq!(dead["session"]["exit_reason"], "agent_sans_session");
        // Scrollback d'adoption puis rattachement avec rejeu.
        b.on_scrollback(&json!({
            "session_id": "session-adoptee", "pty_seq": 5, "reset": true,
            "final": true, "dropped": 0,
            "data_b64": crate::chat::base64_encode(b"ancien prompt$ "),
        }));
        let (tx2, _rx2) = mpsc::channel(CONTROLLER_QUEUE);
        match b
            .begin_open("dashboard-pc", Some("session-adoptee"), 120, 40, 2, tx2)
            .unwrap()
        {
            OpenPlan::Reattached { replay, .. } => assert_eq!(replay.len(), 1),
            OpenPlan::Forward { .. } => panic!("adoption = rattachement"),
        }
    }

    #[tokio::test]
    async fn input_resize_close_controleur_seul() {
        let (mut b, mut agent_rx) = broker_with_agent();
        let (tx, _rx) = mpsc::channel(CONTROLLER_QUEUE);
        let _ = b
            .begin_open("dashboard-pc", Some("session-test-4"), 80, 24, 1, tx)
            .unwrap();
        // Consommer le forward open si envoye (begin_open ne l'envoie pas).
        b.on_opened(&json!({"session_id": "session-test-4", "pid": 3}));
        assert!(b
            .input("dashboard-pc", 2, "session-test-4", b"ls\n")
            .is_err());
        let ack = b
            .input("dashboard-pc", 1, "session-test-4", b"ls\n")
            .unwrap();
        assert_eq!(ack["queued"], true);
        let env = agent_rx.recv().await.unwrap();
        assert_eq!(env.typ, "pty.input");
        assert_eq!(
            crate::chat::base64_decode(env.payload["data_b64"].as_str().unwrap()).unwrap(),
            b"ls\n"
        );
        b.resize("dashboard-pc", 1, "session-test-4", 132, 43)
            .unwrap();
        assert_eq!(agent_rx.recv().await.unwrap().typ, "pty.resize");
        b.close("dashboard-pc", "session-test-4").unwrap();
        assert_eq!(agent_rx.recv().await.unwrap().typ, "pty.close");
        let events = b.on_exited(&json!({
            "session_id": "session-test-4", "exit_code": 0, "reason": "dashboard_close",
        }));
        assert_eq!(events[0].0, "pty.exited");
        // Close idempotent, open meme id refuse (nouvel id requis).
        assert_eq!(
            b.close("dashboard-pc", "session-test-4").unwrap()["closing"],
            false
        );
        let (tx2, _rx2) = mpsc::channel(CONTROLLER_QUEUE);
        assert_eq!(
            b.begin_open("dashboard-pc", Some("session-test-4"), 80, 24, 2, tx2)
                .err()
                .unwrap()
                .code,
            "conflict"
        );
    }
    #[tokio::test]
    async fn cible_pc_routee_vers_pont_et_annonce_vm_preserve() {
        // Sans pont enregistre : refus type, aucune session fantome.
        let mut b = PtyBroker::default();
        let (tx, _rx) = mpsc::channel(64);
        let err = b
            .begin_open_target(
                "dashboard-pc",
                Some("session-pc-1"),
                "pc",
                100,
                30,
                1,
                tx.clone(),
            )
            .err()
            .expect("pont absent refuse");
        assert_eq!(err.code, "pty_pc_bridge_offline");
        assert!(b.list("dashboard-pc")["sessions"]
            .as_array()
            .unwrap()
            .is_empty());

        let (_gen, mut pc_rx) = b.register_pc_bridge();
        assert!(b.pc_bridge_online());
        let plan = b
            .begin_open_target("dashboard-pc", Some("session-pc-1"), "pc", 100, 30, 1, tx)
            .unwrap();
        let OpenPlan::Forward {
            target,
            env,
            resp_rx,
            ..
        } = plan
        else {
            panic!("forward pont attendu");
        };
        assert_eq!(target, "pc");
        assert_eq!(env.payload["target"], "pc");
        b.send_executor(&target, *env).unwrap();
        assert_eq!(pc_rx.recv().await.unwrap().typ, "pty.open");
        // Le pont confirme : vue cible pc, scrollback/output communs.
        b.on_opened(&json!({"session_id": "session-pc-1", "pid": 4242, "cols": 100, "rows": 30}));
        let opened = resp_rx.await.unwrap().unwrap();
        assert_eq!(opened["session"]["target"], "pc");
        assert_eq!(opened["session"]["pid"], 4242);
        b.input("dashboard-pc", 1, "session-pc-1", b"echo ok\r\n")
            .unwrap();
        assert_eq!(pc_rx.recv().await.unwrap().typ, "pty.input");
        b.resize("dashboard-pc", 1, "session-pc-1", 132, 43)
            .unwrap();
        let resize = pc_rx.recv().await.unwrap();
        assert_eq!(resize.typ, "pty.resize");
        assert_eq!(resize.payload["cols"], 132);
        // Rattachement meme cible ok, autre cible refusee.
        let (tx2, _rx2) = mpsc::channel(64);
        assert!(b
            .begin_open_target("dashboard-pc", Some("session-pc-1"), "vm", 80, 24, 1, tx2)
            .is_err());
        // Annonce agent VM vide : la session PC survit.
        b.on_announce(&json!({"sessions": []}));
        let view = b.get("dashboard-pc", "session-pc-1").unwrap();
        assert_eq!(view["session"]["state"], "open");
        assert_eq!(view["session"]["target"], "pc");
        // Fermeture routee pont.
        b.close("dashboard-pc", "session-pc-1").unwrap();
        assert_eq!(pc_rx.recv().await.unwrap().typ, "pty.close");
    }
}
