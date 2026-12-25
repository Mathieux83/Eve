//! Resolution et creation du token serveur (jamais journalise).

use super::*;

/// Charge le token depuis le premier candidat non vide (même
/// logique que read_token) ; ne crée un nouveau token dans
/// `create_path` que si aucun candidat n'en contient. Sans ça, une
/// migration mal ordonnée (EVE_DATA_DIR posé avant copie du token,
/// ou env oubliée après migration) créait un token en silence et
/// tous les clients étaient rejetés. Un candidat existant mais
/// illisible est une erreur, pas un prétexte à créer. Retourne
/// (token, chemin source, créé ?). Ne journalise jamais la valeur.
pub(crate) fn load_or_create_token_from(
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
pub(crate) enum TokenSource {
    Env,
    File(std::path::PathBuf),
}

/// Resolution du token : EVE_CHAT_TOKEN d'abord, comme les
/// clients (read_token) - avant, le serveur l'ignorait et un
/// operateur posant la variable desynchronisait serveur et
/// clients sans message. Token d'environnement pose = aucun
/// fichier lu ni cree. Sinon, logique fichier historique.
pub(crate) fn resolve_token(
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

pub(crate) fn load_or_create_token() -> std::io::Result<String> {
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
