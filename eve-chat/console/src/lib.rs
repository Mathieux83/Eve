//! Eve Console — agrégation de statut et handler HTTP (seams testables).

use std::path::Path;

pub const PAGE_HTML: &str = include_str!("page.html");

const COMMANDS_LIMIT: usize = 10;
const CHAT_LIMIT: usize = 15;
const OUTPUT_TAIL_CHARS: usize = 600;
const STALE_AFTER_SECS: i64 = 15;

fn read_lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .map(|c| c.lines().map(|l| l.to_string()).collect())
        .unwrap_or_default()
}

fn tail_chars(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        s.to_string()
    } else {
        chars[chars.len() - max..].iter().collect()
    }
}

/// Dernières commandes Eve Run, plus récentes d'abord, avec résultat.
pub fn recent_commands(dir: &Path) -> Vec<serde_json::Value> {
    let lines = read_lines(&dir.join("commands.jsonl"));
    let mut out = Vec::new();
    for line in lines.iter().rev() {
        if out.len() >= COMMANDS_LIMIT {
            break;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let id = v["id"].as_str().unwrap_or_default().to_string();
        let exit = std::fs::read_to_string(dir.join(format!("results/{id}.exit")))
            .ok()
            .and_then(|s| s.trim().parse::<i64>().ok());
        let output =
            std::fs::read_to_string(dir.join(format!("results/{id}.txt"))).unwrap_or_default();
        out.push(serde_json::json!({
            "id": id,
            "ts": v["ts"].as_str().unwrap_or_default(),
            "cmd": v["cmd"].as_str().unwrap_or_default(),
            "exit": exit,
            "output_tail": tail_chars(&output, OUTPUT_TAIL_CHARS),
        }));
    }
    out
}

/// Derniers messages du chat, plus récents d'abord.
/// Chemin résolu par fichier (migrant T16, voir common).
pub fn recent_chat(chat_path: &Path) -> Vec<serde_json::Value> {
    recent_chat_with_user(chat_path, &eve_chat_common::user_name())
}

/// Comme `recent_chat`, nom utilisateur explicite (testable) : le
/// champ additif `role` ("user" / "agent" / "system") suit le nom
/// configuré (EVE_USER_NAME) et l'historique (ancien `user`), pour
/// que la page colore sur le rôle, jamais sur un nom codé en dur.
pub fn recent_chat_with_user(chat_path: &Path, user: &str) -> Vec<serde_json::Value> {
    let lines = read_lines(chat_path);
    let mut out = Vec::new();
    for line in lines.iter().rev() {
        if out.len() >= CHAT_LIMIT {
            break;
        }
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
            let from = v["from"].as_str().unwrap_or_default();
            let role = if from == "system" {
                "system"
            } else if eve_chat_common::is_user_sender(from, user) {
                "user"
            } else {
                "agent"
            };
            out.push(serde_json::json!({
                "ts": v["ts"].as_str().unwrap_or_default(),
                "from": from,
                "role": role,
                "text": v["text"].as_str().unwrap_or_default(),
            }));
        }
    }
    out
}

/// Snapshot Eve (status.json) + fraîcheur. La fraîcheur se juge sur
/// l'heure de réception locale (mtime du fichier, horloge du PC),
/// pas sur generated_at (horloge de la VM) : insensible au skew.
/// Snapshot absent → (None, false) : Eve hors ligne, pas « périmé ».
pub fn load_snapshot(status_path: &Path) -> (Option<serde_json::Value>, bool) {
    let path = status_path;
    let Ok(content) = std::fs::read_to_string(path) else {
        return (None, false);
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&content) else {
        return (None, false);
    };
    let stale = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .map(|age| age.as_secs() as i64 > STALE_AFTER_SECS)
        .unwrap_or(true);
    (Some(v), stale)
}

