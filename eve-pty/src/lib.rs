//! eve-pty — protocole et configuration partagés relay/agent.
//! Voir docs/spec-pty-shell.md.

pub mod config;
pub mod protocol;

#[cfg(unix)]
pub mod pty;
