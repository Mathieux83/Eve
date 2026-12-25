//! Inbox/outbox Chat Core de l'agent VM (Étape 5, point 12 — Lola ID29).
//!
//! Cause corrigée : `eve-vm-agent` recevait les événements `chat.*` mais ne
//! faisait que les journaliser, avec une déduplication par seul `id` qui
//! ignorait les éditions. Eve n'était donc jamais réveillée par un message
//! Chat Core, et une correction de Mathieux n'était jamais relue.
//!
//! Contrat (dossier dédié agent, `~/.local/share/eve-vm-agent/state/`) :
//! - `chat-inbox.jsonl` : dépôt durable, une ligne JSON par événement
//!   message/édition/suppression d'auteur `mathieux` (les messages `eve`
//!   sont ignorés : pas de boucle de réveil sur ses propres réponses).
//!   Écriture append + `sync_all`, fichier 600 sous unix, dossier 700.
//! - Déduplication par clé `(id, edited_at, deleted_at)` persistée via le
//!   champ `key` des lignes déjà déposées : un replay/reconnexion ne
//!   redépose rien, une édition (nouvel `edited_at`) est une nouvelle
//!   ligne marquée `correction: true`, une suppression douce est une
//!   ligne `kind: "deleted"` au texte masqué, explicitement signalée.
//! - `chat-wake.jsonl` : une ligne par dépôt, signal de réveil lu par le
//!   hook Muse `eve-chat-inbox` (poll borné, aucun contenu de message
//!   dans le signal : id/kind seulement).
//! - Snapshot de reconnexion : rattrapage des messages manqués pendant
//!   une coupure, borné par une baseline persistée
//!   (`chat-inbox.state.json`, posée à la première création) — l'historique
//!   antérieur à la baseline n'est jamais déposé (pas de flood au premier
//!   démarrage), un message posté/édité après la baseline et jamais vu
//!   est déposé depuis le snapshot.
//! - `chat-outbox.jsonl` : réponses d'Eve déposées par l'agent réveillé
//!   (`chat.post`/`chat.typing`/`chat.edit`/`chat.delete`), relues par
//!   `eve-vm-agent` qui les envoie à Core sur sa connexion WSS (auteur
//!   `eve` dérivé du kind `agent-vm` côté Core). Offset persisté après
//!   envoi en file ; l'id d'outbox sert d'id de message/commande, donc un
//!   renvoi après crash est dédupliqué par Core.
use crate::protocol::{new_ulid, now_iso};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub const INBOX_FILE: &str = "chat-inbox.jsonl";
pub const WAKE_FILE: &str = "chat-wake.jsonl";
pub const OUTBOX_FILE: &str = "chat-outbox.jsonl";
const STATE_FILE: &str = "chat-inbox.state.json";
const OUTBOX_OFFSET_FILE: &str = "chat-outbox.offset";

/// Dossier d'état par défaut : dossier dédié agent (jamais le workspace).
pub fn default_state_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("EVE_VM_AGENT_STATE_DIR") {
        let dir = dir.trim().to_string();
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    let home = std::env::var("HOME").unwrap_or_default();
    PathBuf::from(home).join(".local/share/eve-vm-agent/state")
}

fn ensure_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// Append une ligne + fsync ; crée le fichier en 600 sous unix.
fn append_line(path: &Path, line: &str) -> std::io::Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(line.as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all()
}

/// Écriture atomique tmp + rename (même dossier), 600 sous unix.
fn write_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", new_ulid()));
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

fn str_field<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(|x| x.as_str()).unwrap_or("")
}

/// Clé de déduplication : `(id, edited_at, deleted_at)`.
fn dedup_key(message: &Value) -> String {
    format!(
        "{}|{}|{}",
        str_field(message, "id"),
        str_field(message, "edited_at"),
        str_field(message, "deleted_at")
    )
}

/// Instant pertinent d'un message pour la baseline snapshot.
fn event_time(message: &Value) -> &str {
    let deleted = str_field(message, "deleted_at");
    if !deleted.is_empty() {
        return deleted;
    }
    let edited = str_field(message, "edited_at");
    if !edited.is_empty() {
        return edited;
    }
    str_field(message, "created_at")
}

fn parse_iso(s: &str) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    chrono::DateTime::parse_from_rfc3339(s).ok()
}

