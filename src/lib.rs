//! visor — durable approval broker for agents.
//!
//! Risky or irreversible actions (push, deploy, publish, spend, delete) need a human.
//! visor stores the request, notifies a human (ntfy when configured), lets the agent wait,
//! records the decision and fingerprints the exact approved action so it can be verified
//! later.

pub mod app;
pub mod config;
pub mod notify;
pub mod server;
pub mod store;
