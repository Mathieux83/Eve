use super::*;

// ---------------------------------------------------------------------------
// v3 : protocole chat WebSocket (enveloppes du serveur Eve Chat v2)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum WsEvent {
    History(Vec<ChatMsg>),
    Msg(ChatMsg),
    TypingEve,
    Presence { eve: bool, client: bool },
    EveFileWriteResult(EveFileWriteResult),
    EveCommandResult(EveCommandResult),
    Ignored,
}

#[derive(Deserialize)]
pub(super) struct RawEnvelope {
    #[serde(rename = "type")]
    pub(super) kind: String,
    #[serde(default)]
    pub(super) messages: Vec<RawChatMsg>,
    pub(super) id: Option<String>,
    pub(super) ts: Option<String>,
    pub(super) from: Option<String>,
    pub(super) text: Option<String>,
    pub(super) eve: Option<bool>,
    pub(super) client: Option<bool>,
    #[serde(default)]
    pub(super) status: Option<String>,
    #[serde(default)]
    pub(super) new_sha256: Option<String>,
    #[serde(default)]
    pub(super) mtime: Option<String>,
    #[serde(default)]
    pub(super) backup_name: Option<String>,
    #[serde(default)]
    pub(super) current_content: Option<String>,
    #[serde(default)]
    pub(super) current_sha256: Option<String>,
    #[serde(default)]
    pub(super) current_truncated: Option<bool>,
    #[serde(default)]
    pub(super) error: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct RawChatMsg {
    pub(super) id: Option<String>,
    pub(super) ts: Option<String>,
    pub(super) from: Option<String>,
    pub(super) text: Option<String>,
}

pub(super) fn raw_to_chat(m: &RawChatMsg) -> Option<ChatMsg> {
    let id = m.id.clone().filter(|i| !i.is_empty())?;
    let text = m.text.clone()?;
    let from = m
        .from
        .as_deref()
        .filter(|f| !f.is_empty() && *f != "system")?;
    let from_eve = is_agent_sender(from, &user_name());
    Some(ChatMsg {
        id,
        from_eve,
        ts: m.ts.as_deref().and_then(parse_ts),
        text,
        pending: false,
        failed: false,
    })
}

/// Parse une enveloppe WebSocket du serveur de chat. Les types inconnus
/// (dont `status`, réservé au bridge) donnent `Ignored`.
pub fn parse_ws_envelope(json: &str) -> Result<WsEvent, String> {
    let raw: RawEnvelope =
        serde_json::from_str(json).map_err(|e| format!("enveloppe illisible : {e}"))?;
    Ok(match raw.kind.as_str() {
        "history" => WsEvent::History(raw.messages.iter().filter_map(raw_to_chat).collect()),
        "msg" => {
            let body = RawChatMsg {
                id: raw.id.clone(),
                ts: raw.ts.clone(),
                from: raw.from.clone(),
                text: raw.text.clone(),
            };
            match raw_to_chat(&body) {
                Some(m) => WsEvent::Msg(m),
                None => return Err("enveloppe msg incomplète".to_string()),
            }
        }
        "typing" => {
            if is_agent_sender(raw.from.as_deref().unwrap_or(""), &user_name()) {
                WsEvent::TypingEve
            } else {
                WsEvent::Ignored
            }
        }
        "presence" => match (raw.eve, raw.client) {
            (Some(eve), Some(client)) => WsEvent::Presence { eve, client },
            _ => return Err("enveloppe presence incomplète".to_string()),
        },
        "eve_file_write_result" => {
            let id = raw.id.clone().filter(|i| !i.is_empty());
            let status = match raw.status.as_deref() {
                // "pending" : STATUS_PENDING du protocole eve-chat (common).
                Some("pending") => Some(EveWriteStatus::Pending),
                Some("ok") => Some(EveWriteStatus::Ok),
                Some("conflict") => Some(EveWriteStatus::Conflict),
                Some("error") => Some(EveWriteStatus::Error),
                _ => None,
            };
            match (id, status) {
                (Some(id), Some(status)) => {
                    // Un conflit sans version VM complete (contenu
                    // + sha) est rejete : le dialogue Recharger ne
                    // doit jamais viser un tampon vide.
                    if status == EveWriteStatus::Conflict
                        && (raw.current_content.is_none()
                            || raw.current_sha256.as_deref().is_none_or(str::is_empty))
                    {
                        return Err(
                            "enveloppe eve_file_write_result incomplète : conflit sans version VM"
                                .to_string(),
                        );
                    }
                    let (current_content, capped) = match raw.current_content.clone() {
                        Some(c) => {
                            let (c, capped) = cap_content_bytes(c, MAX_CURRENT_CONTENT_BYTES);
                            (Some(c), capped)
                        }
                        None => (None, false),
                    };
                    WsEvent::EveFileWriteResult(EveFileWriteResult {
                        id,
                        status,
                        new_sha256: raw.new_sha256.clone().map(|s| cap_chars(s, 128)),
                        mtime: raw.mtime.clone().map(|s| cap_chars(s, 64)),
                        backup_name: raw.backup_name.clone().map(|s| cap_chars(s, 256)),
                        current_content,
                        current_sha256: raw.current_sha256.clone().map(|s| cap_chars(s, 128)),
                        // Le plafond app compte comme tronque : un
                        // contenu plafonne ne doit jamais etre
                        // recharge comme complet puis reenregistre.
                        current_truncated: raw.current_truncated.unwrap_or(false) || capped,
                        error: raw.error.clone().map(|s| cap_chars(s, 512)),
                    })
                }
                _ => return Err("enveloppe eve_file_write_result incomplète".to_string()),
            }
        }
        "eve_command_result" => WsEvent::EveCommandResult(parse_eve_command_result(json)?),
        _ => WsEvent::Ignored,
    })
}

/// Enveloppe `msg` sortante (rôle client : le serveur attribue l'expéditeur).
pub fn build_msg_envelope(id: &str, ts_rfc3339: &str, text: &str) -> String {
    serde_json::json!({
        "type": "msg",
        "id": id,
        "ts": ts_rfc3339,
        "from": user_name(),
        "text": text,
    })
    .to_string()
}

pub fn build_typing_envelope() -> String {
    serde_json::json!({ "type": "typing", "from": user_name() }).to_string()
}

/// Enveloppe `eve_file_write` sortante (T12 F3a) : `path_key` est
/// une clé de l'allowlist des 7 fichiers, jamais un chemin libre.
pub fn build_eve_file_write_envelope(
    id: &str,
    path_key: &str,
    content: &str,
    base_sha256: &str,
) -> String {
    serde_json::json!({
        "type": "eve_file_write",
        "id": id,
        "path_key": path_key,
        "content": content,
        "base_sha256": base_sha256,
    })
    .to_string()
}

/// Enveloppe `eve_command` sortante : commande bash non
/// interactive executee par le bridge sur la VM d'Eve.
pub fn build_eve_command_envelope(id: &str, cmd: &str) -> String {
    serde_json::json!({
        "type": "eve_command",
        "id": id,
        "cmd": cmd,
    })
    .to_string()
}

/// Enveloppe `eve_command_cancel` sortante : arret de la
/// commande `id` en cours (bouton Arrêter, aucun timeout).
pub fn build_eve_command_cancel_envelope(id: &str) -> String {
    serde_json::json!({
        "type": "eve_command_cancel",
        "id": id,
    })
    .to_string()
}

/// Fusionne deux listes de messages : déduplication par id (repli
/// expéditeur+horodatage+texte si id vide), ordre chronologique, derniers
/// `limit` conservés. Sert à l'écho local confirmé par l'historique/fichier.
pub fn merge_messages(
    existing: Vec<ChatMsg>,
    incoming: Vec<ChatMsg>,
    limit: usize,
) -> Vec<ChatMsg> {
    fn key(m: &ChatMsg) -> String {
        if !m.id.is_empty() {
            format!("id:{}", m.id)
        } else {
            format!(
                "fb:{}:{}:{}",
                m.from_eve,
                m.ts.map(|t| t.timestamp_millis()).unwrap_or(0),
                m.text
            )
        }
    }
    // La version entrante (confirmée serveur/fichier) remplace l'écho
    // local en attente de même clé ; l'ordre suit la première occurrence.
    let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut all: Vec<(usize, ChatMsg)> = Vec::new();
    for (seq, m) in existing.into_iter().chain(incoming).enumerate() {
        let k = key(&m);
        match index.get(&k) {
            Some(&pos) => {
                let first_seq = all[pos].0;
                all[pos] = (first_seq, m);
            }
            None => {
                index.insert(k, all.len());
                all.push((seq, m));
            }
        }
    }
    all.sort_by(|a, b| {
        let ta = a.1.ts.map(|t| t.timestamp_millis()).unwrap_or(i64::MAX);
        let tb = b.1.ts.map(|t| t.timestamp_millis()).unwrap_or(i64::MAX);
        ta.cmp(&tb).then(a.0.cmp(&b.0))
    });
    let mut msgs: Vec<ChatMsg> = all.into_iter().map(|(_, m)| m).collect();
    if msgs.len() > limit {
        msgs.drain(..msgs.len() - limit);
    }
    msgs
}