pub struct ChatInbox {
    dir: PathBuf,
    seen: HashSet<String>,
    baseline: String,
}

impl ChatInbox {
    /// Ouvre (ou crée) l'inbox durable : relit les clés déjà déposées et
    /// la baseline ; pose la baseline à maintenant à la première création.
    pub fn open(dir: &Path) -> std::io::Result<Self> {
        ensure_dir(dir)?;
        let mut seen = HashSet::new();
        if let Ok(content) = std::fs::read_to_string(dir.join(INBOX_FILE)) {
            for line in content.lines() {
                if let Ok(v) = serde_json::from_str::<Value>(line) {
                    let key = str_field(&v, "key");
                    if !key.is_empty() {
                        seen.insert(key.to_string());
                    }
                }
            }
        }
        let state_path = dir.join(STATE_FILE);
        let baseline = std::fs::read_to_string(&state_path)
            .ok()
            .and_then(|c| serde_json::from_str::<Value>(&c).ok())
            .map(|v| str_field(&v, "baseline_at").to_string())
            .filter(|s| parse_iso(s).is_some());
        let baseline = match baseline {
            Some(b) => b,
            None => {
                let b = now_iso();
                write_atomic(
                    &state_path,
                    &serde_json::to_string(&json!({ "baseline_at": b })).unwrap_or_default(),
                )?;
                b
            }
        };
        Ok(Self {
            dir: dir.to_path_buf(),
            seen,
            baseline,
        })
    }

    pub fn inbox_path(&self) -> PathBuf {
        self.dir.join(INBOX_FILE)
    }

    /// Traite un événement `chat.*` reçu de Core. Retourne le nombre de
    /// dépôts effectués (0 = doublon, auteur eve, ou événement éphémère).
    pub fn handle_event(
        &mut self,
        typ: &str,
        payload: &Value,
        seq: Option<u64>,
    ) -> std::io::Result<usize> {
        match typ {
            "chat.message_posted" => self.deposit("posted", payload.get("message"), seq),
            "chat.message_edited" => self.deposit("edited", payload.get("message"), seq),
            "chat.message_deleted" => self.deposit("deleted", payload.get("message"), seq),
            "chat.snapshot" => {
                let mut deposited = 0;
                if let Some(messages) = payload.get("messages").and_then(|v| v.as_array()) {
                    for message in messages {
                        if str_field(message, "author") != "mathieux" {
                            continue;
                        }
                        // Rattrapage borné : rien d'antérieur à la baseline.
                        let after_baseline =
                            match (parse_iso(event_time(message)), parse_iso(&self.baseline)) {
                                (Some(t), Some(b)) => t > b,
                                _ => false,
                            };
                        if !after_baseline {
                            continue;
                        }
                        let kind = if !str_field(message, "deleted_at").is_empty() {
                            "deleted"
                        } else if !str_field(message, "edited_at").is_empty() {
                            "edited"
                        } else {
                            "posted"
                        };
                        deposited += self.deposit(kind, Some(message), seq)?;
                    }
                }
                Ok(deposited)
            }
            // typing/presence/read/command_result : éphémères, aucun dépôt.
            _ => Ok(0),
        }
    }

    fn deposit(
        &mut self,
        kind: &str,
        message: Option<&Value>,
        seq: Option<u64>,
    ) -> std::io::Result<usize> {
        let Some(message) = message else {
            return Ok(0);
        };
        let id = str_field(message, "id");
        if id.is_empty() || str_field(message, "author") != "mathieux" {
            return Ok(0);
        }
        let key = dedup_key(message);
        if self.seen.contains(&key) {
            return Ok(0);
        }
        let deleted =
            kind == "deleted" || message.get("deleted").and_then(|v| v.as_bool()) == Some(true);
        let record = json!({
            "v": 1,
            "kind": kind,
            "key": key,
            "message_id": id,
            "channel": str_field(message, "channel"),
            "author": "mathieux",
            // Suppression douce signalée, texte jamais conservé après suppression.
            "text": if deleted { "" } else { str_field(message, "text") },
            "deleted": deleted,
            "correction": kind == "edited",
            "created_at": str_field(message, "created_at"),
            "edited_at": message.get("edited_at").cloned().unwrap_or(Value::Null),
            "deleted_at": message.get("deleted_at").cloned().unwrap_or(Value::Null),
            "seq": seq,
            "received_at": now_iso(),
            "message": message,
        });
        append_line(
            &self.inbox_path(),
            &serde_json::to_string(&record).unwrap_or_default(),
        )?;
        // Signal de réveil sans contenu : le hook relit l'inbox.
        let wake = json!({
            "key": key, "kind": kind, "message_id": id, "at": now_iso(),
        });
        append_line(
            &self.dir.join(WAKE_FILE),
            &serde_json::to_string(&wake).unwrap_or_default(),
        )?;
        self.seen.insert(key);
        Ok(1)
    }
}

