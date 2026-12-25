//! Chat Core (étape 5, plan §5.3/§8) : modèle message auteur/date/édition/
//! suppression douce, pièces jointes (métadonnées + hash, octets en fichiers
//! shadow), import historique v5 `chat.jsonl` en lecture seule idempotent
//! (déduplication par id + hash, divergence signalée jamais écrasée) et
//! réconciliation de la double écriture transitoire : la v5 reste la source
//! prod, le dashboard écrit en shadow Core uniquement, aucun retour vers la
//! v5 avant la bascule (étape 9). Domaine pur : journal + projection via le
//! seam `Store` côté transport, comme `plans`.
use crate::protocol::{new_ulid, now_iso, ApiError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};

pub const CHANNEL: &str = "chat";
pub const DEFAULT_CHANNEL: &str = "main";
pub const MAX_TEXT_CHARS: usize = 8_000;
pub const MAX_ATTACHMENT_BYTES: usize = 5 * 1024 * 1024;
pub const MAX_ATTACHMENTS_PER_MESSAGE: usize = 5;
/// Types de pièces jointes acceptés en shadow (images, texte, PDF, audio).
pub const ALLOWED_CONTENT_TYPES: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "text/plain",
    "application/pdf",
    "audio/mpeg",
    "audio/ogg",
    "audio/wav",
];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AttachmentMeta {
    pub file_id: String,
    pub filename: String,
    pub content_type: String,
    pub size: usize,
    pub sha256: String,
    pub uploaded_by: String,
    pub uploaded_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    pub channel: String,
    /// mathieux | eve (dérivé du kind du client, jamais du payload).
    pub author: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_client_id: Option<String>,
    pub text: String,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_at: Option<String>,
    #[serde(default)]
    pub attachment_ids: Vec<String>,
    /// v5-import | core-shadow.
    pub source: String,
    /// Hash du contenu d'origine (déduplication/divergence à l'import v5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_hash: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Chat {
    pub messages: BTreeMap<String, ChatMessage>,
    #[serde(default)]
    pub attachments: BTreeMap<String, AttachmentMeta>,
    #[serde(default)]
    pub processed: HashMap<String, Value>,
    #[serde(default)]
    pub processed_order: Vec<String>,
    /// Accusés de lecture par client : client_id -> dernier message lu.
    #[serde(default)]
    pub reads: HashMap<String, String>,
    #[serde(default)]
    pub last_import: Value,
}

fn bad(msg: &str) -> ApiError {
    ApiError::new("validation_failed", msg)
}
fn opt_str(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(|x| x.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}
pub fn valid_channel(channel: &str) -> bool {
    !channel.is_empty()
        && channel.len() <= 64
        && channel
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'))
}
/// Auteur dérivé du kind authentifié : dashboard/iPhone = Mathieux,
/// agent-vm = Eve (pont messages Eve). Tout autre kind ne peut pas écrire.
pub fn author_for_kind(kind: &str) -> Option<&'static str> {
    match kind {
        "dashboard-pc" | "iphone" => Some("mathieux"),
        "agent-vm" => Some("eve"),
        _ => None,
    }
}
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}
fn content_hash(id: &str, author: &str, ts: &str, text: &str) -> String {
    sha256_hex(format!("{id}|{author}|{ts}|{text}").as_bytes())
}

impl Chat {
    pub fn remember_command(&mut self, id: &str, response: Value) {
        if id.is_empty() {
            return;
        }
        if !self.processed.contains_key(id) {
            self.processed_order.push(id.to_string());
        }
        self.processed.insert(id.to_string(), response);
        while self.processed_order.len() > 1000 {
            let old = self.processed_order.remove(0);
            self.processed.remove(&old);
        }
    }

    fn sorted(&self, channel: &str) -> Vec<&ChatMessage> {
        let mut msgs: Vec<&ChatMessage> = self
            .messages
            .values()
            .filter(|m| m.channel == channel)
            .collect();
        msgs.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        msgs
    }

