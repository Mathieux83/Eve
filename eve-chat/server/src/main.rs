//! eve-chat-server — serveur WebSocket Eve Chat v2.
//!
//! Écoute sur EVE_CHAT_BIND (défaut local 127.0.0.1:8765 ; poser
//! l'IP Tailscale du PC pour l'accès distant), authentifie par
//! token, persiste chaque message
//! dans chat.jsonl et rediffuse aux autres pairs connectés.

use eve_chat_common::{
    agent_name, bearer_token_ok, bind_error_retryable, chat_log_path, env_token, eve_commands_path,
    eve_info_path, eve_system_path, log_file_configured, resolve_bind, server_log_path,
    status_path, token_candidate_paths, token_path, user_name, BindRetry, Envelope, Msg,
    STATUS_PENDING,
};
use futures_util::{SinkExt, StreamExt};
use rand::RngCore;
use std::collections::HashMap;
use std::io::Write;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::Message;

const HISTORY_SEND: usize = 100;
const HISTORY_KEEP: usize = 5000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Client,
    Bridge,
}

impl Role {
    /// Attribution par role : noms configures EVE_USER_NAME /
    /// EVE_AGENT_NAME (defauts generiques `user` / `agent`),
    /// jamais le payload du client.
    fn sender_name<'a>(&self, user: &'a str, agent: &'a str) -> &'a str {
        match self {
            Role::Client => user,
            Role::Bridge => agent,
        }
    }
}

/// Événement interne diffusé à toutes les connexions.
/// `sender == 0` signifie « pour tout le monde » (présence).
/// Cible d'une diffusion interne (F3a) : `All` = comportement historique
/// (msg/typing/presence), `Role` = un role seulement (requetes vers les
/// bridges), `Conn` = une connexion precise (resultat vers l'emettrice).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FanoutTarget {
    All,
    Role(Role),
    Conn(u64),
}

#[derive(Clone)]
struct Fanout {
    sender: u64,
    target: FanoutTarget,
    json: String,
}

/// Une connexion recoit-elle cette diffusion ? L'emetteur ne recoit
/// jamais son propre echo ; la cible filtre ensuite par role/connexion.
fn fanout_visible(fan: &Fanout, conn_id: u64, role: Role) -> bool {
    if fan.sender == conn_id {
        return false;
    }
    match fan.target {
        FanoutTarget::All => true,
        FanoutTarget::Role(r) => r == role,
        FanoutTarget::Conn(id) => id == conn_id,
    }
}

/// Borne de trame eve_file_write cote serveur. Le bridge borne le
/// contenu a 512 Kio (524 288 octets), mais le pire cas echappe est
/// bien plus gros : un contenu de caracteres de controle est echappe
/// en \uXXXX (6 octets par caractere) par serde_json, soit
/// 524 288 * 6 = 3 145 728 octets, plus ~140 octets d'enveloppe
/// (id, path_key, base_sha256) = 3 145 868 octets. La borne de
/// 4 Mio (4 194 304) couvre ce pire cas legal avec marge ; une
/// borne de 1 Mio droppait silencieusement un contenu legal.
const EVE_FILE_WRITE_MAX_FRAME: usize = 4 * 1024 * 1024;

/// Borne symetrique des resultats eve_file_write_result relayes
/// (le bridge borne deja ; defense en profondeur cote serveur).
const EVE_FILE_WRITE_RESULT_MAX_FRAME: usize = 4 * 1024 * 1024;

/// Borne du snapshot eve_info serialise accepte (les 7 fichiers de
/// configuration legitimes depassent largement 64 Kio).
const EVE_INFO_MAX_SERIALIZED: usize = 4 * 1024 * 1024;

/// Nombre maximal de demandes d'ecriture en attente de resultat.
const EVE_FILE_WRITE_MAX_PENDING: usize = 128;

/// Une trame eve_file_write doit-elle etre relayee ? Seul le role
/// client (l'app) emet des demandes ; un bridge emetteur est ignore,
/// et une trame trop grosse est refusee avant relais.
fn eve_file_write_relay_allowed(role: Role, frame_len: usize) -> bool {
    role == Role::Client && frame_len <= EVE_FILE_WRITE_MAX_FRAME
}

/// Un resultat eve_file_write_result doit-il etre relaye ? Seul le
/// role bridge emet des resultats ; un resultat trop gros n'est
/// jamais relaye tel quel.
fn eve_file_write_result_relay_allowed(role: Role, frame_len: usize) -> bool {
    role == Role::Bridge && frame_len <= EVE_FILE_WRITE_RESULT_MAX_FRAME
}

/// Resultat d'erreur synthetique (refus explicite du serveur).
fn eve_file_write_error_json(id: &str, error: &str) -> String {
    let env = Envelope::EveFileWriteResult {
        id: id.to_string(),
        status: "error".to_string(),
        new_sha256: None,
        mtime: None,
        backup_name: None,
        current_content: None,
        current_sha256: None,
        current_truncated: None,
        error: Some(error.to_string()),
    };
    serde_json::to_string(&env).unwrap_or_else(|_| "{}".to_string())
}

/// Diffusion d'un refus explicite : sender 0 (serveur) pour que la
/// connexion emettrice recoive son erreur (sender == conn_id serait
/// filtre comme echo), cible Conn pour qu'elle seule la recoive.
fn eve_file_write_error_fanout(conn_id: u64, id: &str, error: &str) -> Fanout {
    Fanout {
        sender: 0,
        target: FanoutTarget::Conn(conn_id),
        json: eve_file_write_error_json(id, error),
    }
}

/// Extrait l'id d'une trame eve_file_write illisible en enveloppe
/// (chemin refus explicite des trames trop grosses). None si la
/// trame n'est pas une eve_file_write ou si l'id est absent/vide.
fn extract_eve_file_write_id(text: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    if value.get("type").and_then(|t| t.as_str()) != Some("eve_file_write") {
        return None;
    }
    value
        .get("id")
        .and_then(|id| id.as_str())
        .filter(|id| !id.is_empty())
        .map(|id| id.to_string())
}

/// Issue de l'enregistrement d'une demande dans pending_writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingWriteOutcome {
    Tracked,
    Duplicate,
    Full,
}

/// Enregistre une demande en attente. Un id deja en attente n'est
/// jamais ecrase (l'emettrice suivie reste la premiere) ; le plafond
/// refuse explicitement au lieu de dropper en silence.
fn register_pending_write(
    pending: &mut HashMap<String, u64>,
    id: &str,
    conn_id: u64,
) -> PendingWriteOutcome {
    if pending.contains_key(id) {
        return PendingWriteOutcome::Duplicate;
    }
    if pending.len() >= EVE_FILE_WRITE_MAX_PENDING {
        return PendingWriteOutcome::Full;
    }
    pending.insert(id.to_string(), conn_id);
    PendingWriteOutcome::Tracked
}

/// Action serveur sur une trame eve_file_write recue.
enum EveFileWriteAction {
    /// Relayer aux bridges (demande suivie dans pending_writes).
    Relay,
    /// Refus explicite : diffuser ce resultat error a l'emettrice.
    Error(Fanout),
    /// Ignorer (role non client).
    Ignore,
}

fn eve_file_write_action(
    role: Role,
    frame_len: usize,
    id: &str,
    conn_id: u64,
    pending: &mut HashMap<String, u64>,
) -> EveFileWriteAction {
    if role != Role::Client {
        return EveFileWriteAction::Ignore;
    }
    if !eve_file_write_relay_allowed(role, frame_len) {
        return EveFileWriteAction::Error(eve_file_write_error_fanout(
            conn_id,
            id,
            "trame trop grosse",
        ));
    }
    match register_pending_write(pending, id, conn_id) {
        PendingWriteOutcome::Tracked => EveFileWriteAction::Relay,
        PendingWriteOutcome::Duplicate => EveFileWriteAction::Error(eve_file_write_error_fanout(
            conn_id,
            id,
            "id deja en attente",
        )),
        PendingWriteOutcome::Full => EveFileWriteAction::Error(eve_file_write_error_fanout(
            conn_id,
            id,
            "trop de demandes en attente",
        )),
    }
}

/// Action serveur sur un resultat eve_file_write_result recu.
/// "pending" (demande en file cote bridge) est relaye sans
/// consommer le suivi : le resultat final doit encore suivre.
/// "ok", "conflict", "error" et le refus oversize consomment.
enum EveFileWriteResultAction {
    /// Relayer le resultat a la cible (emettrice suivie).
    Relay(FanoutTarget),
    /// Resultat trop gros : ne pas relayer tel quel ; erreur
    /// synthetique a l'emettrice suivie si elle existe.
    Oversize(Option<Fanout>),
    /// Ignorer (role non bridge ou id inconnu).
    Ignore,
}

fn eve_file_write_result_action(
    role: Role,
    frame_len: usize,
    id: &str,
    status: &str,
    _conn_id: u64,
    pending: &mut HashMap<String, u64>,
) -> EveFileWriteResultAction {
    if role != Role::Bridge {
        return EveFileWriteResultAction::Ignore;
    }
    if !eve_file_write_result_relay_allowed(role, frame_len) {
        let error = pending
            .remove(id)
            .map(|conn| eve_file_write_error_fanout(conn, id, "resultat trop gros"));
        return EveFileWriteResultAction::Oversize(error);
    }
    match eve_file_write_result_target(pending, id) {
        Some(target) => {
            if status != STATUS_PENDING {
                pending.remove(id);
            }
            EveFileWriteResultAction::Relay(target)
        }
        None => EveFileWriteResultAction::Ignore,
    }
}

/// Garde du snapshot eve_info : objet JSON, schema == 1, taille
/// serialisee bornee (miroir de la garde eve_system).
fn eve_info_valide(info: &serde_json::Value) -> bool {
    if !info.is_object() {
        return false;
    }
    if info.get("schema").and_then(|s| s.as_u64()) != Some(1) {
        return false;
    }
    serde_json::to_string(info)
        .map(|s| s.len() <= EVE_INFO_MAX_SERIALIZED)
        .unwrap_or(false)
}

/// Le bras EveInfo persiste-t-il ce snapshot ? Bridge seul et garde
/// eve_info_valide ; tout rejet est ignore (log sans contenu).
fn eve_info_persist_allowed(role: Role, info: &serde_json::Value) -> bool {
    role == Role::Bridge && eve_info_valide(info)
}

/// Cible du resultat d'une ecriture : la connexion emettrice suivie
/// par id. Id inconnu (emettrice partie, id forge) : aucun relais —
/// le contenu d'un resultat "conflict" ne fuit vers aucun autre client.
fn eve_file_write_result_target(pending: &HashMap<String, u64>, id: &str) -> Option<FanoutTarget> {
    pending.get(id).map(|conn| FanoutTarget::Conn(*conn))
}

/// Borne de trame eve_command cote serveur (meme borne que F3a :
/// defense en profondeur ; une commande legitime fait quelques
/// centaines d'octets).
const EVE_COMMAND_MAX_FRAME: usize = 4 * 1024 * 1024;

/// Borne symetrique des resultats eve_command_result relayes
/// (le bridge plafonne stdout a 16 Kio et stderr a 4 Kio).
const EVE_COMMAND_RESULT_MAX_FRAME: usize = 4 * 1024 * 1024;

/// Nombre maximal de commandes en attente de resultat.
const EVE_COMMAND_MAX_PENDING: usize = 128;

/// Lignes conservees dans l'historique eve-commands.jsonl (F3b).
const EVE_COMMANDS_HISTORY_KEEP: usize = 20;

/// Une commande en attente : connexion emettrice (cible du resultat)
/// et cmd d'origine (retrouvee par id pour l'historique).
#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingCommand {
    conn: u64,
    cmd: String,
}

/// Une trame eve_command doit-elle etre relayee ? Seul le role
/// client (l'app) emet des commandes ; un bridge emetteur est
/// ignore (frontiere de confiance F3b), et une trame trop grosse
/// est refusee avant relais.
fn eve_command_relay_allowed(role: Role, frame_len: usize) -> bool {
    role == Role::Client && frame_len <= EVE_COMMAND_MAX_FRAME
}

/// Un resultat eve_command_result doit-il etre relaye ? Seul le
/// role bridge emet des resultats ; un resultat trop gros n'est
/// jamais relaye tel quel.
fn eve_command_result_relay_allowed(role: Role, frame_len: usize) -> bool {
    role == Role::Bridge && frame_len <= EVE_COMMAND_RESULT_MAX_FRAME
}