/// Commande de réponse d'Eve lue dans l'outbox.
#[derive(Debug, Clone, PartialEq)]
pub struct OutboxCommand {
    /// Id stable : sert d'id de commande et d'id de message (dédup Core).
    pub id: String,
    pub typ: String,
    pub payload: Value,
}

pub struct ChatOutbox {
    dir: PathBuf,
    offset: u64,
}

impl ChatOutbox {
    pub fn open(dir: &Path) -> std::io::Result<Self> {
        ensure_dir(dir)?;
        let offset = std::fs::read_to_string(dir.join(OUTBOX_OFFSET_FILE))
            .ok()
            .and_then(|c| c.trim().parse::<u64>().ok())
            .unwrap_or(0);
        Ok(Self {
            dir: dir.to_path_buf(),
            offset,
        })
    }

    /// Lit les lignes complètes nouvelles sans avancer l'offset persisté.
    /// Retourne (commandes valides, offset de fin, lignes invalides).
    /// L'appelant appelle `commit` après mise en file réussie.
    pub fn poll(&self) -> std::io::Result<(Vec<OutboxCommand>, u64, usize)> {
        let path = self.dir.join(OUTBOX_FILE);
        let mut file = match std::fs::File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok((Vec::new(), self.offset, 0))
            }
            Err(e) => return Err(e),
        };
        let len = file.metadata()?.len();
        let start = if self.offset > len { 0 } else { self.offset };
        file.seek(SeekFrom::Start(start))?;
        let mut content = String::new();
        file.read_to_string(&mut content)?;
        // Ligne partielle finale (écriture en cours) : relue au prochain poll.
        let complete_len = content.rfind('\n').map(|i| i + 1).unwrap_or(0);
        let mut commands = Vec::new();
        let mut invalid = 0;
        for line in content[..complete_len]
            .lines()
            .filter(|l| !l.trim().is_empty())
        {
            match parse_outbox_line(line) {
                Some(cmd) => commands.push(cmd),
                None => invalid += 1,
            }
        }
        Ok((commands, start + complete_len as u64, invalid))
    }

    pub fn commit(&mut self, offset: u64) -> std::io::Result<()> {
        if offset != self.offset {
            write_atomic(&self.dir.join(OUTBOX_OFFSET_FILE), &format!("{offset}\n"))?;
            self.offset = offset;
        }
        Ok(())
    }
}