    pub fn message_view(&self, m: &ChatMessage) -> Value {
        let deleted = m.deleted_at.is_some();
        json!({
            "id": m.id,
            "channel": m.channel,
            "author": m.author,
            "author_client_id": m.author_client_id,
            // Suppression douce : tombstone, texte masqué dans toutes les vues.
            "text": if deleted { "" } else { &m.text },
            "created_at": m.created_at,
            "edited_at": m.edited_at,
            "deleted": deleted,
            "deleted_at": m.deleted_at,
            "attachments": m.attachment_ids.iter()
                .filter_map(|id| self.attachments.get(id))
                .map(|a| serde_json::to_value(a).unwrap_or(Value::Null))
                .collect::<Vec<_>>(),
            "source": m.source,
            "shadow": true,
        })
    }

    pub fn counts(&self, channel: &str) -> Value {
        let msgs: Vec<&ChatMessage> = self
            .messages
            .values()
            .filter(|m| m.channel == channel)
            .collect();
        json!({
            "total": msgs.len(),
            "imported": msgs.iter().filter(|m| m.source == "v5-import").count(),
            "core_shadow": msgs.iter().filter(|m| m.source == "core-shadow").count(),
            "deleted": msgs.iter().filter(|m| m.deleted_at.is_some()).count(),
            "attachments": self.attachments.len(),
        })
    }

    pub fn channels(&self) -> Value {
        let mut names: Vec<String> = self.messages.values().map(|m| m.channel.clone()).collect();
        names.sort();
        names.dedup();
        if !names.iter().any(|n| n == DEFAULT_CHANNEL) {
            names.insert(0, DEFAULT_CHANNEL.into());
        }
        json!({
            "source": "eve-core-chat-shadow", "shadow": true,
            "channels": names.iter().map(|n| json!({
                "channel": n, "counts": self.counts(n),
            })).collect::<Vec<_>>(),
        })
    }

    /// Historique paginé chronologique. `cursor` = id du dernier message de
    /// la page précédente (page suivante) ; `before_id` = page d'historique
    /// juste avant ce message (scroll arrière UI).
    pub fn list(
        &self,
        channel: &str,
        cursor: &str,
        before_id: &str,
        limit: usize,
    ) -> Result<Value, ApiError> {
        if !valid_channel(channel) {
            return Err(bad("channel invalide (a-z0-9-_ , 64 max)"));
        }
        let limit = limit.clamp(1, 500);
        let all = self.sorted(channel);
        let (page, next_cursor): (Vec<&ChatMessage>, Option<String>) = if !before_id.is_empty() {
            let pos = all
                .iter()
                .position(|m| m.id == before_id)
                .ok_or_else(|| ApiError::new("not_found", "before_id inconnu"))?;
            let start = pos.saturating_sub(limit);
            (all[start..pos].to_vec(), None)
        } else {
            let start = if cursor.is_empty() {
                0
            } else {
                all.iter()
                    .position(|m| m.id == cursor)
                    .map(|p| p + 1)
                    .ok_or_else(|| ApiError::new("not_found", "cursor inconnu"))?
            };
            let end = (start + limit).min(all.len());
            let next = if end < all.len() {
                Some(all[end - 1].id.clone())
            } else {
                None
            };
            (all[start..end].to_vec(), next)
        };
        Ok(json!({
            "source": "eve-core-chat-shadow", "shadow": true,
            "channel": channel,
            "messages": page.iter().map(|m| self.message_view(m)).collect::<Vec<_>>(),
            "next_cursor": next_cursor,
            "counts": self.counts(channel),
            "last_import": self.last_import,
        }))
    }

    /// Snapshot WSS : derniers messages du canal + compteurs + lectures.
    pub fn snapshot(&self, channel: &str, limit: usize) -> Value {
        let all = self.sorted(channel);
        let start = all.len().saturating_sub(limit.clamp(1, 500));
        json!({
            "source": "eve-core-chat-shadow", "shadow": true,
            "channel": channel,
            "messages": all[start..].iter().map(|m| self.message_view(m)).collect::<Vec<_>>(),
            "counts": self.counts(channel),
            "reads": self.reads,
            "last_import": self.last_import,
        })
    }
}

