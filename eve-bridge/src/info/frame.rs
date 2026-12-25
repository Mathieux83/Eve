use super::*;

/// Plafond d'une trame WS `eve_file_write` avant désérialisation.
/// Aligné sur la borne serveur (`EVE_FILE_WRITE_MAX_FRAME`) : le
/// contenu est borné à 512 Kio, mais le pire cas échappé est bien
/// plus gros — un contenu de caractères de contrôle est échappé en
/// `\uXXXX` (6 octets par caractère) par serde_json, soit
/// 524 288 × 6 = 3 145 728 octets, plus ~140 octets d'enveloppe
/// (id, path_key, base_sha256) = 3 145 868 octets. La borne de
/// 4 Mio (4 194 304) couvre ce pire cas légal avec marge ; une
/// borne de 1 Mio refusait un contenu légal.
pub const MAX_WS_FRAME_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, serde::Deserialize)]
pub(super) struct LightFrame {
    #[serde(rename = "type")]
    pub(super) kind: Option<String>,
    pub(super) id: Option<String>,
}

/// Type et id d'une trame, sans désérialiser son contenu.
pub fn frame_kind_and_id(text: &str) -> (Option<String>, Option<String>) {
    match serde_json::from_str::<LightFrame>(text) {
        Ok(frame) => (frame.kind, frame.id),
        Err(_) => (None, None),
    }
}

/// Borne WS : une trame `eve_file_write` de plus de 4 Mio est refusée
/// en `error` avant toute désérialisation complète du contenu
/// (seuls type/id sont lus). `None` si la trame peut continuer.
/// La borne ne vise que `eve_file_write` : les autres trames
/// entrantes (chat, typing, présence) ne sont pas concernées.
pub fn oversized_eve_file_write_error(text: &str) -> Option<serde_json::Value> {
    if text.len() <= MAX_WS_FRAME_BYTES {
        return None;
    }
    let (kind, id) = frame_kind_and_id(text);
    if kind.as_deref() != Some("eve_file_write") {
        return None;
    }
    Some(result_error(
        id.as_deref().unwrap_or(""),
        "trame trop volumineuse (> 4 Mio)",
    ))
}
