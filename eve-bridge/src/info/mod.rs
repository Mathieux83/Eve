//! Génération `eve-info` et écriture protégée des fichiers de
//! configuration de l'agent.
//!
//! Allowlist fermée de 7 fichiers sous `EVE_HOME_DIR`, adressés par
//! `path_key` (énumération, aucun chemin libre ne traverse le protocole).
//! Écriture : conflit sha256, refus vide/>512 Ko, journal ouvrable, puis
//! dépôt en file `write-queue/` sous `EVE_STATE_DIR` (le rename direct
//! sur les 7 fichiers peut être refusé par l'environnement) ; l'agent
//! applique avec son outil sanctionné et dépose un accusé que le bridge
//! valide et relaie.
//! Tout est testable sur répertoire temporaire : les racines sont
//! injectées via [`Roots`], la sonde d'outils est injectable.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local};
use sha2::{Digest, Sha256};

mod acks;
mod eve_info;
mod file_write;
mod frame;
mod roots;
#[cfg(test)]
mod tests;
mod tools;

pub use acks::*;
pub use eve_info::*;
pub use file_write::*;
pub use frame::*;
pub use roots::*;
pub use tools::*;