impl Chat {
    /// Import historique v5 (lecture seule, idempotent) : lignes
    /// `{id, from, text, ts, type:"msg"}`. Déduplication par id ; même id
    /// avec un hash différent = divergence comptée, original jamais écrasé.
    /// Retourne (rapport compteurs, vues des messages ajoutés).
    pub fn import_v5_text(&mut self, source: &str, text: &str) -> (Value, Vec<Value>) {
        let (mut total, mut added, mut duplicates, mut divergences, mut invalid) =
            (0usize, 0usize, 0usize, 0usize, 0usize);
        let mut added_views = Vec::new();
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            total += 1;
            let parsed: Result<Value, _> = serde_json::from_str(line);
            let Ok(v) = parsed else {
                invalid += 1;
                continue;
            };
            let (Some(id), Some(from), Some(body), Some(ts)) = (
                opt_str(&v, "id"),
                opt_str(&v, "from"),
                v.get("text")
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string()),
                opt_str(&v, "ts"),
            ) else {
                invalid += 1;
                continue;
            };
            // Auteurs v5 historiques en minuscules, récents capitalisés
            // (Eve/Mathieux prouvés 25/12) : normalisation avant contrôle.
            let from = from.to_lowercase();
            if v.get("type").and_then(|x| x.as_str()).unwrap_or("msg") != "msg"
                || !matches!(from.as_str(), "mathieux" | "eve")
                || !valid_id(&id)
            {
                invalid += 1;
                continue;
            }
            let hash = content_hash(&id, &from, &ts, &body);
            if let Some(existing) = self.messages.get(&id) {
                if existing.content_hash.as_deref() == Some(hash.as_str()) {
                    duplicates += 1;
                } else {
                    divergences += 1;
                }
                continue;
            }
            let msg = ChatMessage {
                id: id.clone(),
                channel: DEFAULT_CHANNEL.into(),
                author: from,
                author_client_id: None,
                text: body,
                created_at: ts,
                edited_at: None,
                deleted_at: None,
                attachment_ids: vec![],
                source: "v5-import".into(),
                content_hash: Some(hash),
            };
            added_views.push(self.message_view(&msg));
            self.messages.insert(id, msg);
            added += 1;
        }
        let report = json!({
            "source": source, "at": now_iso(),
            "total_lines": total, "added": added,
            "duplicates": duplicates, "divergences": divergences,
            "invalid": invalid, "replayed": added == 0,
        });
        self.last_import = report.clone();
        (report, added_views)
    }

    fn check_text(text: &str) -> Result<String, ApiError> {
        let text = text.trim().to_string();
        if text.is_empty() {
            return Err(bad("text requis (non vide)"));
        }
        if text.chars().count() > MAX_TEXT_CHARS {
            return Err(bad("text trop long (8000 caractères max)"));
        }
        Ok(text)
    }

    /// Post shadow. Id client optionnel : même id + même auteur = doublon
    /// rejoué sans création (reconnexion sans perte ni doublon).
    pub fn post(
        &mut self,
        author: &str,
        client_id: &str,
        payload: &Value,
    ) -> Result<(Value, bool), ApiError> {
        let channel = opt_str(payload, "channel").unwrap_or_else(|| DEFAULT_CHANNEL.into());
        if !valid_channel(&channel) {
            return Err(bad("channel invalide (a-z0-9-_ , 64 max)"));
        }
        let text = Self::check_text(
            payload
                .get("text")
                .and_then(|v| v.as_str())
                .ok_or_else(|| bad("text requis"))?,
        )?;
        let attachment_ids: Vec<String> = payload
            .get("attachment_ids")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        if attachment_ids.len() > MAX_ATTACHMENTS_PER_MESSAGE {
            return Err(bad("trop de pièces jointes (5 max)"));
        }
        for id in &attachment_ids {
            // Propriete : seule une piece uploadee par le meme auteur
            // peut etre referencee (iphone/dashboard = mathieux, eve
            // separee) ; meme erreur qu'un id inconnu, pas d'oracle.
            match self.attachments.get(id) {
                Some(meta) if meta.uploaded_by == author => {}
                _ => return Err(bad("attachment_id inconnu (upload API d'abord)")),
            }
        }
        let id = opt_str(payload, "id").unwrap_or_else(new_ulid);
        if !valid_id(&id) {
            return Err(bad("id message invalide"));
        }
        if let Some(existing) = self.messages.get(&id) {
            if existing.author == author {
                return Ok((self.message_view(existing), true));
            }
            return Err(ApiError::new(
                "conflict",
                "id message déjà utilisé par un autre auteur",
            ));
        }
        let msg = ChatMessage {
            id: id.clone(),
            channel,
            author: author.into(),
            author_client_id: Some(client_id.into()),
            text,
            created_at: now_iso(),
            edited_at: None,
            deleted_at: None,
            attachment_ids,
            source: "core-shadow".into(),
            content_hash: None,
        };
        let view = self.message_view(&msg);
        self.messages.insert(id, msg);
        Ok((view, false))
    }

    fn own_message(&mut self, author: &str, payload: &Value) -> Result<&mut ChatMessage, ApiError> {
        let id = opt_str(payload, "message_id")
            .or_else(|| opt_str(payload, "id"))
            .ok_or_else(|| bad("message_id requis"))?;
        let msg = self
            .messages
            .get_mut(&id)
            .ok_or_else(|| ApiError::new("not_found", "message inconnu"))?;
        if msg.author != author {
            return Err(ApiError::forbidden_scope("chat:write").with_details(json!({
                "reason": "not_author", "message_id": id,
            })));
        }
        Ok(msg)
    }

    pub fn edit(&mut self, author: &str, payload: &Value) -> Result<Value, ApiError> {
        let text = Self::check_text(
            payload
                .get("text")
                .and_then(|v| v.as_str())
                .ok_or_else(|| bad("text requis"))?,
        )?;
        let msg = self.own_message(author, payload)?;
        if msg.deleted_at.is_some() {
            return Err(ApiError::new(
                "conflict",
                "message supprimé : édition refusée",
            ));
        }
        msg.text = text;
        msg.edited_at = Some(now_iso());
        let snapshot = msg.clone();
        Ok(self.message_view(&snapshot))
    }

    /// Suppression douce : tombstone conservé, texte masqué dans les vues.
    pub fn delete(&mut self, author: &str, payload: &Value) -> Result<Value, ApiError> {
        let msg = self.own_message(author, payload)?;
        if msg.deleted_at.is_none() {
            msg.deleted_at = Some(now_iso());
        }
        let snapshot = msg.clone();
        Ok(self.message_view(&snapshot))
    }

    pub fn mark_read(&mut self, client_id: &str, payload: &Value) -> Result<Value, ApiError> {
        let message_id = opt_str(payload, "up_to_message_id")
            .or_else(|| opt_str(payload, "message_id"))
            .ok_or_else(|| bad("up_to_message_id requis"))?;
        if !self.messages.contains_key(&message_id) {
            return Err(ApiError::new("not_found", "message inconnu"));
        }
        self.reads.insert(client_id.into(), message_id.clone());
        Ok(json!({
            "client_id": client_id, "up_to_message_id": message_id,
            "channel": opt_str(payload, "channel").unwrap_or_else(|| DEFAULT_CHANNEL.into()),
        }))
    }
}

