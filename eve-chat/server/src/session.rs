//! Presence des connexions et autorisation du handshake WebSocket.

use super::*;

pub(crate) fn presence_json(shared: &Shared) -> String {
    let (clients, bridges) = *shared.presence.lock().unwrap();
    let env = Envelope::Presence {
        eve: bridges > 0,
        client: clients > 0,
    };
    serde_json::to_string(&env).unwrap_or_else(|_| "{}".to_string())
}

pub(crate) fn broadcast_presence(shared: &Shared) {
    let _ = shared.tx.send(Fanout {
        sender: 0,
        target: FanoutTarget::All,
        json: presence_json(shared),
    });
}

/// Autorise le handshake WebSocket : token en header
/// `Authorization: Bearer` uniquement (comparaison ct_eq, voir
/// eve-chat-common), role non secret en query (`role=client|bridge`).
/// Un parametre `token` en query est refuse meme correct, meme avec un
/// header valide : aucun secret ne doit transiter par l'URL
/// (historique, logs de proxy). None = refus 403.
pub(crate) fn authorize_handshake(
    query: Option<&str>,
    authorization: Option<&str>,
    expected_token: &str,
) -> Option<Role> {
    let mut role = None;
    for pair in query.unwrap_or_default().split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        match k {
            "token" => return None,
            "role" => {
                role = match v {
                    "client" => Some(Role::Client),
                    "bridge" => Some(Role::Bridge),
                    _ => None,
                }
            }
            _ => {}
        }
    }
    if !bearer_token_ok(authorization, expected_token) {
        return None;
    }
    role
}
