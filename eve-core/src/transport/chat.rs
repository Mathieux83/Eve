//! Commandes chat shadow, pieces jointes, reconciliation et import v5 (etape 5).
use super::*;

impl AppState {
    pub fn persist_chat(&self) -> Result<(), String> {
        let chat = self.chat.read().unwrap();
        self.persist_chat_inner(&chat)
    }

    pub(super) fn persist_chat_inner(&self, chat: &Chat) -> Result<(), String> {
        let value = serde_json::to_value(chat).map_err(|e| e.to_string())?;
        self.hub
            .store()
            .save_projection("chat", &value)
            .map_err(|e| format!("projection chat: {e}"))
    }

    /// Porte d'ecriture Chat shadow : scope chat:write requis,
    /// dashboard-pc et iphone auteur mathieux, agent-vm auteur eve.
    /// Pour iphone, chat:write est la seule ecriture du clamp de
    /// scopes (auth::IPHONE_SCOPES) : tout le reste reste refuse.
    /// Sans TLS, loopback seul (meme politique que registre/plans).
    pub fn chat_write_gate(
        &self,
        principal: &Principal,
        peer: SocketAddr,
    ) -> Result<&'static str, ApiError> {
        principal.require("chat:write")?;
        let author = crate::chat::author_for_kind(&principal.kind).ok_or_else(|| {
            ApiError::forbidden_scope("chat:write").with_details(json!({
                "reason": "kind_sans_auteur_chat", "client_kind": principal.kind
            }))
        })?;
        if self.cfg.tls_cert.is_none() && !peer.ip().is_loopback() {
            return Err(ApiError::forbidden_scope("chat:write").with_details(json!({
                "reason": "write_loopback_only_tls_pending",
                "tls": self.cfg.tls_mode(), "peer": peer.ip().to_string()
            })));
        }
        Ok(author)
    }

    pub(super) fn publish_chat_event(&self, typ: &str, payload: Value) {
        let env = self.hub.event(typ, crate::chat::CHANNEL, payload);
        if let Err(e) = self.hub.publish(env) {
            log(&format!("publish {typ} échoué : {e}"));
        }
    }

    /// Commande Chat (WS ou API) : idempotence, persistance avant OK, delta
    /// journalisé seq (replay/resync), typing/read éphémères coalescés.
    /// Écriture shadow uniquement : rien n'est écrit vers la v5 prod.
    pub fn apply_chat_command(
        &self,
        principal: &Principal,
        peer: SocketAddr,
        typ: &str,
        payload: &Value,
        command_id: &str,
    ) -> Result<Value, ApiError> {
        if typ == "chat.typing" {
            let author = self.chat_write_gate(principal, peer)?;
            let channel = payload
                .get("channel")
                .and_then(|v| v.as_str())
                .unwrap_or(crate::chat::DEFAULT_CHANNEL)
                .to_string();
            if !crate::chat::valid_channel(&channel) {
                return Err(ApiError::new("validation_failed", "channel invalide"));
            }
            let env = self.hub.event(
                "chat.typing_changed",
                crate::chat::CHANNEL,
                json!({
                    "channel": channel, "author": author,
                    "client_id": principal.client_id,
                    "typing": payload.get("typing").and_then(|v| v.as_bool()).unwrap_or(true),
                    "coalesce_key": format!("typing-{author}"), "shadow": true,
                }),
            );
            self.hub.publish_coalesced_ephemeral(env);
            return Ok(json!({"ok": true, "type": typ, "shadow": true}));
        }
        if typ == "chat.read" {
            principal.require("chat:read")?;
            let view = {
                let mut chat = self.chat.write().unwrap();
                let view = chat.mark_read(&principal.client_id, payload)?;
                self.persist_chat_inner(&chat).map_err(|e| {
                    ApiError::new("internal", "Persistance du chat échouée")
                        .with_details(json!({"cause": e}))
                })?;
                view
            };
            let env = self.hub.event(
                "chat.read_changed",
                crate::chat::CHANNEL,
                json!({
                    "channel": view["channel"], "client_id": principal.client_id,
                    "up_to_message_id": view["up_to_message_id"],
                    "coalesce_key": format!("read-{}", principal.client_id),
                    "shadow": true,
                }),
            );
            self.hub.publish_coalesced_ephemeral(env);
            return Ok(json!({"ok": true, "type": typ, "read": view, "shadow": true}));
        }
        let author = self.chat_write_gate(principal, peer)?;
        let (mut response, event) = {
            let mut chat = self.chat.write().unwrap();
            // Idempotence par client : un id de commande d'un autre
            // appareil ne rejoue ni ne supprime l'envoi de celui-ci.
            let command_key = format!("{}:{}", principal.client_id, command_id);
            if !command_id.is_empty() {
                if let Some(previous) = chat.processed.get(&command_key) {
                    let mut replayed = previous.clone();
                    replayed["replayed"] = json!(true);
                    return Ok(replayed);
                }
            }
            let (message, duplicate, event_typ) = match typ {
                "chat.post" => {
                    let (view, duplicate) = chat.post(author, &principal.client_id, payload)?;
                    (view, duplicate, "chat.message_posted")
                }
                "chat.edit" => (chat.edit(author, payload)?, false, "chat.message_edited"),
                "chat.delete" => (chat.delete(author, payload)?, false, "chat.message_deleted"),
                _ => {
                    return Err(ApiError::new(
                        "validation_failed",
                        "Type de commande chat inconnu",
                    ))
                }
            };
            let response = json!({
                "ok": true, "type": typ, "message": message,
                "duplicate": duplicate, "shadow": true,
            });
            self.persist_chat_inner(&chat).map_err(|e| {
                ApiError::new("internal", "Persistance du chat échouée")
                    .with_details(json!({"cause": e}))
            })?;
            chat.remember_command(&command_key, response.clone());
            let _ = self.persist_chat_inner(&chat);
            let event = if duplicate {
                None
            } else {
                Some((
                    event_typ,
                    json!({
                        "channel": response["message"]["channel"],
                        "message": response["message"], "shadow": true,
                    }),
                ))
            };
            (response, event)
        };
        if let Some((event_typ, payload)) = event {
            self.publish_chat_event(event_typ, payload);
        }
        response["seq_head"] = json!(self.hub.head_seq());
        Ok(response)
    }

    /// Upload pièce jointe shadow : base64 borné, type allowlist, hash
    /// SHA-256, octets en fichier `chat-attachments/<file_id>.bin` sous le
    /// data_dir shadow (jamais un chemin prod v5).
    pub fn upload_chat_attachment(
        &self,
        principal: &Principal,
        peer: SocketAddr,
        payload: &Value,
    ) -> Result<Value, ApiError> {
        let author = self.chat_write_gate(principal, peer)?;
        let filename = payload
            .get("filename")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ApiError::new("validation_failed", "filename requis"))?;
        let content_type = payload
            .get("content_type")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ApiError::new("validation_failed", "content_type requis"))?;
        let (filename, content_type) = crate::chat::validate_attachment(filename, content_type)?;
        let encoded = payload
            .get("content_base64")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ApiError::new("validation_failed", "content_base64 requis"))?;
        let bytes = crate::chat::base64_decode(encoded)?;
        let meta = crate::chat::AttachmentMeta {
            file_id: crate::protocol::new_ulid(),
            filename,
            content_type,
            size: bytes.len(),
            sha256: crate::chat::sha256_hex(&bytes),
            uploaded_by: author.to_string(),
            uploaded_at: crate::protocol::now_iso(),
        };
        let dir = self.cfg.data_dir.join("chat-attachments");
        std::fs::create_dir_all(&dir).map_err(|e| {
            ApiError::new("internal", "Dossier pièces jointes impossible")
                .with_details(json!({"cause": e.to_string()}))
        })?;
        let tmp = dir.join(format!("{}.bin.tmp", meta.file_id));
        let dst = dir.join(format!("{}.bin", meta.file_id));
        std::fs::write(&tmp, &bytes)
            .and_then(|_| std::fs::rename(&tmp, &dst))
            .map_err(|e| {
                ApiError::new("internal", "Écriture pièce jointe échouée")
                    .with_details(json!({"cause": e.to_string()}))
            })?;
        let view = serde_json::to_value(&meta).unwrap_or(Value::Null);
        {
            let mut chat = self.chat.write().unwrap();
            chat.attachments.insert(meta.file_id.clone(), meta);
            self.persist_chat_inner(&chat).map_err(|e| {
                ApiError::new("internal", "Persistance du chat échouée")
                    .with_details(json!({"cause": e}))
            })?;
        }
        Ok(json!({"ok": true, "attachment": view, "shadow": true}))
    }

    pub fn chat_attachment(
        &self,
        file_id: &str,
    ) -> Result<(crate::chat::AttachmentMeta, Vec<u8>), ApiError> {
        if !crate::chat::valid_id(file_id) {
            return Err(ApiError::new("not_found", "Pièce jointe inconnue"));
        }
        let meta = self
            .chat
            .read()
            .unwrap()
            .attachments
            .get(file_id)
            .cloned()
            .ok_or_else(|| ApiError::new("not_found", "Pièce jointe inconnue"))?;
        let path = self
            .cfg
            .data_dir
            .join("chat-attachments")
            .join(format!("{file_id}.bin"));
        let bytes = std::fs::read(&path).map_err(|e| {
            ApiError::new("internal", "Pièce jointe illisible")
                .with_details(json!({"cause": e.to_string()}))
        })?;
        if crate::chat::sha256_hex(&bytes) != meta.sha256 {
            return Err(ApiError::new(
                "internal",
                "Hash pièce jointe divergent (stockage shadow corrompu)",
            ));
        }
        Ok((meta, bytes))
    }

    /// Réconciliation double écriture : si le fichier v5 chat a changé
    /// (taille/mtime), ré-import idempotent lecture seule ; les nouveaux
    /// messages sont poussés en delta journalisé, aucun doublon possible
    /// (déduplication par id dans le domaine).
    pub fn reconcile_chat_v5(&self, publish: bool) {
        let meta = std::fs::metadata(&self.v5_paths.chat).ok();
        let current = meta.and_then(|m| m.modified().ok().map(|t| (m.len(), t)));
        {
            let cache = self.chat_v5_meta.lock().unwrap();
            if *cache == current {
                return;
            }
        }
        let added = {
            let mut chat = self.chat.write().unwrap();
            let before = chat.messages.len();
            import_chat_v5(&mut chat, &self.v5_paths.chat);
            if chat.messages.len() != before {
                if let Err(e) = self.persist_chat_inner(&chat) {
                    log(&format!("persist_chat réconciliation échoué : {e}"));
                }
            }
            chat.messages.len() - before
        };
        *self.chat_v5_meta.lock().unwrap() = current;
        if publish && added > 0 {
            // Delta borné : snapshot si rafale, sinon messages récents.
            let snap = self
                .chat
                .read()
                .unwrap()
                .snapshot(crate::chat::DEFAULT_CHANNEL, added.min(100));
            if added > 100 {
                self.publish_chat_event("chat.snapshot", snap);
            } else if let Some(msgs) = snap["messages"].as_array() {
                for message in msgs.iter().rev().take(added).rev() {
                    self.publish_chat_event(
                        "chat.message_posted",
                        json!({"channel": crate::chat::DEFAULT_CHANNEL,
                               "message": message, "shadow": true,
                               "reconciled_from_v5": true}),
                    );
                }
            }
        }
    }
}