/// Resultat d'erreur synthetique (refus explicite du serveur) :
/// exit -1, message repris dans error et stderr pour rester
/// explicite cote app quel que soit le champ affiche.
fn eve_command_error_json(id: &str, error: &str) -> String {
    let env = Envelope::EveCommandResult {
        id: id.to_string(),
        exit: Some(-1),
        stdout: String::new(),
        stderr: error.to_string(),
        duration_ms: 0,
        truncated: false,
        error: Some(error.to_string()),
    };
    serde_json::to_string(&env).unwrap_or_else(|_| "{}".to_string())
}

/// Diffusion d'un refus explicite : sender 0 (serveur) pour que la
/// connexion emettrice recoive son erreur, cible Conn pour qu'elle
/// seule la recoive.
fn eve_command_error_fanout(conn_id: u64, id: &str, error: &str) -> Fanout {
    Fanout {
        sender: 0,
        target: FanoutTarget::Conn(conn_id),
        json: eve_command_error_json(id, error),
    }
}

/// Extrait l'id d'une trame du type donne, illisible en enveloppe
/// (chemin refus explicite des trames trop grosses). None si la
/// trame n'est pas de ce type ou si l'id est absent/vide.
fn extract_typed_id(text: &str, expected_type: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    if value.get("type").and_then(|t| t.as_str()) != Some(expected_type) {
        return None;
    }
    value
        .get("id")
        .and_then(|id| id.as_str())
        .filter(|id| !id.is_empty())
        .map(|id| id.to_string())
}

fn extract_eve_command_id(text: &str) -> Option<String> {
    extract_typed_id(text, "eve_command")
}

fn extract_eve_command_result_id(text: &str) -> Option<String> {
    extract_typed_id(text, "eve_command_result")
}

/// Issue de l'enregistrement d'une commande dans pending_commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingCommandOutcome {
    Tracked,
    Duplicate,
    Full,
}

/// Enregistre une commande en attente. Un id deja en attente n'est
/// jamais ecrase (emettrice et cmd suivies restent les premieres) ;
/// le plafond refuse explicitement au lieu de dropper en silence.
fn register_pending_command(
    pending: &mut HashMap<String, PendingCommand>,
    id: &str,
    conn_id: u64,
    cmd: &str,
) -> PendingCommandOutcome {
    if pending.contains_key(id) {
        return PendingCommandOutcome::Duplicate;
    }
    if pending.len() >= EVE_COMMAND_MAX_PENDING {
        return PendingCommandOutcome::Full;
    }
    pending.insert(
        id.to_string(),
        PendingCommand {
            conn: conn_id,
            cmd: cmd.to_string(),
        },
    );
    PendingCommandOutcome::Tracked
}

/// Action serveur sur une trame eve_command recue.
enum EveCommandAction {
    /// Relayer aux bridges (commande suivie dans pending_commands).
    Relay,
    /// Refus explicite : diffuser ce resultat error a l'emettrice.
    Error(Fanout),
    /// Ignorer (role non client).
    Ignore,
}

fn eve_command_action(
    role: Role,
    frame_len: usize,
    id: &str,
    cmd: &str,
    conn_id: u64,
    pending: &mut HashMap<String, PendingCommand>,
) -> EveCommandAction {
    if role != Role::Client {
        return EveCommandAction::Ignore;
    }
    if !eve_command_relay_allowed(role, frame_len) {
        return EveCommandAction::Error(eve_command_error_fanout(conn_id, id, "trame trop grosse"));
    }
    match register_pending_command(pending, id, conn_id, cmd) {
        PendingCommandOutcome::Tracked => EveCommandAction::Relay,
        PendingCommandOutcome::Duplicate => {
            EveCommandAction::Error(eve_command_error_fanout(conn_id, id, "id deja en attente"))
        }
        PendingCommandOutcome::Full => EveCommandAction::Error(eve_command_error_fanout(
            conn_id,
            id,
            "trop de demandes en attente",
        )),
    }
}

/// Action serveur sur une trame eve_command_cancel recue.
enum EveCommandCancelAction {
    /// Relayer aux bridges (id en attente, connexion emettrice du
    /// cancel rebind sur le suivi).
    Relay,
    /// Ignorer en silence : role non client, trame trop grosse ou id
    /// inconnu/deja termine. Aucun resultat synthetique : le
    /// eve_command_result arrete sert d'accuse.
    Ignore,
}

/// Relais authentifie de l'annulation : seul le role client, et
/// seulement si l'id est en attente dans pending_commands. La
/// connexion emettrice du cancel peut etre celle de la commande ou
/// une reconnexion de l'app (spec amendee) : tracked.conn est alors
/// rebind sur elle, pour que le resultat arrete reparte vers la
/// connexion vivante et s'historise. L'id reste suivi jusqu'a ce
/// resultat, qui retire l'entree.
fn eve_command_cancel_action(
    role: Role,
    frame_len: usize,
    id: &str,
    conn_id: u64,
    pending: &mut HashMap<String, PendingCommand>,
) -> EveCommandCancelAction {
    if role != Role::Client || frame_len > EVE_COMMAND_MAX_FRAME {
        return EveCommandCancelAction::Ignore;
    }
    match pending.get_mut(id) {
        Some(tracked) => {
            tracked.conn = conn_id;
            EveCommandCancelAction::Relay
        }
        None => EveCommandCancelAction::Ignore,
    }
}

/// Action serveur sur un resultat eve_command_result recu.
enum EveCommandResultAction {
    /// Relayer le resultat a la cible (emettrice suivie) ; la cmd
    /// suivie est rendue pour la ligne d'historique.
    Relay(FanoutTarget, String),
    /// Resultat trop gros : ne pas relayer tel quel ; erreur
    /// synthetique a l'emettrice suivie si elle existe.
    Oversize(Option<Fanout>),
    /// Ignorer (role non bridge ou id inconnu).
    Ignore,
}

fn eve_command_result_action(
    role: Role,
    frame_len: usize,
    id: &str,
    _conn_id: u64,
    pending: &mut HashMap<String, PendingCommand>,
) -> EveCommandResultAction {
    if role != Role::Bridge {
        return EveCommandResultAction::Ignore;
    }
    if !eve_command_result_relay_allowed(role, frame_len) {
        let error = pending
            .remove(id)
            .map(|tracked| eve_command_error_fanout(tracked.conn, id, "resultat trop gros"));
        return EveCommandResultAction::Oversize(error);
    }
    match eve_command_result_target(pending, id) {
        Some(target) => {
            let cmd = pending
                .remove(id)
                .map(|tracked| tracked.cmd)
                .unwrap_or_default();
            EveCommandResultAction::Relay(target, cmd)
        }
        None => EveCommandResultAction::Ignore,
    }
}

/// Cible du resultat d'une commande : la connexion suivie par id
/// (emettrice, ou connexion vivante rebind par un cancel apres
/// reconnexion). Id inconnu ou deja termine : aucun relais.
fn eve_command_result_target(
    pending: &HashMap<String, PendingCommand>,
    id: &str,
) -> Option<FanoutTarget> {
    pending
        .get(id)
        .map(|tracked| FanoutTarget::Conn(tracked.conn))
}

struct Shared {
    history: Mutex<Vec<Msg>>,
    presence: Mutex<(usize, usize)>, // (clients, bridges)
    tx: broadcast::Sender<Fanout>,
    token: String,
    user_name: String,
    agent_name: String,
    /// Demandes eve_file_write en attente : id -> connexion emettrice,
    /// pour relayer le resultat a l'app emettrice seule (F3a).
    pending_writes: Mutex<HashMap<String, u64>>,
    /// Commandes eve_command en attente : id -> emettrice + cmd,
    /// pour relayer le resultat a l'app emettrice seule et
    /// historiser la cmd d'origine (F3b).
    pending_commands: Mutex<HashMap<String, PendingCommand>>,
    /// Serialise les reecritures de l'historique eve-commands.jsonl
    /// (lecture-modification-ecriture atomique).
    commands_history: Mutex<()>,
}

/// Charge le token depuis le premier candidat non vide (même
/// logique que read_token) ; ne crée un nouveau token dans
/// `create_path` que si aucun candidat n'en contient. Sans ça, une
/// migration mal ordonnée (EVE_DATA_DIR posé avant copie du token,
/// ou env oubliée après migration) créait un token en silence et
/// tous les clients étaient rejetés. Un candidat existant mais
/// illisible est une erreur, pas un prétexte à créer. Retourne
/// (token, chemin source, créé ?). Ne journalise jamais la valeur.
fn load_or_create_token_from(
    candidates: &[std::path::PathBuf],
    create_path: &std::path::Path,
) -> std::io::Result<(String, std::path::PathBuf, bool)> {
    for path in candidates {
        match std::fs::read_to_string(path) {
            Ok(existing) => {
                let t = existing.trim().to_string();
                if !t.is_empty() {
                    return Ok((t, path.clone(), false));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    if let Some(parent) = create_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut bytes);
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(create_path, &token)?;
    Ok((token, create_path.to_path_buf(), true))
}

/// Source du token retenu (jamais la valeur dans les journaux).
#[derive(Debug, PartialEq, Eq)]
enum TokenSource {
    Env,
    File(std::path::PathBuf),
}

/// Resolution du token : EVE_CHAT_TOKEN d'abord, comme les
/// clients (read_token) - avant, le serveur l'ignorait et un
/// operateur posant la variable desynchronisait serveur et
/// clients sans message. Token d'environnement pose = aucun
/// fichier lu ni cree. Sinon, logique fichier historique.
fn resolve_token(
    env_raw: Option<&str>,
    candidates: &[std::path::PathBuf],
    create_path: &std::path::Path,
) -> std::io::Result<(String, TokenSource, bool)> {
    if let Some(token) = env_token(env_raw) {
        return Ok((token, TokenSource::Env, false));
    }
    let (token, source, created) = load_or_create_token_from(candidates, create_path)?;
    Ok((token, TokenSource::File(source), created))
}

fn load_or_create_token() -> std::io::Result<String> {
    // Pas de create_dir_all avant lecture des candidats : un dossier
    // de données non inscriptible ne doit pas empêcher de relire le
    // token existant ailleurs (création seulement si nécessaire).
    let create_path = token_path();
    let env_raw = std::env::var("EVE_CHAT_TOKEN").ok();
    let (token, source, created) =
        resolve_token(env_raw.as_deref(), &token_candidate_paths(), &create_path)?;
    let source = match source {
        TokenSource::Env => {
            eprintln!(
                "[eve-chat-server] token fourni par EVE_CHAT_TOKEN (aucun fichier lu ni cree)"
            );
            return Ok(token);
        }
        TokenSource::File(path) => path,
    };
    if created {
        // Création journalisée (chemin seul, jamais la valeur) :
        // un nouveau token rejette tous les anciens clients.
        let line = format!(
            "[eve-chat-server] nouveau token créé dans {} (aucun candidat existant)",
            source.display()
        );
        eprintln!("{line}");
        append_server_log(&line);
    } else if source != create_path {
        let line = format!(
            "[eve-chat-server] token relu depuis {} (candidat migration, pas de création)",
            source.display()
        );
        eprintln!("{line}");
        append_server_log(&line);
    }
    Ok(token)
}

fn load_history() -> Vec<Msg> {
    let path = chat_log_path();
    let mut msgs = Vec::new();
    if let Ok(content) = std::fs::read_to_string(&path) {
        for line in content.lines() {
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(m) = serde_json::from_str::<Msg>(line) {
                msgs.push(m);
            }
        }
    }
    if msgs.len() > HISTORY_KEEP {
        msgs.drain(..msgs.len() - HISTORY_KEEP);
    }
    msgs
}

fn append_to_log(msg: &Msg) {
    let path = chat_log_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        Ok(mut f) => {
            if let Ok(line) = serde_json::to_string(msg) {
                let _ = writeln!(f, "{line}");
            }
        }
        Err(e) => eprintln!("[eve-chat-server] écriture chat.jsonl impossible : {e}"),
    }
}

/// Persiste un JSON de facon atomique (tmp + rename) : les lecteurs
/// (Eve Console) ne voient jamais un fichier partiel.
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Nom de tmp unique par appel (pid + compteur atomique) : deux
/// connexions bridge simultanees ne se marchent jamais dessus.
fn tmp_path_for(path: &std::path::Path) -> std::path::PathBuf {
    let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "persist".to_string());
    path.with_file_name(format!("{name}.{pid}-{n}.tmp"))
}

fn persist_json(path: &std::path::Path, value: &serde_json::Value) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = tmp_path_for(path);
    let text = serde_json::to_string(value)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(&tmp, text)?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Persiste le snapshot Eve Console (status.json) via persist_json.
fn persist_status(snapshot: &serde_json::Value) {
    if let Err(e) = persist_json(&status_path(), snapshot) {
        eprintln!("[eve-chat-server] persistance status.json impossible : {e}");
    }
}

const EVE_SYSTEM_MAX_BYTES: usize = 64 * 1024;

/// Garde du snapshot systeme VM : objet JSON, schema == 1, taille
/// serialisee <= 64 Kio. Tout le reste est ignore (log a l'appelant).
fn eve_system_valide(system: &serde_json::Value) -> bool {
    if !system.is_object() {
        return false;
    }
    if system.get("schema").and_then(|s| s.as_u64()) != Some(1) {
        return false;
    }
    match serde_json::to_string(system) {
        Ok(text) => text.len() <= EVE_SYSTEM_MAX_BYTES,
        Err(_) => false,
    }
}

/// Persiste le snapshot systeme VM (eve-system.json) via persist_json.
fn persist_eve_system(system: &serde_json::Value) {
    if let Err(e) = persist_json(&eve_system_path(), system) {
        eprintln!("[eve-chat-server] persistance eve-system.json impossible : {e}");
    }
}

/// Persiste le snapshot infos Eve (eve-info.json) via persist_json.
fn persist_eve_info(info: &serde_json::Value) {
    if let Err(e) = persist_json(&eve_info_path(), info) {
        eprintln!("[eve-chat-server] persistance eve-info.json impossible : {e}");
    }
}

/// Ligne d'historique F3b ({id, ts, cmd, exit, duration_ms,
/// truncated, stdout, stderr, error}) : exit null si le bridge n'a
/// pas produit de code (commande arretee ou refus), error porte
/// alors le message (null sinon). Champ additif : les anciennes
/// lignes sans error restent lisibles.
#[allow(clippy::too_many_arguments)]
fn eve_command_history_line(
    id: &str,
    ts: &str,
    cmd: &str,
    exit: Option<i32>,
    duration_ms: u64,
    truncated: bool,
    stdout: &str,
    stderr: &str,
    error: Option<&str>,
) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "ts": ts,
        "cmd": cmd,
        "exit": exit,
        "duration_ms": duration_ms,
        "truncated": truncated,
        "stdout": stdout,
        "stderr": stderr,
        "error": error,
    })
}

