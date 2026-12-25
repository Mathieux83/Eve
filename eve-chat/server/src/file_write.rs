//! Relais eve_file_write : bornes, pending, actions resultat.

use super::*;

/// Borne de trame eve_file_write cote serveur. Le bridge borne le
/// contenu a 512 Kio (524 288 octets), mais le pire cas echappe est
/// bien plus gros : un contenu de caracteres de controle est echappe
/// en \uXXXX (6 octets par caractere) par serde_json, soit
/// 524 288 * 6 = 3 145 728 octets, plus ~140 octets d'enveloppe
/// (id, path_key, base_sha256) = 3 145 868 octets. La borne de
/// 4 Mio (4 194 304) couvre ce pire cas legal avec marge ; une
/// borne de 1 Mio droppait silencieusement un contenu legal.
pub(crate) const EVE_FILE_WRITE_MAX_FRAME: usize = 4 * 1024 * 1024;

/// Borne symetrique des resultats eve_file_write_result relayes
/// (le bridge borne deja ; defense en profondeur cote serveur).
pub(crate) const EVE_FILE_WRITE_RESULT_MAX_FRAME: usize = 4 * 1024 * 1024;

/// Borne du snapshot eve_info serialise accepte (les 7 fichiers de
/// configuration legitimes depassent largement 64 Kio).
pub(crate) const EVE_INFO_MAX_SERIALIZED: usize = 4 * 1024 * 1024;

/// Nombre maximal de demandes d'ecriture en attente de resultat.
pub(crate) const EVE_FILE_WRITE_MAX_PENDING: usize = 128;

/// Une trame eve_file_write doit-elle etre relayee ? Seul le role
/// client (l'app) emet des demandes ; un bridge emetteur est ignore,
/// et une trame trop grosse est refusee avant relais.
pub(crate) fn eve_file_write_relay_allowed(role: Role, frame_len: usize) -> bool {
    role == Role::Client && frame_len <= EVE_FILE_WRITE_MAX_FRAME
}

/// Un resultat eve_file_write_result doit-il etre relaye ? Seul le
/// role bridge emet des resultats ; un resultat trop gros n'est
/// jamais relaye tel quel.
pub(crate) fn eve_file_write_result_relay_allowed(role: Role, frame_len: usize) -> bool {
    role == Role::Bridge && frame_len <= EVE_FILE_WRITE_RESULT_MAX_FRAME
}

/// Resultat d'erreur synthetique (refus explicite du serveur).
pub(crate) fn eve_file_write_error_json(id: &str, error: &str) -> String {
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
pub(crate) fn eve_file_write_error_fanout(conn_id: u64, id: &str, error: &str) -> Fanout {
    Fanout {
        sender: 0,
        target: FanoutTarget::Conn(conn_id),
        json: eve_file_write_error_json(id, error),
    }
}

/// Extrait l'id d'une trame eve_file_write illisible en enveloppe
/// (chemin refus explicite des trames trop grosses). None si la
/// trame n'est pas une eve_file_write ou si l'id est absent/vide.
pub(crate) fn extract_eve_file_write_id(text: &str) -> Option<String> {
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
pub(crate) enum PendingWriteOutcome {
    Tracked,
    Duplicate,
    Full,
}

/// Enregistre une demande en attente. Un id deja en attente n'est
/// jamais ecrase (l'emettrice suivie reste la premiere) ; le plafond
/// refuse explicitement au lieu de dropper en silence.
pub(crate) fn register_pending_write(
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
pub(crate) enum EveFileWriteAction {
    /// Relayer aux bridges (demande suivie dans pending_writes).
    Relay,
    /// Refus explicite : diffuser ce resultat error a l'emettrice.
    Error(Fanout),
    /// Ignorer (role non client).
    Ignore,
}

pub(crate) fn eve_file_write_action(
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
pub(crate) enum EveFileWriteResultAction {
    /// Relayer le resultat a la cible (emettrice suivie).
    Relay(FanoutTarget),
    /// Resultat trop gros : ne pas relayer tel quel ; erreur
    /// synthetique a l'emettrice suivie si elle existe.
    Oversize(Option<Fanout>),
    /// Ignorer (role non bridge ou id inconnu).
    Ignore,
}

pub(crate) fn eve_file_write_result_action(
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
pub(crate) fn eve_info_valide(info: &serde_json::Value) -> bool {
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
pub(crate) fn eve_info_persist_allowed(role: Role, info: &serde_json::Value) -> bool {
    role == Role::Bridge && eve_info_valide(info)
}

/// Cible du resultat d'une ecriture : la connexion emettrice suivie
/// par id. Id inconnu (emettrice partie, id forge) : aucun relais —
/// le contenu d'un resultat "conflict" ne fuit vers aucun autre client.
pub(crate) fn eve_file_write_result_target(
    pending: &HashMap<String, u64>,
    id: &str,
) -> Option<FanoutTarget> {
    pending.get(id).map(|conn| FanoutTarget::Conn(*conn))
}