/// Nom de fichier sûr : basename seul, aucun séparateur ni `..`.
pub fn safe_filename(raw: &str) -> Option<String> {
    let name = raw.trim().replace('\\', "/");
    let base = name.rsplit('/').next()?.trim();
    if base.is_empty() || base.len() > 128 || base == "." || base == ".." {
        return None;
    }
    if base.chars().any(|c| c.is_control()) {
        return None;
    }
    Some(base.to_string())
}

/// Valide une pièce jointe avant stockage shadow (taille/type/hash côté
/// transport après décodage). Retourne (filename sûr, content_type).
pub fn validate_attachment(
    filename: &str,
    content_type: &str,
) -> Result<(String, String), ApiError> {
    let filename = safe_filename(filename).ok_or_else(|| bad("filename invalide"))?;
    let content_type = content_type.trim().to_lowercase();
    if !ALLOWED_CONTENT_TYPES.contains(&content_type.as_str()) {
        return Err(bad(
            "content_type refusé (image/png|jpeg|gif|webp, text/plain, application/pdf, audio/*)",
        )
        .with_details(json!({"allowed": ALLOWED_CONTENT_TYPES})));
    }
    Ok((filename, content_type))
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Décodage base64 standard borné (pas de dépendance nouvelle).
pub fn base64_decode(input: &str) -> Result<Vec<u8>, ApiError> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.is_empty() || !clean.len().is_multiple_of(4) {
        return Err(bad("content_base64 invalide"));
    }
    let val = |b: u8| -> Result<u32, ApiError> {
        B64.iter()
            .position(|&c| c == b)
            .map(|p| p as u32)
            .ok_or_else(|| bad("content_base64 invalide"))
    };
    let mut out = Vec::with_capacity(clean.len() / 4 * 3);
    for chunk in clean.chunks(4) {
        let pad = chunk.iter().filter(|&&b| b == b'=').count();
        if pad > 2 || (pad > 0 && chunk[..4 - pad].contains(&b'=')) {
            return Err(bad("content_base64 invalide"));
        }
        let mut acc: u32 = 0;
        for &b in chunk {
            acc = (acc << 6) | if b == b'=' { 0 } else { val(b)? };
        }
        out.push((acc >> 16) as u8);
        if pad < 2 {
            out.push((acc >> 8) as u8);
        }
        if pad < 1 {
            out.push(acc as u8);
        }
    }
    if out.len() > MAX_ATTACHMENT_BYTES {
        return Err(ApiError::new(
            "frame_too_large",
            "pièce jointe trop grande (5 Mio max)",
        ));
    }
    Ok(out)
}

