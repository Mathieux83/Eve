//! Roles de connexion et ciblage fanout des trames.

pub(crate) const HISTORY_SEND: usize = 100;
pub(crate) const HISTORY_KEEP: usize = 5000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Client,
    Bridge,
}

impl Role {
    /// Attribution par role : noms configures EVE_USER_NAME /
    /// EVE_AGENT_NAME (defauts generiques `user` / `agent`),
    /// jamais le payload du client.
    pub(crate) fn sender_name<'a>(&self, user: &'a str, agent: &'a str) -> &'a str {
        match self {
            Role::Client => user,
            Role::Bridge => agent,
        }
    }
}

/// Événement interne diffusé à toutes les connexions.
/// `sender == 0` signifie « pour tout le monde » (présence).
/// Cible d'une diffusion interne (F3a) : `All` = comportement historique
/// (msg/typing/presence), `Role` = un role seulement (requetes vers les
/// bridges), `Conn` = une connexion precise (resultat vers l'emettrice).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FanoutTarget {
    All,
    Role(Role),
    Conn(u64),
}

#[derive(Clone)]
pub(crate) struct Fanout {
    pub(crate) sender: u64,
    pub(crate) target: FanoutTarget,
    pub(crate) json: String,
}

/// Une connexion recoit-elle cette diffusion ? L'emetteur ne recoit
/// jamais son propre echo ; la cible filtre ensuite par role/connexion.
pub(crate) fn fanout_visible(fan: &Fanout, conn_id: u64, role: Role) -> bool {
    if fan.sender == conn_id {
        return false;
    }
    match fan.target {
        FanoutTarget::All => true,
        FanoutTarget::Role(r) => r == role,
        FanoutTarget::Conn(id) => id == conn_id,
    }
}
