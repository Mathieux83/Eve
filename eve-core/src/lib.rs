//! Eve Core — étape 1 shadow lecture seule + étape 2 registre agents et push
//! (spec gelée 24/12/2026). Modules profonds (§4) : protocol, registry, hub,
//! store, auth, transport, v5 (V5Adapter), cli (adapter inscription),
//! monitor_pc (monitoring PC réel point 3.1, snapshot éphémère),
//! plans (Plans live étape 4), chat (Chat Core shadow étape 5),
//! panel (Panneau Eve fichiers étape 6, agent VM seul exécutant),
//! run_executor + session_bridge (Eve Run executor unique shadow
//! étape 7, pont session utilisateur, v5 prod intacte).
pub mod auth;
pub mod bascule;
pub mod chat;
pub mod chat_inbox;
pub mod cli;
pub mod config;
pub mod dashboard_web;
pub mod hub;
pub mod monitor_pc;
pub mod monitor_vm;
pub mod panel;
pub mod plans;
pub mod plans_source;
pub mod protocol;
pub mod pty;
#[cfg(unix)]
pub mod pty_agent;
pub mod pty_pc;
pub mod registry;
pub mod run_client;
pub mod run_executor;
pub mod service;
pub mod session_bridge;
pub mod status_publish;
pub mod store;
pub mod transport;
pub mod v5;
pub mod vm_agent;
