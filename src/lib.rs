// Tool structs are constructed explicitly (never Default), and a few validators read clearer
// as nested guards than collapsed ones.
#![allow(
    clippy::new_without_default,
    clippy::collapsible_if,
    clippy::too_many_arguments
)]
//! autocode — a coding harness built as an extension on the `auto` kernel.
//!
//! autocode contributes the coding domain (tools, an edit compiler, deterministic context,
//! coding prompts, a Plan-Execute-Verify loop) by composing the kernel's PUBLIC trait crates.
//! It has NO dependency path into `auto-core` (VC-AC-1): the engine is the kernel's own
//! frontend; autocode is another one. Enforcement stays the kernel's — `classify` bands every
//! effect, the kernel sandbox runs every process, and the kernel event log records every step.

pub mod agent;
pub mod agentd;
pub mod bench;
pub mod config;
pub mod context;
pub mod debuglog;
pub mod exec;
pub mod gateway;
pub mod hooks;
pub mod manifest;
pub mod mcp;
pub mod prompts;
pub mod review;
pub mod roles;
pub mod sdk;
pub mod server;
pub mod sessions;
pub mod skills;
pub mod slash;
pub mod subagent;
pub mod tools;

use std::path::Path;
use std::sync::Arc;

use auto_policy::{ResolvedPolicy, default_sandbox};
use auto_session::SessionStore;

/// Open (or create) a session store rooted under the workspace, honouring AUTO_STATE_DIR.
pub fn open_store(workspace: &Path) -> anyhow::Result<SessionStore> {
    let dir = std::env::var("AUTO_STATE_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| workspace.join(".auto").join("sessions"));
    Ok(SessionStore::new(dir)?)
}

/// A fresh session for one agent run.
pub fn new_session(store: &SessionStore) -> anyhow::Result<auto_session::Session> {
    use auto_events::Hash;
    use auto_events::event::ConfigVersionId;
    Ok(store.create(None, ConfigVersionId(Hash::ZERO))?)
}

/// A fresh session stamped with autocode's real `config_version` (VC-AC-13): the session's
/// identity reflects the prompts + tool descriptors + config that produced it.
pub fn new_session_cfg(
    store: &SessionStore,
    cfg: &config::Config,
) -> anyhow::Result<auto_session::Session> {
    Ok(store.create(None, cfg.version())?)
}

/// The default coding policy: workspace-write sandbox, on-request approval (staged edits
/// under a stricter policy; direct under this one), workspace as the only writable root.
pub fn coding_policy(workspace: &Path) -> ResolvedPolicy {
    ResolvedPolicy::workspace_write(workspace)
}

/// The strongest sandbox this host can enforce (bwrap → Landlock → NullSandbox, honest).
pub fn sandbox() -> Arc<dyn auto_policy::sandbox::SandboxAdapter> {
    default_sandbox()
}