/// Encodage base64 standard (octets PTY etape 8, pas de dependance).
pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let acc = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(B64[(acc >> 18) as usize & 63] as char);
        out.push(B64[(acc >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            B64[(acc >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64[acc as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_idempotent_doublon_divergence_invalide() {
        let mut chat = Chat::default();
        let text = concat!(
            "{\"id\":\"a1\",\"from\":\"mathieux\",\"text\":\"salut\",\"ts\":\"2026-12-20T20:00:00Z\",\"type\":\"msg\"}\n",
            "{\"id\":\"a1\",\"from\":\"mathieux\",\"text\":\"salut\",\"ts\":\"2026-12-20T20:00:00Z\",\"type\":\"msg\"}\n",
            "{\"id\":\"b2\",\"from\":\"eve\",\"text\":\"yo\",\"ts\":\"2026-12-20T20:01:00Z\",\"type\":\"msg\"}\n",
            "pas json\n",
            "{\"id\":\"c3\",\"from\":\"intrus\",\"text\":\"x\",\"ts\":\"2026-12-20T20:02:00Z\",\"type\":\"msg\"}\n",
            "{\"id\":\"d4\",\"from\":\"Eve\",\"text\":\"capitalise\",\"ts\":\"2026-12-22T17:13:05Z\",\"type\":\"msg\"}\n",
            "{\"id\":\"e5\",\"from\":\"Mathieux\",\"text\":\"aussi\",\"ts\":\"2026-12-22T17:14:05Z\",\"type\":\"msg\"}\n",
        );
        let (report, added) = chat.import_v5_text("test", text);
        assert_eq!(report["added"], 4);
        assert_eq!(chat.messages["d4"].author, "eve");
        assert_eq!(chat.messages["e5"].author, "mathieux");
        assert_eq!(report["duplicates"], 1);
        assert_eq!(report["invalid"], 2);
        assert_eq!(added.len(), 4);
        let (report2, added2) = chat.import_v5_text("test", text);
        assert_eq!(report2["added"], 0);
        assert_eq!(report2["replayed"], true);
        assert!(added2.is_empty());
        // Divergence même id : comptée, original conservé.
        let divergent = "{\"id\":\"a1\",\"from\":\"mathieux\",\"text\":\"AUTRE\",\"ts\":\"2026-12-20T20:00:00Z\",\"type\":\"msg\"}\n";
        let (report3, _) = chat.import_v5_text("test", divergent);
        assert_eq!(report3["divergences"], 1);
        assert_eq!(chat.messages["a1"].text, "salut");
    }

    #[test]
    fn post_doublon_edit_delete_auteur_seul() {
        let mut chat = Chat::default();
        let payload = json!({"text": "bonjour", "id": "m1"});
        let (view, dup) = chat.post("mathieux", "dashboard-pc", &payload).unwrap();
        assert!(!dup);
        assert_eq!(view["author"], "mathieux");
        let (_, dup2) = chat.post("mathieux", "dashboard-pc", &payload).unwrap();
        assert!(dup2);
        assert_eq!(chat.messages.len(), 1);
        assert!(chat.post("eve", "agent-vm", &payload).is_err());
        assert!(chat
            .edit("eve", &json!({"message_id": "m1", "text": "x"}))
            .is_err());
        let edited = chat
            .edit(
                "mathieux",
                &json!({"message_id": "m1", "text": "bonjour !"}),
            )
            .unwrap();
        assert!(edited["edited_at"].is_string());
        let deleted = chat
            .delete("mathieux", &json!({"message_id": "m1"}))
            .unwrap();
        assert_eq!(deleted["deleted"], true);
        assert_eq!(deleted["text"], "");
        assert_eq!(
            chat.edit("mathieux", &json!({"message_id": "m1", "text": "z"}))
                .unwrap_err()
                .code,
            "conflict"
        );
    }

    #[test]
    fn pieces_jointes_validation_base64_limites() {
        assert_eq!(base64_decode("Ym9uam91cg==").unwrap(), b"bonjour");
        assert_eq!(base64_encode(b"bonjour"), "Ym9uam91cg==");
        assert_eq!(base64_encode(b"ls\n"), "bHMK");
        assert_eq!(base64_encode(&[0xff, 0x00, 0x03]), "/wAD");
        assert_eq!(
            base64_decode(&base64_encode(&[0u8, 1, 2, 250, 251])).unwrap(),
            vec![0, 1, 2, 250, 251]
        );
        assert_eq!(
            sha256_hex(b"bonjour"),
            "2cb4b1431b84ec15d35ed83bb927e27e8967d75f4bcd9cc4b25c8d879ae23e18"
        );
        assert!(base64_decode("!!!").is_err());
        assert!(base64_decode("YQ").is_err());
        assert_eq!(safe_filename("..\\..\\evil.txt").unwrap(), "evil.txt");
        assert!(safe_filename("..").is_none());
        assert!(validate_attachment("a.exe", "application/x-msdownload").is_err());
        assert!(validate_attachment("a.png", "image/png").is_ok());
        assert_eq!(author_for_kind("dashboard-pc"), Some("mathieux"));
        assert_eq!(author_for_kind("agent-vm"), Some("eve"));
        assert_eq!(author_for_kind("inconnu"), None);
    }

    #[test]
    fn piece_jointe_propriete_auteur_seul() {
        let mut chat = Chat::default();
        chat.attachments.insert(
            "f-eve".into(),
            AttachmentMeta {
                file_id: "f-eve".into(),
                filename: "n.txt".into(),
                content_type: "text/plain".into(),
                size: 1,
                sha256: "x".into(),
                uploaded_by: "eve".into(),
                uploaded_at: "2026-12-25T00:00:00Z".into(),
            },
        );
        let payload = json!({"text": "vol", "attachment_ids": ["f-eve"]});
        assert!(chat.post("mathieux", "iphone", &payload).is_err());
        let (view, _) = chat.post("eve", "agent-vm", &payload).unwrap();
        assert_eq!(view["attachments"][0]["file_id"], "f-eve");
    }
}
