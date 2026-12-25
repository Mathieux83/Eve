//! Relais eve_command : bornes, pending, annulation, resultat.

use super::*;

/// Borne de trame eve_command cote serveur (meme borne que F3a :
/// defense en profondeur ; une commande legitime fait quelques
/// centaines d'octets).
pub(crate) const EVE_COMMAND_MAX_FRAME: usize = 4 * 1024 * 1024;

/// Borne symetrique des resultats eve_command_result relayes
/// (le bridge plafonne stdout a 16 Kio et stderr a 4 Kio).
pub(crate) const EVE_COMMAND_RESULT_MAX_FRAME: usize = 4 * 1024 * 1024;

/// Nombre maximal de commandes en attente de resultat.
pub(crate) const EVE_COMMAND_MAX_PENDING: usize = 128;

/// Lignes conservees dans l'historique eve-commands.jsonl (F3b).
pub(crate) const EVE_COMMANDS_HISTORY_KEEP: usize = 20;

/// Une commande en attente : connexion emettrice (cible du resultat)
/// et cmd d'origine (retrouvee par id pour l'historique).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingCommand {
    pub(crate) conn: u64,
    pub(crate) cmd: String,
}

/// Une trame eve_command doit-elle etre relayee ? Seul le role
/// client (l'app) emet des commandes ; un bridge emetteur est
/// ignore (frontiere de confiance F3b), et une trame trop grosse
/// est refusee avant relais.
pub(crate) fn eve_command_relay_allowed(role: Role, frame_len: usize) -> bool {
    role == Role::Client && frame_len <= EVE_COMMAND_MAX_FRAME
}

/// Un resultat eve_command_result doit-il etre relaye ? Seul le
/// role bridge emet des resultats ; un resultat trop gros n'est
/// jamais relaye tel quel.
pub(crate) fn eve_command_result_relay_allowed(role: Role, frame_len: usize) -> bool {
    role == Role::Bridge && frame_len <= EVE_COMMAND_RESULT_MAX_FRAME
}

/// Resultat d'erreur synthetique (refus explicite du serveur) :
/// exit -1, message repris dans error et stderr pour rester
/// explicite cote app quel que soit le champ affiche.
pub(crate) fn eve_command_error_json(id: &str, error: &str) -> String {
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
pub(crate) fn eve_command_error_fanout(conn_id: u64, id: &str, error: &str) -> Fanout {
    Fanout {
        sender: 0,
        target: FanoutTarget::Conn(conn_id),
        json: eve_command_error_json(id, error),
    }
}

/// Extrait l'id d'une trame du type donne, illisible en enveloppe
/// (chemin refus explicite des trames trop grosses). None si la
/// trame n'est pas de ce type ou si l'id est absent/vide.
pub(crate) fn extract_typed_id(text: &str, expected_type: &str) -> Option<String> {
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

pub(crate) fn extract_eve_command_id(text: &str) -> Option<String> {
    extract_typed_id(text, "eve_command")
}

pub(crate) fn extract_eve_command_result_id(text: &str) -> Option<String> {
    extract_typed_id(text, "eve_command_result")
}

/// Issue de l'enregistrement d'une commande dans pending_commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingCommandOutcome {
    Tracked,
    Duplicate,
    Full,
}

/// Enregistre une commande en attente. Un id deja en attente n'est
/// jamais ecrase (emettrice et cmd suivies restent les premieres) ;
/// le plafond refuse explicitement au lieu de dropper en silence.
pub(crate) fn register_pending_command(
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
pub(crate) enum EveCommandAction {
    /// Relayer aux bridges (commande suivie dans pending_commands).
    Relay,
    /// Refus explicite : diffuser ce resultat error a l'emettrice.
    Error(Fanout),
    /// Ignorer (role non client).
    Ignore,
}

pub(crate) fn eve_command_action(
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
pub(crate) enum EveCommandCancelAction {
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
pub(crate) fn eve_command_cancel_action(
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
pub(crate) enum EveCommandResultAction {
    /// Relayer le resultat a la cible (emettrice suivie) ; la cmd
    /// suivie est rendue pour la ligne d'historique.
    Relay(FanoutTarget, String),
    /// Resultat trop gros : ne pas relayer tel quel ; erreur
    /// synthetique a l'emettrice suivie si elle existe.
    Oversize(Option<Fanout>),
    /// Ignorer (role non bridge ou id inconnu).
    Ignore,
}

pub(crate) fn eve_command_result_action(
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
pub(crate) fn eve_command_result_target(
    pending: &HashMap<String, PendingCommand>,
    id: &str,
) -> Option<FanoutTarget> {
    pending
        .get(id)
        .map(|tracked| FanoutTarget::Conn(tracked.conn))
}