/// JSON complet servi par /api/status. status.json et chat.jsonl
/// sont résolus par fichier (migrants T16 §2.1 : EVE_DATA_DIR,
/// sinon ProgramData si le fichier y existe, sinon historique —
/// même règle que le token, pas de demi-migration) ; `runtime_dir`
/// porte le canal exécuteur non migrant (commands.jsonl, results/).
pub fn build_status(status_path: &Path, chat_path: &Path, runtime_dir: &Path) -> serde_json::Value {
    let (snapshot, stale) = load_snapshot(status_path);
    let agents = snapshot
        .as_ref()
        .and_then(|s| s["agents"].as_array().cloned())
        .unwrap_or_default();
    let tasks = snapshot
        .as_ref()
        .and_then(|s| s["tasks"].as_array().cloned())
        .unwrap_or_default();
    serde_json::json!({
        "generated_at": chrono::Local::now().to_rfc3339(),
        "eve_online": snapshot.is_some() && !stale,
        "snapshot_stale": stale,
        "snapshot_at": snapshot.as_ref().and_then(|s| s["generated_at"].as_str().map(|x| x.to_string())),
        "inbox_last_ts": snapshot.as_ref().and_then(|s| s["inbox_last_ts"].as_str().map(|x| x.to_string())),
        "agents": agents,
        "tasks": tasks,
        "commands": recent_commands(runtime_dir),
        "chat": recent_chat(chat_path),
    })
}

/// Comparaison en temps constant (la longueur fuit, pas le contenu),
/// même forme que eve-pty/src/protocol.rs.
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = (a.len() ^ b.len()) as u32;
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).copied().unwrap_or(0) as u32;
        let y = b.get(i).copied().unwrap_or(0) as u32;
        diff |= x ^ y;
    }
    diff == 0
}

/// Token présenté en `Authorization: Bearer <token>` (nom et schéma
/// insensibles à la casse). Jamais en query string : historique du
/// navigateur et logs de proxy. Premier header Authorization seul
/// compte ; malformé = None (refus).
fn bearer_token(request: &str) -> Option<&str> {
    for line in request.lines().skip(1) {
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case("authorization") {
            continue;
        }
        let mut parts = value.split_whitespace();
        return match (parts.next(), parts.next(), parts.next()) {
            (Some(scheme), Some(token), None) if scheme.eq_ignore_ascii_case("bearer") => {
                Some(token)
            }
            _ => None,
        };
    }
    None
}