/// Valide une ligne d'outbox : allowlist de types, texte borné comme Core.
fn parse_outbox_line(line: &str) -> Option<OutboxCommand> {
    let v: Value = serde_json::from_str(line).ok()?;
    let typ = str_field(&v, "type").to_string();
    let channel = {
        let c = str_field(&v, "channel");
        if c.is_empty() {
            "main".to_string()
        } else {
            c.to_string()
        }
    };
    if !crate::chat::valid_channel(&channel) {
        return None;
    }
    let id = {
        let raw = str_field(&v, "id");
        if raw.is_empty() {
            return None;
        }
        raw.to_string()
    };
    if !crate::chat::valid_id(&id) {
        return None;
    }
    let text = str_field(&v, "text").trim().to_string();
    let payload = match typ.as_str() {
        "chat.post" => {
            if text.is_empty() || text.chars().count() > crate::chat::MAX_TEXT_CHARS {
                return None;
            }
            json!({ "channel": channel, "text": text, "id": id })
        }
        "chat.typing" => json!({
            "channel": channel,
            "typing": v.get("typing").and_then(|x| x.as_bool()).unwrap_or(true),
        }),
        "chat.edit" => {
            let message_id = str_field(&v, "message_id");
            if message_id.is_empty()
                || text.is_empty()
                || text.chars().count() > crate::chat::MAX_TEXT_CHARS
            {
                return None;
            }
            json!({ "message_id": message_id, "text": text })
        }
        "chat.delete" => {
            let message_id = str_field(&v, "message_id");
            if message_id.is_empty() {
                return None;
            }
            json!({ "message_id": message_id })
        }
        _ => return None,
    };
    Some(OutboxCommand { id, typ, payload })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("eve-chat-inbox-test-{}", new_ulid()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn msg(id: &str, author: &str, text: &str, created: &str) -> Value {
        json!({
            "id": id, "channel": "main", "author": author, "text": text,
            "created_at": created, "edited_at": null, "deleted_at": null,
            "deleted": false, "source": "core-shadow", "shadow": true,
        })
    }

    fn inbox_lines(dir: &Path) -> Vec<Value> {
        std::fs::read_to_string(dir.join(INBOX_FILE))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn message_mathieux_depose_une_fois_doublon_ignore() {
        let dir = temp_dir();
        let mut inbox = ChatInbox::open(&dir).unwrap();
        let payload =
            json!({ "message": msg("m1", "mathieux", "salut", "2026-12-25T13:00:00.000+01:00") });
        assert_eq!(
            inbox
                .handle_event("chat.message_posted", &payload, Some(7))
                .unwrap(),
            1
        );
        assert_eq!(
            inbox
                .handle_event("chat.message_posted", &payload, Some(7))
                .unwrap(),
            0
        );
        let lines = inbox_lines(&dir);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0]["kind"], "posted");
        assert_eq!(lines[0]["text"], "salut");
        // Signal de réveil sans contenu.
        let wake = std::fs::read_to_string(dir.join(WAKE_FILE)).unwrap();
        assert!(wake.contains("\"message_id\":\"m1\""));
        assert!(!wake.contains("salut"));
        // Réouverture : la dédup survit au redémarrage de l'agent.
        let mut reopened = ChatInbox::open(&dir).unwrap();
        assert_eq!(
            reopened
                .handle_event("chat.message_posted", &payload, Some(7))
                .unwrap(),
            0
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn edition_est_une_correction_relue_pas_un_doublon() {
        let dir = temp_dir();
        let mut inbox = ChatInbox::open(&dir).unwrap();
        let posted =
            json!({ "message": msg("m1", "mathieux", "v1", "2026-12-25T13:00:00.000+01:00") });
        inbox
            .handle_event("chat.message_posted", &posted, None)
            .unwrap();
        let mut edited_msg = msg(
            "m1",
            "mathieux",
            "v2 corrigé",
            "2026-12-25T13:00:00.000+01:00",
        );
        edited_msg["edited_at"] = json!("2026-12-25T13:01:00.000+01:00");
        let edited = json!({ "message": edited_msg });
        assert_eq!(
            inbox
                .handle_event("chat.message_edited", &edited, None)
                .unwrap(),
            1
        );
        // Même édition rejouée : doublon.
        assert_eq!(
            inbox
                .handle_event("chat.message_edited", &edited, None)
                .unwrap(),
            0
        );
        let lines = inbox_lines(&dir);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1]["kind"], "edited");
        assert_eq!(lines[1]["correction"], true);
        assert_eq!(lines[1]["text"], "v2 corrigé");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn suppression_douce_signalee_texte_masque() {
        let dir = temp_dir();
        let mut inbox = ChatInbox::open(&dir).unwrap();
        let mut deleted_msg = msg("m1", "mathieux", "", "2026-12-25T13:00:00.000+01:00");
        deleted_msg["deleted"] = json!(true);
        deleted_msg["deleted_at"] = json!("2026-12-25T13:02:00.000+01:00");
        let payload = json!({ "message": deleted_msg });
        assert_eq!(
            inbox
                .handle_event("chat.message_deleted", &payload, None)
                .unwrap(),
            1
        );
        let lines = inbox_lines(&dir);
        assert_eq!(lines[0]["kind"], "deleted");
        assert_eq!(lines[0]["deleted"], true);
        assert_eq!(lines[0]["text"], "");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn messages_eve_et_ephemeres_ignores() {
        let dir = temp_dir();
        let mut inbox = ChatInbox::open(&dir).unwrap();
        let eve =
            json!({ "message": msg("e1", "eve", "réponse", "2026-12-25T13:00:00.000+01:00") });
        assert_eq!(
            inbox
                .handle_event("chat.message_posted", &eve, None)
                .unwrap(),
            0
        );
        assert_eq!(
            inbox
                .handle_event(
                    "chat.typing_changed",
                    &json!({"author":"mathieux","typing":true}),
                    None
                )
                .unwrap(),
            0
        );
        assert_eq!(
            inbox
                .handle_event("chat.presence_changed", &json!({"author":"mathieux"}), None)
                .unwrap(),
            0
        );
        assert!(inbox_lines(&dir).is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn snapshot_rattrape_apres_baseline_sans_flood_historique() {
        let dir = temp_dir();
        let mut inbox = ChatInbox::open(&dir).unwrap();
        // Baseline posée à l'ouverture : passé = historique, futur = manqué.
        let snapshot = json!({ "messages": [
            msg("old", "mathieux", "historique", "2020-01-01T00:00:00.000+01:00"),
            msg("new", "mathieux", "manqué pendant coupure", "2999-01-01T00:00:00.000+01:00"),
            msg("eve1", "eve", "réponse eve", "2999-01-01T00:00:00.000+01:00"),
        ]});
        assert_eq!(
            inbox
                .handle_event("chat.snapshot", &snapshot, None)
                .unwrap(),
            1
        );
        assert_eq!(
            inbox
                .handle_event("chat.snapshot", &snapshot, None)
                .unwrap(),
            0
        );
        let lines = inbox_lines(&dir);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0]["message_id"], "new");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn message_iphone_depose_provenance_conservee_reponse_eve_ignoree() {
        // Envoi iPhone (auteur mathieux, author_client_id iphone) :
        // depose dans l'inbox Eve avec provenance ; la reponse eve
        // ne redepose rien (pas de boucle).
        let dir = temp_dir();
        let mut inbox = ChatInbox::open(&dir).unwrap();
        let mut m = msg(
            "ip1",
            "mathieux",
            "depuis iphone",
            "2026-12-25T19:00:00.000+01:00",
        );
        m["author_client_id"] = json!("iphone");
        assert_eq!(
            inbox
                .handle_event("chat.message_posted", &json!({"message": m}), Some(9))
                .unwrap(),
            1
        );
        let lines = inbox_lines(&dir);
        assert_eq!(lines[0]["message"]["author_client_id"], "iphone");
        assert_eq!(lines[0]["text"], "depuis iphone");
        let eve = json!({"message": msg("e9", "eve", "reponse", "2026-12-25T19:01:00.000+01:00")});
        assert_eq!(
            inbox
                .handle_event("chat.message_posted", &eve, Some(10))
                .unwrap(),
            0
        );
        assert_eq!(inbox_lines(&dir).len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn outbox_poll_commit_et_validation() {
        let dir = temp_dir();
        let mut outbox = ChatOutbox::open(&dir).unwrap();
        append_line(
            &dir.join(OUTBOX_FILE),
            r#"{"id":"r1","type":"chat.typing","typing":true}"#,
        )
        .unwrap();
        append_line(
            &dir.join(OUTBOX_FILE),
            r#"{"id":"r2","type":"chat.post","text":"bonjour"}"#,
        )
        .unwrap();
        append_line(&dir.join(OUTBOX_FILE), r#"{"id":"x","type":"sys.evil"}"#).unwrap();
        // Ligne partielle sans \n final : pas encore lue.
        std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join(OUTBOX_FILE))
            .unwrap()
            .write_all(br#"{"id":"r3","type":"chat.post","text":"partiel"}"#)
            .unwrap();
        let (commands, end, invalid) = outbox.poll().unwrap();
        assert_eq!(commands.len(), 2);
        assert_eq!(invalid, 1);
        assert_eq!(commands[0].typ, "chat.typing");
        assert_eq!(commands[1].payload["id"], "r2");
        outbox.commit(end).unwrap();
        // Après commit + réouverture : rien de relu (offset persisté).
        let reopened = ChatOutbox::open(&dir).unwrap();
        let (again, _, _) = reopened.poll().unwrap();
        assert!(again.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }
}
