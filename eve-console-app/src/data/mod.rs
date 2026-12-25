//! Module de données d'Eve Console : parseurs purs et testables.
//! Aucune dépendance UI ici — l'interface ne fait que rendre l'état produit.

use chrono::{DateTime, FixedOffset, Utc};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;

// Configuration generique partagee avec eve-chat (dependance
// eve-chat-common, plus de miroir) : noms d'expediteur
// EVE_USER_NAME / EVE_AGENT_NAME (defauts `user` / `agent`)
// et hotes `hote:port` a defaut local. La production pose ses
// valeurs par l'environnement ; aucun nom/IP personnel en dur.
pub use eve_chat_common::{agent_name, display_name, is_agent_sender, resolve_host, user_name};
#[cfg(test)]
use eve_chat_common::{parse_sender_name, DEFAULT_AGENT_NAME, DEFAULT_USER_NAME};

mod chat;
mod command_line;
mod eve_info;
mod eve_results;
mod git_keys;
mod runs;
mod source;
mod status;
mod system;
#[cfg(test)]
mod tests;
mod ws;

pub use chat::*;
pub use command_line::*;
pub use eve_info::*;
pub use eve_results::*;
pub use git_keys::*;
pub use runs::*;
pub use source::*;
pub use status::*;
pub use system::*;
pub use ws::*;