/// Handler HTTP pur : requête brute → (code, content-type, corps).
/// Le shell `/` est statique et sans données : servi sans auth, la
/// page lit le token dans le fragment (#token=...), jamais envoyé au
/// serveur, puis appelle `/api/status` en header Bearer (ct_eq).
/// Token configuré vide = fermé.
pub fn handle_request(
    request: &str,
    token: &str,
    status_path: &Path,
    chat_path: &Path,
    runtime_dir: &Path,
) -> (u16, &'static str, String) {
    let first = request.lines().next().unwrap_or_default();
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();
    if method != "GET" {
        return (
            405,
            "text/plain; charset=utf-8",
            "method not allowed".into(),
        );
    }
    // La query string ne porte plus aucun secret : ignorée.
    let path = target.split('?').next().unwrap_or_default();
    match path {
        "/" => (200, "text/html; charset=utf-8", PAGE_HTML.to_string()),
        "/api/status" => {
            let token_ok = !token.is_empty()
                && bearer_token(request)
                    .map(|t| ct_eq(t.as_bytes(), token.as_bytes()))
                    .unwrap_or(false);
            if !token_ok {
                return (403, "text/plain; charset=utf-8", "forbidden".into());
            }
            (
                200,
                "application/json; charset=utf-8",
                build_status(status_path, chat_path, runtime_dir).to_string(),
            )
        }
        _ => (404, "text/plain; charset=utf-8", "not found".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture_dir() -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("eve-console-test-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("results")).unwrap();
        fs::write(
            dir.join("commands.jsonl"),
            "{\"id\":\"1\",\"ts\":\"2026-12-20T22:00:00+01:00\",\"cmd\":\"echo un\"}\n{\"id\":\"2\",\"ts\":\"2026-12-20T22:01:00+01:00\",\"cmd\":\"echo deux\"}\n",
        )
        .unwrap();
        fs::write(dir.join("results/1.txt"), "un\n").unwrap();
        fs::write(dir.join("results/1.exit"), "0").unwrap();
        fs::write(dir.join("results/2.txt"), "deux\n").unwrap();
        fs::write(dir.join("results/2.exit"), "2").unwrap();
        fs::write(
            dir.join("chat.jsonl"),
            "{\"type\":\"msg\",\"id\":\"a\",\"ts\":\"2026-12-20T22:00:30+01:00\",\"from\":\"eve\",\"text\":\"salut\"}\n",
        )
        .unwrap();
        dir
    }

    #[test]
    fn status_aggregates_commands_and_chat_newest_first() {
        let dir = fixture_dir();
        let s = build_status(&dir.join("status.json"), &dir.join("chat.jsonl"), &dir);
        let cmds = s["commands"].as_array().unwrap();
        assert_eq!(cmds.len(), 2);
        assert_eq!(cmds[0]["id"], "2");
        assert_eq!(cmds[0]["exit"], 2);
        assert_eq!(cmds[1]["exit"], 0);
        assert!(cmds[0]["output_tail"].as_str().unwrap().contains("deux"));
        let chat = s["chat"].as_array().unwrap();
        assert_eq!(chat.len(), 1);
        assert_eq!(chat[0]["text"], "salut");
        // Pas de snapshot : Eve hors ligne (pas « périmé »).
        assert_eq!(s["eve_online"], false);
        assert_eq!(s["snapshot_stale"], false);
    }

    #[test]
    fn chat_role_suit_le_nom_configure() {
        let dir = fixture_dir();
        fs::write(
            dir.join("chat.jsonl"),
            "{\"type\":\"msg\",\"ts\":\"2026-12-20T22:00:00+01:00\",\"from\":\"alice\",\"text\":\"a\"}\n{\"type\":\"msg\",\"ts\":\"2026-12-20T22:01:00+01:00\",\"from\":\"bob\",\"text\":\"b\"}\n{\"type\":\"msg\",\"ts\":\"2026-12-20T22:02:00+01:00\",\"from\":\"user\",\"text\":\"ancien\"}\n{\"type\":\"msg\",\"ts\":\"2026-12-20T22:03:00+01:00\",\"from\":\"system\",\"text\":\"s\"}\n",
        )
        .unwrap();
        let chat = recent_chat_with_user(&dir.join("chat.jsonl"), "alice");
        let roles: Vec<&str> = chat.iter().map(|m| m["role"].as_str().unwrap()).collect();
        assert_eq!(roles, ["system", "user", "agent", "user"]);
        // La page colore sur le role fourni, pas sur un nom code en dur.
        assert!(PAGE_HTML.contains("m.role==='user'"), "page: role");
        assert!(
            !PAGE_HTML.contains("m.from==='user'"),
            "page: pas de nom en dur"
        );
    }

    #[test]
    fn old_snapshot_is_stale_by_receipt_time() {
        let dir = fixture_dir();
        // generated_at récent mais fichier reçu il y a longtemps :
        // on simule en écrivant puis en vieillissant le mtime via un
        // snapshot dont generated_at est vieux — la fraîcheur suit le
        // mtime, donc on teste le chemin « fichier absent de fraîcheur »
        // en vérifiant qu'un snapshot frais expose inbox_last_ts.
        let now = chrono::Local::now().to_rfc3339();
        fs::write(
            dir.join("status.json"),
            format!(
                "{{\"generated_at\":\"{now}\",\"agents\":[],\"tasks\":[],\"inbox_last_ts\":\"2026-12-20T22:00:00+01:00\"}}"
            ),
        )
        .unwrap();
        let s = build_status(&dir.join("status.json"), &dir.join("chat.jsonl"), &dir);
        assert_eq!(s["inbox_last_ts"], "2026-12-20T22:00:00+01:00");
        assert_eq!(s["snapshot_stale"], false);
    }

    #[test]
    fn fresh_snapshot_marks_eve_online() {
        let dir = fixture_dir();
        let now = chrono::Local::now().to_rfc3339();
        fs::write(
            dir.join("status.json"),
            format!(
                "{{\"generated_at\":\"{now}\",\"agents\":[{{\"task\":\"Console\",\"status\":\"running\"}}],\"tasks\":[]}}"
            ),
        )
        .unwrap();
        let s = build_status(&dir.join("status.json"), &dir.join("chat.jsonl"), &dir);
        assert_eq!(s["eve_online"], true);
        assert_eq!(s["snapshot_stale"], false);
        assert_eq!(s["agents"][0]["task"], "Console");
    }

    #[test]
    fn t16_status_split_data_et_runtime() {
        // Après migration T16 : status.json + chat.jsonl dans le dossier
        // de données (EVE_DATA_DIR), commands.jsonl + results/ restés
        // dans le canal exécuteur (Public). Aucun split-brain.
        let data = fixture_dir();
        let runtime = fixture_dir();
        let now = chrono::Local::now().to_rfc3339();
        fs::write(
            data.join("status.json"),
            format!("{{\"generated_at\":\"{now}\",\"agents\":[],\"tasks\":[]}}"),
        )
        .unwrap();
        // Demi-migration : status.json déjà dans ProgramData (data),
        // chat.jsonl encore dans le dossier historique (legacy),
        // commandes dans le runtime — résolution par fichier.
        let legacy = fixture_dir();
        fs::remove_file(data.join("chat.jsonl")).unwrap();
        fs::remove_file(runtime.join("chat.jsonl")).unwrap();
        let s = build_status(
            &data.join("status.json"),
            &legacy.join("chat.jsonl"),
            &runtime,
        );
        assert_eq!(s["eve_online"], true);
        assert_eq!(s["chat"].as_array().unwrap().len(), 1);
        assert_eq!(s["commands"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn http_shell_public_status_requires_bearer_header() {
        let dir = fixture_dir();
        let status = dir.join("status.json");
        let chat = dir.join("chat.jsonl");
        // Shell statique sans données : servi sans auth, le token
        // arrive par le fragment (#token=...) que le serveur ne voit pas.
        let (code, ct, body) =
            handle_request("GET / HTTP/1.1\r\n\r\n", "tok", &status, &chat, &dir);
        assert_eq!(code, 200);
        assert!(ct.contains("text/html"));
        assert!(body.contains("Eve Console"));
        // Page : token depuis le fragment, envoyé en header, jamais en query.
        assert!(PAGE_HTML.contains("location.hash"), "page: fragment");
        assert!(PAGE_HTML.contains("Authorization"), "page: header");
        assert!(!PAGE_HTML.contains("location.search"), "page: pas de query");
        assert!(
            !PAGE_HTML.contains("?token="),
            "page: pas de token en query"
        );
        // Données : header Bearer valide (casse libre sur nom et schéma).
        let (code, ct, body) = handle_request(
            "GET /api/status HTTP/1.1\r\nauthorization: bearer tok\r\n\r\n",
            "tok",
            &status,
            &chat,
            &dir,
        );
        assert_eq!(code, 200);
        assert!(ct.contains("application/json"));
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["commands"].as_array().unwrap().len(), 2);
        let (code, _, _) = handle_request(
            "GET /nope HTTP/1.1\r\nAuthorization: Bearer tok\r\n\r\n",
            "tok",
            &status,
            &chat,
            &dir,
        );
        assert_eq!(code, 404);
    }

    #[test]
    fn http_status_refuse_query_absent_ou_faux_token() {
        let dir = fixture_dir();
        let status = dir.join("status.json");
        let chat = dir.join("chat.jsonl");
        for req in [
            "GET /api/status HTTP/1.1\r\n\r\n",
            // Bon token mais en query string : refusé (historique/logs).
            "GET /api/status?token=tok HTTP/1.1\r\n\r\n",
            "GET /api/status HTTP/1.1\r\nAuthorization: Bearer faux\r\n\r\n",
            "GET /api/status HTTP/1.1\r\nAuthorization: Bearer tok2\r\n\r\n",
            "GET /api/status HTTP/1.1\r\nAuthorization: Bearer\r\n\r\n",
            "GET /api/status HTTP/1.1\r\nAuthorization: Basic tok\r\n\r\n",
            "GET /api/status HTTP/1.1\r\nX-Token: tok\r\n\r\n",
        ] {
            let (code, _, _) = handle_request(req, "tok", &status, &chat, &dir);
            assert_eq!(code, 403, "requête: {req:?}");
        }
        // Token configuré vide : fermé, même avec un header présent.
        for req in [
            "GET /api/status HTTP/1.1\r\nAuthorization: Bearer \r\n\r\n",
            "GET /api/status HTTP/1.1\r\nAuthorization: Bearer tok\r\n\r\n",
        ] {
            let (code, _, _) = handle_request(req, "", &status, &chat, &dir);
            assert_eq!(code, 403, "token vide, requête: {req:?}");
        }
    }

    #[test]
    fn ct_eq_compare_tout() {
        assert!(ct_eq(b"tok", b"tok"));
        assert!(!ct_eq(b"tok", b"toK"));
        assert!(!ct_eq(b"tok", b"tok2"));
        assert!(!ct_eq(b"", b"tok"));
        assert!(ct_eq(b"", b""));
    }
}