/// Ajoute une ligne a l'historique des commandes et reecrit le
/// fichier atomiquement (tmp + rename) en gardant les
/// EVE_COMMANDS_HISTORY_KEEP dernieres lignes valides. Les lignes
/// preexistantes illisibles sont abandonnees a la reecriture.
fn append_eve_command_history(
    path: &std::path::Path,
    line: &serde_json::Value,
) -> std::io::Result<()> {
    let mut lines: Vec<String> = Vec::new();
    if let Ok(content) = std::fs::read_to_string(path) {
        for existing in content.lines() {
            let existing = existing.trim();
            if existing.is_empty() {
                continue;
            }
            if serde_json::from_str::<serde_json::Value>(existing).is_ok() {
                lines.push(existing.to_string());
            }
        }
    }
    let serialized = serde_json::to_string(line)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    lines.push(serialized);
    let excess = lines.len().saturating_sub(EVE_COMMANDS_HISTORY_KEEP);
    if excess > 0 {
        lines.drain(..excess);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = tmp_path_for(path);
    let mut text = lines.join("\n");
    text.push('\n');
    std::fs::write(&tmp, text)?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Persiste une ligne d'historique F3b (erreur journalisee sans
/// contenu : ni cmd ni sorties dans les logs serveur).
fn persist_eve_command_history(line: &serde_json::Value) {
    if let Err(e) = append_eve_command_history(&eve_commands_path(), line) {
        eprintln!("[eve-chat-server] persistance eve-commands.jsonl impossible : {e}");
    }
}
fn presence_json(shared: &Shared) -> String {
    let (clients, bridges) = *shared.presence.lock().unwrap();
    let env = Envelope::Presence {
        eve: bridges > 0,
        client: clients > 0,
    };
    serde_json::to_string(&env).unwrap_or_else(|_| "{}".to_string())
}

fn broadcast_presence(shared: &Shared) {
    let _ = shared.tx.send(Fanout {
        sender: 0,
        target: FanoutTarget::All,
        json: presence_json(shared),
    });
}

/// Autorise le handshake WebSocket : token en header
/// `Authorization: Bearer` uniquement (comparaison ct_eq, voir
/// eve-chat-common), role non secret en query (`role=client|bridge`).
/// Un parametre `token` en query est refuse meme correct, meme avec un
/// header valide : aucun secret ne doit transiter par l'URL
/// (historique, logs de proxy). None = refus 403.
fn authorize_handshake(
    query: Option<&str>,
    authorization: Option<&str>,
    expected_token: &str,
) -> Option<Role> {
    let mut role = None;
    for pair in query.unwrap_or_default().split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        match k {
            "token" => return None,
            "role" => {
                role = match v {
                    "client" => Some(Role::Client),
                    "bridge" => Some(Role::Bridge),
                    _ => None,
                }
            }
            _ => {}
        }
    }
    if !bearer_token_ok(authorization, expected_token) {
        return None;
    }
    role
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

async fn handle_conn(stream: TcpStream, addr: SocketAddr, shared: Arc<Shared>) {
    let role_slot: Arc<Mutex<Option<Role>>> = Arc::new(Mutex::new(None));
    let slot = role_slot.clone();
    let expected_token = shared.token.clone();

    let ws = tokio_tungstenite::accept_hdr_async(
        stream,
        move |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
            let authorization = req
                .headers()
                .get("authorization")
                .and_then(|v| v.to_str().ok());
            let role = authorize_handshake(req.uri().query(), authorization, &expected_token);
            if role.is_none() {
                let mut err = ErrorResponse::new(Some("unauthorized".to_string()));
                *err.status_mut() = StatusCode::FORBIDDEN;
                return Err(err);
            }
            *slot.lock().unwrap() = role;
            Ok(resp)
        },
    )
    .await;

    let ws = match ws {
        Ok(ws) => ws,
        Err(e) => {
            eprintln!("[eve-chat-server] handshake refusé ({addr}) : {e}");
            return;
        }
    };
    let role = match *role_slot.lock().unwrap() {
        Some(r) => r,
        None => return,
    };
    let conn_id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let role_name = match role {
        Role::Client => "client",
        Role::Bridge => "bridge",
    };
    println!("[eve-chat-server] connexion {role_name} #{conn_id} depuis {addr}");

    let (mut write, mut read) = ws.split();
    let mut rx = shared.tx.subscribe();

    // Présence : compter cette connexion puis diffuser.
    {
        let mut p = shared.presence.lock().unwrap();
        match role {
            Role::Client => p.0 += 1,
            Role::Bridge => p.1 += 1,
        }
    }

    // Historique (100 derniers) puis présence courante.
    let history_env = {
        let hist = shared.history.lock().unwrap();
        let start = hist.len().saturating_sub(HISTORY_SEND);
        Envelope::History {
            messages: hist[start..].to_vec(),
        }
    };
    if let Ok(json) = serde_json::to_string(&history_env) {
        let _ = write.send(Message::Text(json.into())).await;
    }
    broadcast_presence(&shared);

    // Tâche d'écriture : relaie la diffusion interne vers ce pair.
    let write_task = tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(fan) => {
                    if !fanout_visible(&fan, conn_id, role) {
                        continue; // echo emetteur, ou cible role/connexion autre
                    }
                    if write.send(Message::Text(fan.json.into())).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    // Boucle de lecture.
    while let Some(frame) = read.next().await {
        let frame = match frame {
            Ok(f) => f,
            Err(_) => break,
        };
        let text = match frame {
            Message::Text(t) => t.to_string(),
            Message::Ping(_) | Message::Pong(_) => continue,
            Message::Close(_) => break,
            _ => continue,
        };
        let env: Envelope = match serde_json::from_str(&text) {
            Ok(e) => e,
            Err(_) => {
                // Trame trop grosse illisible en enveloppe : refus
                // explicite si l'id (eve_file_write / eve_command /
                // eve_command_result) est extractible, sinon drop
                // journalise sans contenu.
                if text.len() > EVE_FILE_WRITE_MAX_FRAME {
                    if role == Role::Client {
                        if let Some(id) = extract_eve_file_write_id(&text) {
                            eprintln!(
                                "[eve-chat-server] eve_file_write trop grosse refusee (connexion #{conn_id}, {} octets)",
                                text.len()
                            );
                            let _ = shared.tx.send(eve_file_write_error_fanout(
                                conn_id,
                                &id,
                                "trame trop grosse",
                            ));
                            continue;
                        }
                        if let Some(id) = extract_eve_command_id(&text) {
                            eprintln!(
                                "[eve-chat-server] eve_command trop grosse refusee (connexion #{conn_id}, {} octets)",
                                text.len()
                            );
                            let _ = shared.tx.send(eve_command_error_fanout(
                                conn_id,
                                &id,
                                "trame trop grosse",
                            ));
                            continue;
                        }
                    }
                    if role == Role::Bridge {
                        if let Some(id) = extract_eve_command_result_id(&text) {
                            eprintln!(
                                "[eve-chat-server] eve_command_result trop gros non relaye (connexion #{conn_id}, {} octets)",
                                text.len()
                            );
                            let tracked = {
                                let mut pending = shared.pending_commands.lock().unwrap();
                                pending.remove(&id)
                            };
                            if let Some(tracked) = tracked {
                                let _ = shared.tx.send(eve_command_error_fanout(
                                    tracked.conn,
                                    &id,
                                    "resultat trop gros",
                                ));
                            }
                            continue;
                        }
                    }
                    eprintln!(
                        "[eve-chat-server] trame trop grosse illisible droppee (connexion #{conn_id}, {} octets)",
                        text.len()
                    );
                }
                continue;
            }
        };
        match env {
            Envelope::Msg(body) => {
                // L'expéditeur est déterminé par le rôle, pas par le payload.
                let mut msg: Msg = body.into();
                msg.from = role
                    .sender_name(&shared.user_name, &shared.agent_name)
                    .to_string();
                if uuid::Uuid::parse_str(&msg.id).is_err() {
                    msg.id = uuid::Uuid::new_v4().to_string();
                }
                if chrono::DateTime::parse_from_rfc3339(&msg.ts).is_err() {
                    msg.ts = chrono::Local::now().to_rfc3339();
                }
                if msg.text.trim().is_empty() {
                    continue;
                }
                append_to_log(&msg);
                {
                    let mut hist = shared.history.lock().unwrap();
                    hist.push(msg.clone());
                    let excess = hist.len().saturating_sub(HISTORY_KEEP);
                    if excess > 0 {
                        hist.drain(..excess);
                    }
                }
                let out = Envelope::Msg(msg.into());
                if let Ok(json) = serde_json::to_string(&out) {
                    let _ = shared.tx.send(Fanout {
                        sender: conn_id,
                        target: FanoutTarget::All,
                        json,
                    });
                }
            }
            Envelope::Status { snapshot } => {
                // Seul le bridge (Eve) publie l'état ; jamais rediffusé au chat.
                if role == Role::Bridge {
                    persist_status(&snapshot);
                }
            }
            Envelope::EveSystem { system } => {
                // F1 : seul le bridge publie le systeme VM ; jamais rediffuse au chat.
                if role == Role::Bridge {
                    if eve_system_valide(&system) {
                        persist_eve_system(&system);
                    } else {
                        eprintln!("[eve-chat-server] eve_system rejete (garde : objet, schema 1, <= 64 Kio)");
                    }
                }
            }
            Envelope::EveInfo { info } => {
                // F3a : seul le bridge publie les infos Eve ; persiste
                // dans eve-info.json, jamais rediffuse au chat. Garde
                // eve_info_valide (objet, schema 1, <= 4 Mio serialise) ;
                // rejet ignore, journalise sans contenu.
                if eve_info_persist_allowed(role, &info) {
                    persist_eve_info(&info);
                } else {
                    eprintln!(
                        "[eve-chat-server] eve_info rejete (connexion #{conn_id}, role {role_name})"
                    );
                }
            }
            Envelope::EveFileWrite { id, .. } => {
                // F3a : demande d'ecriture de l'app (role client) relayee
                // aux bridges seuls. Le contenu n'est jamais journalise.
                // L'emettrice est suivie par id pour cibler le resultat.
                // Tout refus (trame trop grosse, plafond pending, id
                // deja en attente) est explicite : resultat error a la
                // seule connexion emettrice, jamais de drop silencieux.
                let action = {
                    let mut pending = shared.pending_writes.lock().unwrap();
                    eve_file_write_action(role, text.len(), &id, conn_id, &mut pending)
                };
                match action {
                    EveFileWriteAction::Relay => {
                        let _ = shared.tx.send(Fanout {
                            sender: conn_id,
                            target: FanoutTarget::Role(Role::Bridge),
                            json: text.clone(),
                        });
                    }
                    EveFileWriteAction::Error(fan) => {
                        eprintln!(
                            "[eve-chat-server] eve_file_write refusee (connexion #{conn_id}, {} octets)",
                            text.len()
                        );
                        let _ = shared.tx.send(fan);
                    }
                    EveFileWriteAction::Ignore => {}
                }
            }
            Envelope::EveFileWriteResult { id, status, .. } => {
                // F3a : resultat du bridge relaye a la seule connexion
                // emettrice suivie par id ; id inconnu = aucun relais.
                // "pending" est relaye sans consommer le suivi.
                // Borne symetrique : un resultat > 4 Mio n'est pas
                // relaye tel quel (log sans contenu, erreur synthetique
                // a l'emettrice suivie).
                let action = {
                    let mut pending = shared.pending_writes.lock().unwrap();
                    eve_file_write_result_action(
                        role,
                        text.len(),
                        &id,
                        &status,
                        conn_id,
                        &mut pending,
                    )
                };
                match action {
                    EveFileWriteResultAction::Relay(target) => {
                        let _ = shared.tx.send(Fanout {
                            sender: conn_id,
                            target,
                            json: text.clone(),
                        });
                    }
                    EveFileWriteResultAction::Oversize(error_fan) => {
                        eprintln!(
                            "[eve-chat-server] eve_file_write_result trop gros non relaye (connexion #{conn_id}, {} octets)",
                            text.len()
                        );
                        if let Some(fan) = error_fan {
                            let _ = shared.tx.send(fan);
                        }
                    }
                    EveFileWriteResultAction::Ignore => {}
                }
            }
            Envelope::EveCommand { id, cmd } => {
                // F3b : commande de l'app (role client) relayee aux
                // bridges seuls. Ni la cmd ni les sorties ne sont
                // journalisees. L'emettrice est suivie par id pour
                // cibler le resultat et retrouver la cmd a
                // l'historisation. Tout refus (trame trop grosse,
                // plafond pending, id deja en attente) est explicite :
                // resultat synthetique a la seule connexion emettrice.
                let action = {
                    let mut pending = shared.pending_commands.lock().unwrap();
                    eve_command_action(role, text.len(), &id, &cmd, conn_id, &mut pending)
                };
                match action {
                    EveCommandAction::Relay => {
                        let _ = shared.tx.send(Fanout {
                            sender: conn_id,
                            target: FanoutTarget::Role(Role::Bridge),
                            json: text.clone(),
                        });
                    }
                    EveCommandAction::Error(fan) => {
                        eprintln!(
                            "[eve-chat-server] eve_command refusee (connexion #{conn_id}, {} octets)",
                            text.len()
                        );
                        let _ = shared.tx.send(fan);
                    }
                    EveCommandAction::Ignore => {}
                }
            }
            Envelope::EveCommandCancel { id } => {
                // Annulation de l'app (role client) relayee aux bridges
                // seuls si l'id est en attente ; sinon no-op silencieux.
                // Meme connexion ou reconnexion : le suivi est rebind
                // sur cette connexion, pending conserve, le resultat
                // arrete sert d'accuse, relaye ici et historise.
                let action = {
                    let mut pending = shared.pending_commands.lock().unwrap();
                    eve_command_cancel_action(role, text.len(), &id, conn_id, &mut pending)
                };
                if matches!(action, EveCommandCancelAction::Relay) {
                    let _ = shared.tx.send(Fanout {
                        sender: conn_id,
                        target: FanoutTarget::Role(Role::Bridge),
                        json: text.clone(),
                    });
                }
            }
            Envelope::EveCommandResult {
                id,
                exit,
                stdout,
                stderr,
                duration_ms,
                truncated,
                error,
            } => {
                // F3b : resultat du bridge relaye a la seule connexion
                // emettrice suivie par id ; id inconnu = aucun relais
                // ni historisation. Borne symetrique : un resultat
                // > 4 Mio n'est pas relaye tel quel (log sans contenu,
                // erreur synthetique a l'emettrice suivie). Un
                // resultat relaye est historise (20 dernieres lignes,
                // reecriture atomique) avec la cmd suivie.
                let action = {
                    let mut pending = shared.pending_commands.lock().unwrap();
                    eve_command_result_action(role, text.len(), &id, conn_id, &mut pending)
                };
                match action {
                    EveCommandResultAction::Relay(target, cmd) => {
                        let line = eve_command_history_line(
                            &id,
                            &chrono::Local::now().to_rfc3339(),
                            &cmd,
                            exit,
                            duration_ms,
                            truncated,
                            &stdout,
                            &stderr,
                            error.as_deref(),
                        );
                        {
                            let _guard = shared.commands_history.lock().unwrap();
                            persist_eve_command_history(&line);
                        }
                        let _ = shared.tx.send(Fanout {
                            sender: conn_id,
                            target,
                            json: text.clone(),
                        });
                    }
                    EveCommandResultAction::Oversize(error_fan) => {
                        eprintln!(
                            "[eve-chat-server] eve_command_result trop gros non relaye (connexion #{conn_id}, {} octets)",
                            text.len()
                        );
                        if let Some(fan) = error_fan {
                            let _ = shared.tx.send(fan);
                        }
                    }
                    EveCommandResultAction::Ignore => {}
                }
            }
            Envelope::Typing { .. } => {
                let out = Envelope::Typing {
                    from: role
                        .sender_name(&shared.user_name, &shared.agent_name)
                        .to_string(),
                };
                if let Ok(json) = serde_json::to_string(&out) {
                    let _ = shared.tx.send(Fanout {
                        sender: conn_id,
                        target: FanoutTarget::All,
                        json,
                    });
                }
            }
            _ => {}
        }
    }

    // Déconnexion.
    {
        let mut p = shared.presence.lock().unwrap();
        match role {
            Role::Client => p.0 = p.0.saturating_sub(1),
            Role::Bridge => p.1 = p.1.saturating_sub(1),
        }
    }
    {
        let mut pending = shared.pending_writes.lock().unwrap();
        pending.retain(|_, conn| *conn != conn_id);
    }
    // pending_commands n'est pas purge a la deconnexion (spec
    // amendee) : le plafond 128 borne la map, chaque resultat retire
    // son entree, et un cancel apres reconnexion rebind le suivi sur
    // la connexion vivante pour recevoir le resultat arrete.
    broadcast_presence(&shared);
    write_task.abort();
    println!("[eve-chat-server] déconnexion {role_name} #{conn_id} ({addr})");
}

/// Ajoute une ligne de démarrage/bind à server.log (EVE_LOG_DIR,
/// sinon logs frère de EVE_DATA_DIR) seulement si la configuration
/// service est explicite - sans elle, aucun nouveau fichier (zéro
/// régression, stdout/stderr historiques inchangés à l'appelant).
/// Écriture best-effort : un échec ne bloque jamais le serveur.
/// Ligne server.log horodatée (RFC3339 local à la seconde).
fn server_log_line(timestamp: &str, msg: &str) -> String {
    format!("{timestamp} {msg}")
}

fn append_server_log(msg: &str) {
    if log_file_configured() {
        let path = server_log_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            let ts = chrono::Local::now()
                .format("%Y-%m-%dT%H:%M:%S%:z")
                .to_string();
            let _ = writeln!(f, "{}", server_log_line(&ts, msg));
        }
    }
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    // Defaut local : l'exposition Tailscale est un choix explicite
    // de l'operateur (EVE_CHAT_BIND=<ip-tailnet>:8765, service).
    let addr = resolve_bind(std::env::var("EVE_CHAT_BIND").ok().as_deref(), 8765);

    let token = load_or_create_token()?;
    let history = load_history();
    println!(
        "[eve-chat-server] {} message(s) d'historique chargé(s) depuis {}",
        history.len(),
        chat_log_path().display()
    );

    let (tx, _rx) = broadcast::channel::<Fanout>(256);
    let shared = Arc::new(Shared {
        history: Mutex::new(history),
        presence: Mutex::new((0, 0)),
        tx,
        token,
        user_name: user_name(),
        agent_name: agent_name(),
        pending_writes: Mutex::new(HashMap::new()),
        pending_commands: Mutex::new(HashMap::new()),
        commands_history: Mutex::new(()),
    });

    // T16 §4.6 : bind retry seulement si l'IP Tailscale est absente
    // au démarrage (service avant Tailscale), backoff 1 s -> 30 s,
    // chaque tentative journalisée. AddrInUse et le reste sortent :
    // NSSM AppExit Restart tranche, boucler masquerait le problème.
    let mut retry = BindRetry::new();
    let listener = loop {
        match TcpListener::bind(addr).await {
            Ok(listener) => break listener,
            Err(e) if bind_error_retryable(&e) => {
                let attempt = retry.attempt();
                let delay = retry.record_failure();
                let line = format!(
                    "[eve-chat-server] bind {addr} impossible (tentative {attempt}) : {e} ; nouvel essai dans {} s",
                    delay.as_secs()
                );
                eprintln!("{line}");
                append_server_log(&line);
                tokio::time::sleep(delay).await;
            }
            Err(e) => {
                let line = format!("[eve-chat-server] bind {addr} impossible, sortie : {e}");
                eprintln!("{line}");
                append_server_log(&line);
                return Err(e);
            }
        }
    };
    let listening = format!("[eve-chat-server] écoute sur ws://{addr} (token requis)");
    println!("{listening}");
    append_server_log(&listening);

    loop {
        let (stream, peer) = listener.accept().await?;
        let shared = shared.clone();
        tokio::spawn(handle_conn(stream, peer, shared));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn handshake_header_bearer_ok_roles() {
        assert_eq!(
            authorize_handshake(Some("role=client"), Some("Bearer tok"), "tok"),
            Some(Role::Client)
        );
        assert_eq!(
            authorize_handshake(Some("role=bridge"), Some("bearer tok"), "tok"),
            Some(Role::Bridge)
        );
    }

    #[test]
    fn handshake_refuse_token_query_meme_correct() {
        // Le secret en query est refuse, meme correct, meme avec header valide :
        // aucun canal d'URL ne doit survivre (historique/logs).
        assert_eq!(
            authorize_handshake(Some("token=tok&role=client"), None, "tok"),
            None
        );
        assert_eq!(
            authorize_handshake(Some("token=tok&role=client"), Some("Bearer tok"), "tok"),
            None
        );
        assert_eq!(
            authorize_handshake(Some("role=bridge&token=faux"), Some("Bearer tok"), "tok"),
            None
        );
    }

    #[test]
    fn handshake_refuse_absent_faux_basic_role_inconnu() {
        assert_eq!(authorize_handshake(Some("role=client"), None, "tok"), None);
        assert_eq!(
            authorize_handshake(Some("role=client"), Some("Bearer faux"), "tok"),
            None
        );
        assert_eq!(
            authorize_handshake(Some("role=client"), Some("Basic tok"), "tok"),
            None
        );
        assert_eq!(
            authorize_handshake(Some("role=admin"), Some("Bearer tok"), "tok"),
            None
        );
        assert_eq!(authorize_handshake(None, Some("Bearer tok"), "tok"), None);
        // Token serveur vide = ferme.
        assert_eq!(
            authorize_handshake(Some("role=client"), Some("Bearer tok"), ""),
            None
        );
    }

    use super::*;

    #[test]
    fn eve_system_garde_schema_et_taille() {
        assert!(eve_system_valide(
            &serde_json::json!({"schema": 1, "cpu": {}})
        ));
        // non-objet rejete
        assert!(!eve_system_valide(&serde_json::json!([1, 2, 3])));
        assert!(!eve_system_valide(&serde_json::json!("texte")));
        assert!(!eve_system_valide(&serde_json::Value::Null));
        // schema absent ou different de 1 rejete
        assert!(!eve_system_valide(&serde_json::json!({"cpu": {}})));
        assert!(!eve_system_valide(&serde_json::json!({"schema": 2})));
        assert!(!eve_system_valide(&serde_json::json!({"schema": "1"})));
        // borne 64 Kio serialise : exactement 65536 accepte, 65537 rejete
        let base = serde_json::to_string(&serde_json::json!({"schema": 1, "pad": ""}))
            .unwrap()
            .len();
        let ok = serde_json::json!({"schema": 1, "pad": "x".repeat(65536 - base)});
        assert_eq!(serde_json::to_string(&ok).unwrap().len(), 65536);
        assert!(eve_system_valide(&ok));
        let trop = serde_json::json!({"schema": 1, "pad": "x".repeat(65537 - base)});
        assert!(!eve_system_valide(&trop));
    }

    #[test]
    fn tmp_persist_unique_par_appel() {
        let path = std::path::Path::new("eve-system.json");
        let a = tmp_path_for(path);
        let b = tmp_path_for(path);
        assert_ne!(a, b, "deux tmp successifs doivent differer");
        let pid = std::process::id().to_string();
        assert!(a.to_string_lossy().contains(&pid), "tmp={a:?}");
        assert_eq!(a.parent(), path.parent());
    }

    #[test]
    fn persist_json_atomique() {
        let dir = std::env::temp_dir().join(format!("eve-t10-persist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("eve-system.json");
        let value = serde_json::json!({"schema": 1, "gpu": null, "cpu": {"global_pct": 23.5}});
        persist_json(&path, &value).unwrap();
        let read_back: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(read_back, value);
        let restes: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(restes.is_empty(), "aucun tmp ne doit rester : {restes:?}");
        // Deuxieme ecriture : remplace atomiquement.
        let value2 = serde_json::json!({"schema": 1, "gpu": null, "cpu": {"global_pct": 50.0}});
        persist_json(&path, &value2).unwrap();
        let read_back2: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(read_back2, value2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn relais_eve_file_write_vers_bridge_seulement() {
        // Requete emise par le client #2, relaiee aux bridges seuls :
        // un autre client ne la recoit pas, l'emetteur non plus.
        let fan = Fanout {
            sender: 2,
            target: FanoutTarget::Role(Role::Bridge),
            json: "{}".to_string(),
        };
        assert!(
            fanout_visible(&fan, 3, Role::Bridge),
            "le bridge doit recevoir"
        );
        assert!(
            !fanout_visible(&fan, 4, Role::Client),
            "un autre client ne recoit pas"
        );
        assert!(
            !fanout_visible(&fan, 2, Role::Client),
            "l'emetteur ne recoit pas son echo"
        );

        // Garde d'emission : seul un client relaie ; un bridge emetteur est
        // ignore ; une trame > 4 Mio est refusee avant relais.
        assert!(eve_file_write_relay_allowed(Role::Client, 100));
        assert!(!eve_file_write_relay_allowed(Role::Bridge, 100));
        assert!(eve_file_write_relay_allowed(
            Role::Client,
            EVE_FILE_WRITE_MAX_FRAME
        ));
        assert!(!eve_file_write_relay_allowed(
            Role::Client,
            EVE_FILE_WRITE_MAX_FRAME + 1
        ));

        // Resultat : cible la connexion emettrice suivie par id, personne d'autre.
        let mut pending: HashMap<String, u64> = HashMap::new();
        pending.insert("id-1".to_string(), 2);
        assert_eq!(
            eve_file_write_result_target(&pending, "id-1"),
            Some(FanoutTarget::Conn(2))
        );
        assert_eq!(eve_file_write_result_target(&pending, "inconnu"), None);
        let res = Fanout {
            sender: 3,
            target: FanoutTarget::Conn(2),
            json: "{}".to_string(),
        };
        assert!(
            fanout_visible(&res, 2, Role::Client),
            "l'emettrice recoit le resultat"
        );
        assert!(
            !fanout_visible(&res, 4, Role::Client),
            "un autre client ne recoit pas"
        );
        assert!(
            !fanout_visible(&res, 5, Role::Bridge),
            "aucun bridge ne recoit le resultat"
        );
    }

    #[test]
    fn pire_cas_eve_file_write_512kio_controle_relaye() {
        // Pire cas legal : 512 Kio de caracteres de controle, echappes
        // en \uXXXX (x6) par serde_json, soit ~3 Mio de trame. La borne
        // serveur doit couvrir ce pire cas (4 Mio), pas 1 Mio.
        assert_eq!(EVE_FILE_WRITE_MAX_FRAME, 4 * 1024 * 1024);
        let content = "\u{0001}".repeat(512 * 1024);
        let env = Envelope::EveFileWrite {
            id: "3f6b2c1e-0000-4000-8000-000000000001".to_string(),
            path_key: "tools".to_string(),
            content,
            base_sha256: "a".repeat(64),
        };
        let frame = serde_json::to_string(&env).unwrap();
        assert!(frame.len() > 1024 * 1024, "trame={}", frame.len());
        assert!(
            frame.len() <= EVE_FILE_WRITE_MAX_FRAME,
            "trame={}",
            frame.len()
        );
        assert!(eve_file_write_relay_allowed(Role::Client, frame.len()));
        assert!(!eve_file_write_relay_allowed(
            Role::Client,
            EVE_FILE_WRITE_MAX_FRAME + 1
        ));
        // Le pire cas legal est effectivement relaye et suivi.
        let mut pending: HashMap<String, u64> = HashMap::new();
        let action = eve_file_write_action(
            Role::Client,
            frame.len(),
            "3f6b2c1e-0000-4000-8000-000000000001",
            2,
            &mut pending,
        );
        assert!(matches!(action, EveFileWriteAction::Relay));
        assert_eq!(
            pending.get("3f6b2c1e-0000-4000-8000-000000000001"),
            Some(&2)
        );
    }

    #[test]
    fn trame_eve_file_write_trop_grosse_refus_explicite() {
        // Trame > 4 Mio emise par un client : refus explicite, resultat
        // error a la seule connexion emettrice, jamais de drop silencieux.
        let env = Envelope::EveFileWrite {
            id: "id-grosse".to_string(),
            path_key: "tools".to_string(),
            content: "a".repeat(EVE_FILE_WRITE_MAX_FRAME),
            base_sha256: "a".repeat(64),
        };
        let frame = serde_json::to_string(&env).unwrap();
        assert!(
            frame.len() > EVE_FILE_WRITE_MAX_FRAME,
            "trame={}",
            frame.len()
        );

        let mut pending: HashMap<String, u64> = HashMap::new();
        let action = eve_file_write_action(Role::Client, frame.len(), "id-grosse", 2, &mut pending);
        match action {
            EveFileWriteAction::Error(fan) => {
                assert_eq!(fan.sender, 0, "emettrice serveur, pas l'echo client");
                assert_eq!(fan.target, FanoutTarget::Conn(2));
                assert!(
                    fanout_visible(&fan, 2, Role::Client),
                    "l'emettrice recoit l'erreur"
                );
                assert!(
                    !fanout_visible(&fan, 4, Role::Client),
                    "un autre client ne recoit pas"
                );
                assert!(
                    !fanout_visible(&fan, 3, Role::Bridge),
                    "aucun bridge ne recoit"
                );
                let back: Envelope = serde_json::from_str(&fan.json).unwrap();
                match back {
                    Envelope::EveFileWriteResult {
                        id, status, error, ..
                    } => {
                        assert_eq!(id, "id-grosse");
                        assert_eq!(status, "error");
                        assert_eq!(error.as_deref(), Some("trame trop grosse"));
                    }
                    _ => panic!("mauvaise variante"),
                }
            }
            _ => panic!("refus explicite attendu"),
        }
        assert!(pending.is_empty(), "une trame refusee n'est pas suivie");

        // Un bridge emetteur d'une eve_file_write reste ignore (pas d'erreur).
        let mut pending2: HashMap<String, u64> = HashMap::new();
        let action2 =
            eve_file_write_action(Role::Bridge, frame.len(), "id-grosse", 3, &mut pending2);
        assert!(matches!(action2, EveFileWriteAction::Ignore));

        // Extraction d'id pour le chemin trame illisible : id present ou non.
        assert_eq!(
            extract_eve_file_write_id(&frame),
            Some("id-grosse".to_string())
        );
        assert_eq!(extract_eve_file_write_id("{pas du json"), None);
        assert_eq!(
            extract_eve_file_write_id("{\"type\":\"eve_file_write\",\"path_key\":\"tools\"}"),
            None
        );
        assert_eq!(
            extract_eve_file_write_id("{\"type\":\"msg\",\"id\":\"x\"}"),
            None
        );
        assert_eq!(
            extract_eve_file_write_id("{\"type\":\"eve_file_write\",\"id\":\"\"}"),
            None
        );
    }

    #[test]
    fn pending_writes_plafond_et_doublon_refus_explicites() {
        // Plafond 128 atteint : erreur synthetique a l'emettrice, pas de
        // refus silencieux, la demande n'est pas suivie.
        let mut pending: HashMap<String, u64> = HashMap::new();
        for i in 0..EVE_FILE_WRITE_MAX_PENDING {
            pending.insert(format!("id-{i}"), 9);
        }
        assert_eq!(
            register_pending_write(&mut pending, "id-nouveau", 2),
            PendingWriteOutcome::Full
        );
        let action = eve_file_write_action(Role::Client, 100, "id-nouveau", 2, &mut pending);
        match action {
            EveFileWriteAction::Error(fan) => {
                assert_eq!(fan.target, FanoutTarget::Conn(2));
                assert!(fanout_visible(&fan, 2, Role::Client));
                assert!(!fanout_visible(&fan, 4, Role::Client));
                let back: Envelope = serde_json::from_str(&fan.json).unwrap();
                match back {
                    Envelope::EveFileWriteResult {
                        id, status, error, ..
                    } => {
                        assert_eq!(id, "id-nouveau");
                        assert_eq!(status, "error");
                        assert_eq!(error.as_deref(), Some("trop de demandes en attente"));
                    }
                    _ => panic!("mauvaise variante"),
                }
            }
            _ => panic!("refus explicite attendu"),
        }
        assert_eq!(pending.len(), EVE_FILE_WRITE_MAX_PENDING);
        assert!(!pending.contains_key("id-nouveau"));

        // Id deja en attente : la seconde ecriture est refusee avec error,
        // l'emettrice suivie n'est pas ecrasee.
        let mut pending2: HashMap<String, u64> = HashMap::new();
        pending2.insert("id-1".to_string(), 2);
        assert_eq!(
            register_pending_write(&mut pending2, "id-1", 4),
            PendingWriteOutcome::Duplicate
        );
        let action2 = eve_file_write_action(Role::Client, 100, "id-1", 4, &mut pending2);
        match action2 {
            EveFileWriteAction::Error(fan) => {
                assert_eq!(
                    fan.target,
                    FanoutTarget::Conn(4),
                    "la seconde emettrice recoit l'erreur"
                );
                let back: Envelope = serde_json::from_str(&fan.json).unwrap();
                match back {
                    Envelope::EveFileWriteResult { status, error, .. } => {
                        assert_eq!(status, "error");
                        assert_eq!(error.as_deref(), Some("id deja en attente"));
                    }
                    _ => panic!("mauvaise variante"),
                }
            }
            _ => panic!("refus explicite attendu"),
        }
        assert_eq!(
            pending2.get("id-1"),
            Some(&2),
            "emettrice suivie non ecrasee"
        );

        // Cas normal : suivi puis relais.
        let mut pending3: HashMap<String, u64> = HashMap::new();
        assert_eq!(
            register_pending_write(&mut pending3, "id-ok", 2),
            PendingWriteOutcome::Tracked
        );
        assert_eq!(pending3.get("id-ok"), Some(&2));
    }

    #[test]
    fn garde_eve_info_objet_schema_et_borne() {
        assert_eq!(EVE_INFO_MAX_SERIALIZED, 4 * 1024 * 1024);
        let valide = serde_json::json!({"schema": 1, "settings": {"agent_name": "Eve"}});
        assert!(eve_info_valide(&valide));

        // Les 7 fichiers legitimes depassent 64 Kio : aucun rejet a cette taille.
        let gros_legitime = serde_json::json!({
            "schema": 1,
            "config_files": [{"key": "tools", "content": "a".repeat(100 * 1024)}]
        });
        assert!(serde_json::to_string(&gros_legitime).unwrap().len() > 64 * 1024);
        assert!(eve_info_valide(&gros_legitime));

        // Objet + schema == 1 exiges.
        assert!(!eve_info_valide(&serde_json::json!([1, 2])));
        assert!(!eve_info_valide(&serde_json::json!("texte")));
        assert!(!eve_info_valide(&serde_json::json!({"settings": {}})));
        assert!(!eve_info_valide(&serde_json::json!({"schema": 2})));
        assert!(!eve_info_valide(&serde_json::json!({"schema": "1"})));

        // Borne serialisee exacte : a la borne accepte, un octet de plus refuse.
        let base = serde_json::to_string(&serde_json::json!({"schema": 1, "x": ""}))
            .unwrap()
            .len();
        let a_la_borne =
            serde_json::json!({"schema": 1, "x": "a".repeat(EVE_INFO_MAX_SERIALIZED - base)});
        assert_eq!(
            serde_json::to_string(&a_la_borne).unwrap().len(),
            EVE_INFO_MAX_SERIALIZED
        );
        assert!(eve_info_valide(&a_la_borne));
        let trop_gros =
            serde_json::json!({"schema": 1, "x": "a".repeat(EVE_INFO_MAX_SERIALIZED - base + 1)});
        assert!(!eve_info_valide(&trop_gros));

        // Garde bridge-only du bras EveInfo : un client emetteur est ignore.
        assert!(eve_info_persist_allowed(Role::Bridge, &valide));
        assert!(!eve_info_persist_allowed(Role::Client, &valide));
        assert!(!eve_info_persist_allowed(Role::Bridge, &trop_gros));
    }

    #[test]
    fn resultat_eve_file_write_borne_symetrique() {
        assert_eq!(EVE_FILE_WRITE_RESULT_MAX_FRAME, 4 * 1024 * 1024);
        assert!(eve_file_write_result_relay_allowed(Role::Bridge, 100));
        assert!(!eve_file_write_result_relay_allowed(Role::Client, 100));
        assert!(eve_file_write_result_relay_allowed(
            Role::Bridge,
            EVE_FILE_WRITE_RESULT_MAX_FRAME
        ));
        assert!(!eve_file_write_result_relay_allowed(
            Role::Bridge,
            EVE_FILE_WRITE_RESULT_MAX_FRAME + 1
        ));

        // Resultat > 4 Mio : non relaye tel quel ; l'emettrice suivie recoit
        // une erreur synthetique, le suivi est consomme.
        let mut pending: HashMap<String, u64> = HashMap::new();
        pending.insert("id-1".to_string(), 2);
        let action = eve_file_write_result_action(
            Role::Bridge,
            EVE_FILE_WRITE_RESULT_MAX_FRAME + 1,
            "id-1",
            "error",
            3,
            &mut pending,
        );
        match action {
            EveFileWriteResultAction::Oversize(Some(fan)) => {
                assert_eq!(fan.sender, 0);
                assert_eq!(fan.target, FanoutTarget::Conn(2));
                assert!(fanout_visible(&fan, 2, Role::Client));
                assert!(!fanout_visible(&fan, 4, Role::Client));
                let back: Envelope = serde_json::from_str(&fan.json).unwrap();
                match back {
                    Envelope::EveFileWriteResult {
                        id, status, error, ..
                    } => {
                        assert_eq!(id, "id-1");
                        assert_eq!(status, "error");
                        assert_eq!(error.as_deref(), Some("resultat trop gros"));
                    }
                    _ => panic!("mauvaise variante"),
                }
            }
            _ => panic!("refus resultat trop gros attendu"),
        }
        assert!(!pending.contains_key("id-1"), "suivi consomme");

        // Resultat normal : relaye a l'emettrice suivie, suivi consomme.
        let mut pending2: HashMap<String, u64> = HashMap::new();
        pending2.insert("id-1".to_string(), 2);
        let action2 =
            eve_file_write_result_action(Role::Bridge, 100, "id-1", "ok", 3, &mut pending2);
        assert!(matches!(
            action2,
            EveFileWriteResultAction::Relay(FanoutTarget::Conn(2))
        ));
        assert!(pending2.is_empty());

        // Id inconnu ou role client : aucun relais, suivi intact.
        let mut pending3: HashMap<String, u64> = HashMap::new();
        pending3.insert("id-1".to_string(), 2);
        let action3 =
            eve_file_write_result_action(Role::Bridge, 100, "inconnu", "ok", 3, &mut pending3);
        assert!(matches!(action3, EveFileWriteResultAction::Ignore));
        let action4 =
            eve_file_write_result_action(Role::Client, 100, "id-1", "ok", 2, &mut pending3);
        assert!(matches!(action4, EveFileWriteResultAction::Ignore));
        assert_eq!(pending3.get("id-1"), Some(&2));
    }

    #[test]
    fn resultat_pending_relaye_suivi_conserve_puis_ok_consomme() {
        // pending : relaye a l'emettrice suivie, suivi conserve (le
        // resultat final doit encore pouvoir etre relaye).
        let mut pending: HashMap<String, u64> = HashMap::new();
        pending.insert("id-1".to_string(), 2);
        let action =
            eve_file_write_result_action(Role::Bridge, 100, "id-1", "pending", 3, &mut pending);
        assert!(matches!(
            action,
            EveFileWriteResultAction::Relay(FanoutTarget::Conn(2))
        ));
        assert_eq!(
            pending.get("id-1"),
            Some(&2),
            "pending ne consomme pas le suivi"
        );
        // Un second pending est idempotent.
        let action =
            eve_file_write_result_action(Role::Bridge, 100, "id-1", "pending", 3, &mut pending);
        assert!(matches!(
            action,
            EveFileWriteResultAction::Relay(FanoutTarget::Conn(2))
        ));
        assert_eq!(pending.get("id-1"), Some(&2));
        // ok apres pending : relaye et consomme.
        let action = eve_file_write_result_action(Role::Bridge, 100, "id-1", "ok", 3, &mut pending);
        assert!(matches!(
            action,
            EveFileWriteResultAction::Relay(FanoutTarget::Conn(2))
        ));
        assert!(pending.is_empty(), "ok consomme le suivi");
        // Apres consommation, un nouveau resultat est ignore.
        let action = eve_file_write_result_action(Role::Bridge, 100, "id-1", "ok", 3, &mut pending);
        assert!(matches!(action, EveFileWriteResultAction::Ignore));
        // conflict apres pending : consomme aussi.
        let mut pending2: HashMap<String, u64> = HashMap::new();
        pending2.insert("id-2".to_string(), 2);
        let _ =
            eve_file_write_result_action(Role::Bridge, 100, "id-2", "pending", 3, &mut pending2);
        let action =
            eve_file_write_result_action(Role::Bridge, 100, "id-2", "conflict", 3, &mut pending2);
        assert!(matches!(
            action,
            EveFileWriteResultAction::Relay(FanoutTarget::Conn(2))
        ));
        assert!(pending2.is_empty(), "conflict consomme le suivi");
    }

    #[test]
    fn resultat_pending_id_inconnu_ignore() {
        // pending sur un id inconnu : aucun relais, suivi intact.
        let mut pending: HashMap<String, u64> = HashMap::new();
        pending.insert("id-1".to_string(), 2);
        let action =
            eve_file_write_result_action(Role::Bridge, 100, "inconnu", "pending", 3, &mut pending);
        assert!(matches!(action, EveFileWriteResultAction::Ignore));
        assert_eq!(pending.get("id-1"), Some(&2));
        // pending emis par un client : ignore aussi (bridge seul).
        let action =
            eve_file_write_result_action(Role::Client, 100, "id-1", "pending", 2, &mut pending);
        assert!(matches!(action, EveFileWriteResultAction::Ignore));
        assert_eq!(pending.get("id-1"), Some(&2));
    }

    #[test]
    fn resultat_pending_trop_gros_erreur_synthetique_consomme() {
        // pending trop gros : meme borne symetrique que les autres
        // statuts - erreur synthetique a l'emettrice, suivi consomme.
        let mut pending: HashMap<String, u64> = HashMap::new();
        pending.insert("id-1".to_string(), 2);
        let action = eve_file_write_result_action(
            Role::Bridge,
            EVE_FILE_WRITE_RESULT_MAX_FRAME + 1,
            "id-1",
            "pending",
            3,
            &mut pending,
        );
        match action {
            EveFileWriteResultAction::Oversize(Some(fan)) => {
                assert_eq!(fan.target, FanoutTarget::Conn(2));
                let back: Envelope = serde_json::from_str(&fan.json).unwrap();
                match back {
                    Envelope::EveFileWriteResult {
                        id, status, error, ..
                    } => {
                        assert_eq!(id, "id-1");
                        assert_eq!(status, "error");
                        assert_eq!(error.as_deref(), Some("resultat trop gros"));
                    }
                    _ => panic!("mauvaise variante"),
                }
            }
            _ => panic!("refus pending trop gros attendu"),
        }
        assert!(
            !pending.contains_key("id-1"),
            "suivi consomme malgre pending"
        );
    }

    #[test]
    fn persist_eve_info_exerce_et_presence_toutes_connexions() {
        // persist_eve_info exerce de bout en bout (dossier de donnees temporaire).
        let dir = std::env::temp_dir().join(format!("eve-t12-persist-info-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::env::set_var("EVE_CHAT_DIR", &dir);
        let info = serde_json::json!({
            "schema": 1,
            "settings": {"agent_name": "Eve"},
            "config_files": [{"key": "tools", "content": "contenu de test"}],
            "skills": [],
            "tools": []
        });
        persist_eve_info(&info);
        let path = eve_info_path();
        let read_back: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(read_back, info);
        let restes_tmp: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(
            restes_tmp.is_empty(),
            "aucun tmp ne doit rester : {restes_tmp:?}"
        );
        std::env::remove_var("EVE_CHAT_DIR");
        let _ = std::fs::remove_dir_all(&dir);

        // Presence : fanout All / sender 0 atteint toutes les connexions.
        let (tx, mut rx) = broadcast::channel::<Fanout>(4);
        let shared = Shared {
            history: Mutex::new(Vec::new()),
            presence: Mutex::new((1, 1)),
            tx,
            token: "test".to_string(),
            user_name: "user".to_string(),
            agent_name: "agent".to_string(),
            pending_writes: Mutex::new(HashMap::new()),
            pending_commands: Mutex::new(HashMap::new()),
            commands_history: Mutex::new(()),
        };
        broadcast_presence(&shared);
        let fan = rx.try_recv().unwrap();
        assert_eq!(fan.sender, 0);
        assert_eq!(fan.target, FanoutTarget::All);
        assert!(fanout_visible(&fan, 2, Role::Client));
        assert!(fanout_visible(&fan, 3, Role::Bridge));
        assert!(fanout_visible(&fan, 4, Role::Client));
    }

    #[test]
    fn persistance_eve_info_relu_identique() {
        let dir = std::env::temp_dir().join(format!("eve-t12-persist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("eve-info.json");
        let info = serde_json::json!({
            "schema": 1,
            "settings": {"agent_name": "Eve"},
            "config_files": [{"key": "tools", "content": "contenu de test"}],
            "skills": [],
            "tools": []
        });
        persist_json(&path, &info).unwrap();
        let read_back: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(read_back, info);
        let restes_tmp: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(
            restes_tmp.is_empty(),
            "aucun tmp ne doit rester : {restes_tmp:?}"
        );
        assert!(eve_info_path().ends_with("eve-info.json"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn relais_eve_command_vers_bridge_seulement() {
        // Requete emise par le client #2, relaiee aux bridges seuls :
        // un autre client ne la recoit pas, l'emetteur non plus.
        let fan = Fanout {
            sender: 2,
            target: FanoutTarget::Role(Role::Bridge),
            json: "{}".to_string(),
        };
        assert!(
            fanout_visible(&fan, 3, Role::Bridge),
            "le bridge doit recevoir"
        );
        assert!(
            !fanout_visible(&fan, 4, Role::Client),
            "un autre client ne recoit pas"
        );
        assert!(
            !fanout_visible(&fan, 2, Role::Client),
            "l'emetteur ne recoit pas son echo"
        );

        // Garde d'emission : seul un client relaie ; un bridge emetteur
        // est ignore ; une trame > 4 Mio est refusee avant relais.
        assert_eq!(EVE_COMMAND_MAX_FRAME, 4 * 1024 * 1024);
        assert!(eve_command_relay_allowed(Role::Client, 100));
        assert!(!eve_command_relay_allowed(Role::Bridge, 100));
        assert!(eve_command_relay_allowed(
            Role::Client,
            EVE_COMMAND_MAX_FRAME
        ));
        assert!(!eve_command_relay_allowed(
            Role::Client,
            EVE_COMMAND_MAX_FRAME + 1
        ));

        // Resultat : seule la connexion emettrice suivie par id le
        // recoit ; l'autre client ne recoit rien, aucun bridge non plus.
        let mut pending: HashMap<String, PendingCommand> = HashMap::new();
        assert_eq!(
            register_pending_command(&mut pending, "id-1", 2, "echo ok"),
            PendingCommandOutcome::Tracked
        );
        assert_eq!(
            eve_command_result_target(&pending, "id-1"),
            Some(FanoutTarget::Conn(2))
        );
        assert_eq!(eve_command_result_target(&pending, "inconnu"), None);
        let res = Fanout {
            sender: 3,
            target: FanoutTarget::Conn(2),
            json: "{}".to_string(),
        };
        assert!(
            fanout_visible(&res, 2, Role::Client),
            "l'emettrice recoit le resultat"
        );
        assert!(
            !fanout_visible(&res, 4, Role::Client),
            "l'autre client ne recoit rien"
        );
        assert!(
            !fanout_visible(&res, 5, Role::Bridge),
            "aucun bridge ne recoit le resultat"
        );
    }

    #[test]
    fn relais_resultat_vers_clients() {
        // Frontiere de confiance F3b : un eve_command emis par un role
        // bridge est ignore (aucun suivi) ; un eve_command_result emis
        // par un role client est ignore (aucun relais, suivi intact).
        let mut pending: HashMap<String, PendingCommand> = HashMap::new();
        let action = eve_command_action(Role::Bridge, 100, "id-1", "echo ok", 3, &mut pending);
        assert!(matches!(action, EveCommandAction::Ignore));
        assert!(pending.is_empty());

        assert_eq!(
            register_pending_command(&mut pending, "id-1", 2, "echo ok"),
            PendingCommandOutcome::Tracked
        );
        let action2 = eve_command_result_action(Role::Client, 100, "id-1", 2, &mut pending);
        assert!(matches!(action2, EveCommandResultAction::Ignore));
        assert_eq!(pending.get("id-1").map(|p| p.conn), Some(2));
    }

    #[test]
    fn trame_eve_command_trop_grosse_refus_explicite() {
        // Trame > 4 Mio emise par un client : refus explicite, resultat
        // synthetique (exit non nul, error + stderr explicites) a la
        // seule connexion emettrice, jamais de drop silencieux.
        let env = Envelope::EveCommand {
            id: "id-grosse".to_string(),
            cmd: "a".repeat(EVE_COMMAND_MAX_FRAME),
        };
        let frame = serde_json::to_string(&env).unwrap();
        assert!(frame.len() > EVE_COMMAND_MAX_FRAME, "trame={}", frame.len());

        let mut pending: HashMap<String, PendingCommand> = HashMap::new();
        let action = eve_command_action(
            Role::Client,
            frame.len(),
            "id-grosse",
            "echo",
            2,
            &mut pending,
        );
        match action {
            EveCommandAction::Error(fan) => {
                assert_eq!(fan.sender, 0, "emettrice serveur, pas l'echo client");
                assert_eq!(fan.target, FanoutTarget::Conn(2));
                assert!(
                    fanout_visible(&fan, 2, Role::Client),
                    "l'emettrice recoit l'erreur"
                );
                assert!(
                    !fanout_visible(&fan, 4, Role::Client),
                    "un autre client ne recoit pas"
                );
                assert!(
                    !fanout_visible(&fan, 3, Role::Bridge),
                    "aucun bridge ne recoit"
                );
                let back: Envelope = serde_json::from_str(&fan.json).unwrap();
                match back {
                    Envelope::EveCommandResult {
                        id,
                        exit,
                        stderr,
                        error,
                        ..
                    } => {
                        assert_eq!(id, "id-grosse");
                        assert_eq!(exit, Some(-1));
                        assert_eq!(error.as_deref(), Some("trame trop grosse"));
                        assert!(stderr.contains("trame trop grosse"), "stderr={stderr}");
                    }
                    _ => panic!("mauvaise variante"),
                }
            }
            _ => panic!("refus explicite attendu"),
        }
        assert!(pending.is_empty(), "une trame refusee n'est pas suivie");

        // Un bridge emetteur d'une eve_command trop grosse reste ignore.
        let mut pending2: HashMap<String, PendingCommand> = HashMap::new();
        let action2 = eve_command_action(
            Role::Bridge,
            frame.len(),
            "id-grosse",
            "echo",
            3,
            &mut pending2,
        );
        assert!(matches!(action2, EveCommandAction::Ignore));

        // Extraction d'id pour le chemin trame illisible en enveloppe.
        assert_eq!(
            extract_eve_command_id(&frame),
            Some("id-grosse".to_string())
        );
        assert_eq!(extract_eve_command_id("{pas du json"), None);
        assert_eq!(
            extract_eve_command_id("{\"type\":\"eve_command\",\"cmd\":\"x\"}"),
            None
        );
        assert_eq!(
            extract_eve_command_id("{\"type\":\"msg\",\"id\":\"x\"}"),
            None
        );
        assert_eq!(
            extract_eve_command_id("{\"type\":\"eve_command\",\"id\":\"\"}"),
            None
        );
        assert_eq!(
            extract_eve_command_result_id("{\"type\":\"eve_command_result\",\"id\":\"r1\"}"),
            Some("r1".to_string())
        );
        assert_eq!(extract_eve_command_result_id(&frame), None);
    }

    #[test]
    fn pending_commands_plafond_et_doublon_refus_explicites() {
        // Plafond 128 atteint : erreur synthetique a l'emettrice, la
        // demande n'est pas suivie, aucun refus silencieux.
        assert_eq!(EVE_COMMAND_MAX_PENDING, 128);
        let mut pending: HashMap<String, PendingCommand> = HashMap::new();
        for i in 0..EVE_COMMAND_MAX_PENDING {
            pending.insert(
                format!("id-{i}"),
                PendingCommand {
                    conn: 9,
                    cmd: "echo".to_string(),
                },
            );
        }
        assert_eq!(
            register_pending_command(&mut pending, "id-nouveau", 2, "echo ok"),
            PendingCommandOutcome::Full
        );
        let action =
            eve_command_action(Role::Client, 100, "id-nouveau", "echo ok", 2, &mut pending);
        match action {
            EveCommandAction::Error(fan) => {
                assert_eq!(fan.target, FanoutTarget::Conn(2));
                assert!(fanout_visible(&fan, 2, Role::Client));
                assert!(!fanout_visible(&fan, 4, Role::Client));
                let back: Envelope = serde_json::from_str(&fan.json).unwrap();
                match back {
                    Envelope::EveCommandResult {
                        id, exit, error, ..
                    } => {
                        assert_eq!(id, "id-nouveau");
                        assert_eq!(exit, Some(-1));
                        assert_eq!(error.as_deref(), Some("trop de demandes en attente"));
                    }
                    _ => panic!("mauvaise variante"),
                }
            }
            _ => panic!("refus explicite attendu"),
        }
        assert_eq!(pending.len(), EVE_COMMAND_MAX_PENDING);
        assert!(!pending.contains_key("id-nouveau"));

        // Id deja en attente : la seconde commande est refusee avec
        // erreur, l'emettrice et la cmd suivies ne sont pas ecrasees.
        let mut pending2: HashMap<String, PendingCommand> = HashMap::new();
        pending2.insert(
            "id-1".to_string(),
            PendingCommand {
                conn: 2,
                cmd: "echo premier".to_string(),
            },
        );
        assert_eq!(
            register_pending_command(&mut pending2, "id-1", 4, "echo second"),
            PendingCommandOutcome::Duplicate
        );
        let action2 =
            eve_command_action(Role::Client, 100, "id-1", "echo second", 4, &mut pending2);
        match action2 {
            EveCommandAction::Error(fan) => {
                assert_eq!(
                    fan.target,
                    FanoutTarget::Conn(4),
                    "la seconde emettrice recoit l'erreur"
                );
                let back: Envelope = serde_json::from_str(&fan.json).unwrap();
                match back {
                    Envelope::EveCommandResult { exit, error, .. } => {
                        assert_eq!(exit, Some(-1));
                        assert_eq!(error.as_deref(), Some("id deja en attente"));
                    }
                    _ => panic!("mauvaise variante"),
                }
            }
            _ => panic!("refus explicite attendu"),
        }
        assert_eq!(
            pending2.get("id-1").map(|p| p.conn),
            Some(2),
            "emettrice suivie non ecrasee"
        );
        assert_eq!(
            pending2.get("id-1").map(|p| p.cmd.as_str()),
            Some("echo premier"),
            "cmd suivie non ecrasee"
        );

        // Cas normal : suivi (connexion + cmd) puis relais.
        let mut pending3: HashMap<String, PendingCommand> = HashMap::new();
        assert_eq!(
            register_pending_command(&mut pending3, "id-ok", 2, "echo ok"),
            PendingCommandOutcome::Tracked
        );
        assert_eq!(pending3.get("id-ok").map(|p| p.conn), Some(2));
        assert_eq!(
            pending3.get("id-ok").map(|p| p.cmd.as_str()),
            Some("echo ok")
        );
        let action3 = eve_command_action(Role::Client, 100, "id-ok2", "echo ok", 2, &mut pending3);
        assert!(matches!(action3, EveCommandAction::Relay));
    }

    #[test]
    fn resultat_eve_command_borne_symetrique_et_id_inconnu() {
        assert_eq!(EVE_COMMAND_RESULT_MAX_FRAME, 4 * 1024 * 1024);
        assert!(eve_command_result_relay_allowed(Role::Bridge, 100));
        assert!(!eve_command_result_relay_allowed(Role::Client, 100));
        assert!(eve_command_result_relay_allowed(
            Role::Bridge,
            EVE_COMMAND_RESULT_MAX_FRAME
        ));
        assert!(!eve_command_result_relay_allowed(
            Role::Bridge,
            EVE_COMMAND_RESULT_MAX_FRAME + 1
        ));

        // Resultat > 4 Mio : non relaye tel quel ; l'emettrice suivie
        // recoit une erreur synthetique, le suivi est consomme.
        let mut pending: HashMap<String, PendingCommand> = HashMap::new();
        register_pending_command(&mut pending, "id-1", 2, "echo ok");
        let action = eve_command_result_action(
            Role::Bridge,
            EVE_COMMAND_RESULT_MAX_FRAME + 1,
            "id-1",
            3,
            &mut pending,
        );
        match action {
            EveCommandResultAction::Oversize(Some(fan)) => {
                assert_eq!(fan.sender, 0);
                assert_eq!(fan.target, FanoutTarget::Conn(2));
                assert!(fanout_visible(&fan, 2, Role::Client));
                assert!(!fanout_visible(&fan, 4, Role::Client));
                let back: Envelope = serde_json::from_str(&fan.json).unwrap();
                match back {
                    Envelope::EveCommandResult {
                        id, exit, error, ..
                    } => {
                        assert_eq!(id, "id-1");
                        assert_eq!(exit, Some(-1));
                        assert_eq!(error.as_deref(), Some("resultat trop gros"));
                    }
                    _ => panic!("mauvaise variante"),
                }
            }
            _ => panic!("refus resultat trop gros attendu"),
        }
        assert!(!pending.contains_key("id-1"), "suivi consomme");

        // Resultat trop gros avec id inconnu : aucun relais, pas d'erreur.
        let mut pending_b: HashMap<String, PendingCommand> = HashMap::new();
        let action_b = eve_command_result_action(
            Role::Bridge,
            EVE_COMMAND_RESULT_MAX_FRAME + 1,
            "inconnu",
            3,
            &mut pending_b,
        );
        assert!(matches!(action_b, EveCommandResultAction::Oversize(None)));

        // Resultat normal : relaye a l'emettrice suivie, cmd rendue
        // pour l'historique, suivi consomme.
        let mut pending2: HashMap<String, PendingCommand> = HashMap::new();
        register_pending_command(&mut pending2, "id-1", 2, "echo ok");
        let action2 = eve_command_result_action(Role::Bridge, 100, "id-1", 3, &mut pending2);
        match action2 {
            EveCommandResultAction::Relay(target, cmd) => {
                assert_eq!(target, FanoutTarget::Conn(2));
                assert_eq!(cmd, "echo ok");
            }
            _ => panic!("relais attendu"),
        }
        assert!(pending2.is_empty());

        // Id inconnu : aucun relais, suivi intact.
        let mut pending3: HashMap<String, PendingCommand> = HashMap::new();
        register_pending_command(&mut pending3, "id-1", 2, "echo ok");
        let action3 = eve_command_result_action(Role::Bridge, 100, "inconnu", 3, &mut pending3);
        assert!(matches!(action3, EveCommandResultAction::Ignore));
        assert_eq!(pending3.get("id-1").map(|p| p.conn), Some(2));
    }

    #[test]
    fn deconnexion_ne_purge_pas_pending_commands() {
        // Spec amendee : la deconnexion d'une connexion ne purge plus
        // pending_commands (pending_writes, lui, reste purge). La map
        // est bornee par le plafond 128 et chaque resultat retire son
        // entree : une commande survivant a la deconnexion de son
        // emettrice peut encore etre annulee apres reconnexion, et son
        // resultat arrete repart vers la connexion vivante (rebind).
        let mut pending: HashMap<String, PendingCommand> = HashMap::new();
        register_pending_command(&mut pending, "id-a", 2, "echo a");
        register_pending_command(&mut pending, "id-b", 2, "echo b");
        register_pending_command(&mut pending, "id-c", 4, "echo c");
        // Deconnexion de la connexion 2 : aucune purge des commandes.
        assert_eq!(pending.len(), 3);
        assert_eq!(pending.get("id-a").map(|p| p.conn), Some(2));
        assert_eq!(pending.get("id-b").map(|p| p.conn), Some(2));
        assert_eq!(pending.get("id-c").map(|p| p.conn), Some(4));
        // Le resultat d'une commande de l'emettrice partie est encore
        // relaye (et historise) au lieu d'etre perdu, puis l'entree
        // est retiree par ce resultat.
        let action = eve_command_result_action(Role::Bridge, 100, "id-a", 3, &mut pending);
        match action {
            EveCommandResultAction::Relay(target, cmd) => {
                assert_eq!(target, FanoutTarget::Conn(2));
                assert_eq!(cmd, "echo a");
            }
            _ => panic!("resultat apres deconnexion non relaye"),
        }
        assert!(!pending.contains_key("id-a"));
        assert!(pending.contains_key("id-b"));
        assert!(pending.contains_key("id-c"));
    }

    #[test]
    fn annulation_eve_command_relais_authentifie_rebind_reconnexion() {
        let mut pending: HashMap<String, PendingCommand> = HashMap::new();
        register_pending_command(&mut pending, "id-1", 2, "sleep 60");

        // Role Bridge emetteur : ignore, aucun relais, aucun rebind.
        let action = eve_command_cancel_action(Role::Bridge, 100, "id-1", 3, &mut pending);
        assert!(matches!(action, EveCommandCancelAction::Ignore));
        assert_eq!(pending.get("id-1").map(|p| p.conn), Some(2));

        // Id inconnu (ou deja termine) : aucun relais, no-op silencieux.
        let action = eve_command_cancel_action(Role::Client, 100, "inconnu", 2, &mut pending);
        assert!(matches!(action, EveCommandCancelAction::Ignore));
        assert_eq!(pending.get("id-1").map(|p| p.conn), Some(2));

        // Trame trop grosse : aucun relais (meme borne que eve_command),
        // aucun rebind.
        let action = eve_command_cancel_action(
            Role::Client,
            EVE_COMMAND_MAX_FRAME + 1,
            "id-1",
            9,
            &mut pending,
        );
        assert!(matches!(action, EveCommandCancelAction::Ignore));
        assert_eq!(pending.get("id-1").map(|p| p.conn), Some(2));

        // Nouveau comportement (spec amendee) : autre connexion que
        // l'emettrice suivie (reconnexion de l'app) : l'annulation est
        // relayee et tracked.conn est rebind sur la connexion
        // emettrice du cancel, indifferemment meme connexion ou
        // reconnexion.
        let action = eve_command_cancel_action(Role::Client, 100, "id-1", 4, &mut pending);
        assert!(matches!(action, EveCommandCancelAction::Relay));
        assert_eq!(
            pending.get("id-1").map(|p| p.conn),
            Some(4),
            "rebind sur la connexion vivante"
        );

        // Id en attente + meme connexion : relais aux bridges, rebind
        // idempotent.
        let action = eve_command_cancel_action(Role::Client, 100, "id-1", 4, &mut pending);
        assert!(matches!(action, EveCommandCancelAction::Relay));
        assert_eq!(pending.get("id-1").map(|p| p.conn), Some(4));

        // Pending conserve apres annulation : le resultat arrete doit
        // encore etre relaye, cible sur la nouvelle connexion, et
        // historise (cmd rendue).
        let action = eve_command_result_action(Role::Bridge, 100, "id-1", 3, &mut pending);
        match action {
            EveCommandResultAction::Relay(target, cmd) => {
                assert_eq!(target, FanoutTarget::Conn(4));
                assert_eq!(cmd, "sleep 60");
            }
            _ => panic!("resultat apres annulation non relaye"),
        }
        assert!(pending.is_empty());
    }

    #[test]
    fn historique_commandes_error_persiste_et_anciennes_lignes() {
        let dir =
            std::env::temp_dir().join(format!("eve-console-vm-historique-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("eve-commands.jsonl");
        // Ancienne ligne sans champ error : reste lisible et conservee.
        std::fs::write(
            &path,
            "{\"id\":\"ancien\",\"ts\":\"2026-12-21T12:00:00+01:00\",\"cmd\":\"echo ok\",\"exit\":0,\"duration_ms\":5,\"truncated\":false,\"stdout\":\"ok\\n\",\"stderr\":\"\"}\n",
        )
        .unwrap();
        // Commande arretee : error persiste tel quel.
        let stopped = eve_command_history_line(
            "id-arretee",
            "2026-12-22T11:40:00+01:00",
            "sleep 60",
            None,
            42000,
            false,
            "partiel\n",
            "",
            Some("arrêtée par l'utilisateur"),
        );
        append_eve_command_history(&path, &stopped).unwrap();
        // Commande normale : error null explicite.
        let ok = eve_command_history_line(
            "id-ok",
            "2026-12-22T11:41:00+01:00",
            "echo ok",
            Some(0),
            12,
            false,
            "ok\n",
            "",
            None,
        );
        append_eve_command_history(&path, &ok).unwrap();

        let content = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<serde_json::Value> = content
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0]["id"], "ancien");
        assert!(lines[0].get("error").is_none(), "ancienne ligne inchangee");
        assert_eq!(lines[1]["id"], "id-arretee");
        assert!(lines[1]["exit"].is_null());
        assert_eq!(lines[1]["error"], "arrêtée par l'utilisateur");
        assert_eq!(lines[2]["id"], "id-ok");
        assert!(lines[2]["error"].is_null(), "error null explicite");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn historique_commandes_rotation_20() {
        assert_eq!(EVE_COMMANDS_HISTORY_KEEP, 20);
        let dir = std::env::temp_dir().join(format!("eve-t13-historique-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("eve-commands.jsonl");
        // Ligne invalide preexistante : ignoree a la reecriture.
        std::fs::write(&path, "pas du json\n").unwrap();
        for i in 0..25 {
            let line = eve_command_history_line(
                &format!("id-{i}"),
                "2026-12-21T12:00:00+01:00",
                &format!("echo {i}"),
                Some(0),
                10 + i as u64,
                false,
                &format!("{i}\n"),
                "",
                None,
            );
            append_eve_command_history(&path, &line).unwrap();
        }
        let content = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = content.lines().filter(|l| !l.trim().is_empty()).collect();
        assert_eq!(lines.len(), 20, "rotation a 20 lignes");
        let first: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(first["id"], "id-5", "les plus recentes sont gardees");
        let last: serde_json::Value = serde_json::from_str(lines[19]).unwrap();
        assert_eq!(last["id"], "id-24");
        assert_eq!(last["cmd"], "echo 24", "cmd retrouve par id via le suivi");
        assert_eq!(last["ts"], "2026-12-21T12:00:00+01:00");
        assert_eq!(last["exit"], 0);
        assert_eq!(last["duration_ms"], 34);
        assert_eq!(last["truncated"], false);
        assert_eq!(last["stdout"], "24\n");
        assert_eq!(last["stderr"], "");
        assert!(last["error"].is_null(), "error null explicite");
        // Timeout : exit null conserve dans l'historique.
        let timeout_line = eve_command_history_line(
            "id-timeout",
            "2026-12-21T12:01:00+01:00",
            "sleep 60",
            None,
            30000,
            false,
            "",
            "",
            None,
        );
        append_eve_command_history(&path, &timeout_line).unwrap();
        let content2 = std::fs::read_to_string(&path).unwrap();
        let last2: serde_json::Value =
            serde_json::from_str(content2.lines().last().unwrap()).unwrap();
        assert_eq!(last2["id"], "id-timeout");
        assert!(last2["exit"].is_null(), "exit null (timeout) conserve");
        // Aucun tmp residuel.
        let restes: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(restes.is_empty(), "aucun tmp ne doit rester : {restes:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn t16_token_existant_dans_un_candidat_pas_de_creation() {
        // Token existant dans un candidat != dossier de données
        // (migration : EVE_DATA_DIR posé avant copie, ou env oubliée
        // après migration) : on le relit, aucun nouveau token créé
        // en silence (sinon tous les clients sont rejetés).
        let base = std::env::temp_dir().join(format!("eve-t16-token-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let data = base.join("data");
        let legacy = base.join("legacy");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("token.txt"), "ancien-token\n").unwrap();
        let candidates = vec![data.join("token.txt"), legacy.join("token.txt")];
        let (token, source, created) =
            load_or_create_token_from(&candidates, &data.join("token.txt")).unwrap();
        assert_eq!(token, "ancien-token");
        assert_eq!(source, legacy.join("token.txt"));
        assert!(!created);
        assert!(
            !data.join("token.txt").exists(),
            "aucun token ne doit être créé"
        );

        // Aucun candidat : création dans le dossier de données.
        std::fs::remove_file(legacy.join("token.txt")).unwrap();
        let (token, source, created) =
            load_or_create_token_from(&candidates, &data.join("token.txt")).unwrap();
        assert!(created);
        assert_eq!(source, data.join("token.txt"));
        assert_eq!(token.len(), 32);
        assert_eq!(
            std::fs::read_to_string(data.join("token.txt")).unwrap(),
            token
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn attribution_expediteurs_par_role() {
        assert_eq!(Role::Client.sender_name("user", "agent"), "user");
        assert_eq!(Role::Bridge.sender_name("user", "agent"), "agent");
        assert_eq!(Role::Client.sender_name("alice", "bob"), "alice");
        assert_eq!(Role::Bridge.sender_name("alice", "bob"), "bob");
    }

    #[test]
    fn token_env_prioritaire_sans_creation() {
        let base = std::env::temp_dir().join(format!("eve-token-env-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file = base.join("token.txt");
        std::fs::write(&file, "token-fichier\n").unwrap();
        let candidates = vec![file.clone()];
        // Env pose : il gagne, aucun fichier cree ni relu comme source.
        let (token, source, created) =
            resolve_token(Some(" token-env "), &candidates, &base.join("nouveau.txt")).unwrap();
        assert_eq!(token, "token-env");
        assert_eq!(source, TokenSource::Env);
        assert!(!created);
        assert!(!base.join("nouveau.txt").exists());
        // Env absent/vide : comportement fichier historique.
        let (token, source, _) = resolve_token(Some("  "), &candidates, &file).unwrap();
        assert_eq!(token, "token-fichier");
        assert_eq!(source, TokenSource::File(file));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn t16_server_log_horodate() {
        assert_eq!(
            server_log_line("2026-12-22T04:41:27+01:00", "[eve-chat-server] écoute"),
            "2026-12-22T04:41:27+01:00 [eve-chat-server] écoute"
        );
    }
}
