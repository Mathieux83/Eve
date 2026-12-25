use super::*;

// ---------------------------------------------------------------------------
// Chat
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct ChatMsg {
    pub id: String,
    pub from_eve: bool,
    pub ts: Option<DateTime<FixedOffset>>,
    pub text: String,
    /// Écho local pas encore confirmé par le serveur/fichier.
    pub pending: bool,
    /// Envoi échoué (affiché, renvoyable).
    pub failed: bool,
}

#[derive(Deserialize)]
pub(super) struct RawChat {
    #[serde(rename = "type")]
    pub(super) kind: String,
    pub(super) id: Option<String>,
    pub(super) from: Option<String>,
    pub(super) ts: Option<String>,
    pub(super) text: Option<String>,
}

/// Parse `chat.jsonl` : seuls les messages (`type = msg`) sont retenus,
/// lignes invalides ignorées. Retourne les `limit` derniers, ordre chronologique.
pub fn parse_chat(jsonl: &str, limit: usize) -> Vec<ChatMsg> {
    let mut msgs: Vec<ChatMsg> = jsonl
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() {
                return None;
            }
            let raw = serde_json::from_str::<RawChat>(line).ok()?;
            if raw.kind != "msg" {
                return None;
            }
            Some(ChatMsg {
                id: raw.id.unwrap_or_default(),
                from_eve: is_agent_sender(raw.from.as_deref().unwrap_or(""), &user_name()),
                ts: raw.ts.as_deref().and_then(parse_ts),
                text: raw.text.unwrap_or_default(),
                pending: false,
                failed: false,
            })
        })
        .collect();
    if msgs.len() > limit {
        msgs.drain(..msgs.len() - limit);
    }
    msgs
}