/// Import historique chat v5 lecture seule (étape 5) : source actuelle
/// d'abord ; l'ancien `C:\Users\Public\eve-chat\chat.jsonl` seulement en
/// contrôle de déduplication quand la source est le chemin prod réel
/// ProgramData (jamais en test/fixture). Compteurs journalisés, aucun
/// contenu de message dans les logs. Retourne les métadonnées source.
pub(super) fn import_chat_v5(
    chat: &mut Chat,
    primary: &std::path::Path,
) -> Option<(u64, std::time::SystemTime)> {
    let mut sources = vec![primary.to_path_buf()];
    let primary_norm = primary.to_string_lossy().replace('/', "\\").to_lowercase();
    if primary_norm == r"c:\programdata\eve\data\chat.jsonl" {
        sources.push(std::path::PathBuf::from(
            r"C:\Users\Public\eve-chat\chat.jsonl",
        ));
    }
    for source in &sources {
        match std::fs::read_to_string(source) {
            Ok(text) => {
                let (report, _) = chat.import_v5_text(&source.display().to_string(), &text);
                log(&format!(
                    "chat import v5 {} : lignes={} ajoutés={} doublons={} divergences={} invalides={} total_core={}",
                    source.display(),
                    report["total_lines"], report["added"], report["duplicates"],
                    report["divergences"], report["invalid"], chat.messages.len()
                ));
            }
            Err(e) => log(&format!(
                "chat import v5 illisible ({}): {e}",
                source.display()
            )),
        }
    }
    std::fs::metadata(primary)
        .ok()
        .and_then(|m| m.modified().ok().map(|t| (m.len(), t)))
}
