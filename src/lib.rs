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
pub mod envfile;
pub mod exec;
pub mod gateway;
pub mod hooks;
pub mod manifest;
pub mod mcp;
pub mod mcp_client;
pub mod prompts;
pub mod review;
pub mod roles;
pub mod sandbox_win;
pub mod sdk;
pub mod server;
pub mod sessions;
pub mod skills;
pub mod slash;
pub mod stations;
pub mod subagent;
pub mod tools;
pub mod tui;

use std::path::Path;
use std::sync::Arc;

use auto_policy::{ResolvedPolicy, default_sandbox};
use auto_session::SessionStore;

/// Open (or create) a session store rooted under the workspace, honouring AUTO_STATE_DIR.
///
/// Failures here are the user's first contact with a broken environment, so they name the path
/// we tried and — for the case that actually happened on this host — say what to do about it: a
/// full disk surfaced as a bare `os error 112`, which is unactionable unless you already know
/// that 112 is `ERROR_DISK_FULL`. The source error stays in the chain; this only adds context.
pub fn open_store(workspace: &Path) -> anyhow::Result<SessionStore> {
    let dir = std::env::var("AUTO_STATE_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| workspace.join(".auto").join("sessions"));
    SessionStore::new(&dir).map_err(|e| {
        let ctx = store_open_context(&dir, store_io_error(&e));
        anyhow::Error::new(e).context(ctx)
    })
}

/// The io error behind a session-store failure, if it was one. Only `SessionError::Io` can
/// carry a disk-full signal (the other variants are json/chain/lookup failures), so everything
/// else maps to "no io cause" and keeps the plain wording.
fn store_io_error(e: &auto_session::store::SessionError) -> Option<&std::io::Error> {
    match e {
        auto_session::store::SessionError::Io(io) => Some(io),
        _ => None,
    }
}

/// The message for a store that would not open. Pure over (path, cause) so the disk-full
/// wording is unit-testable without filling a disk.
fn store_open_context(dir: &Path, cause: Option<&std::io::Error>) -> String {
    let base = format!("cannot open the session store at {}", dir.display());
    match cause {
        Some(io) if is_disk_full(io) => format!(
            "{base}: disk full — free space on {} (autocode writes one event log per run there)",
            drive_hint(dir)
        ),
        _ => base,
    }
}

/// Did this io error mean "no space left"? `ErrorKind::StorageFull` covers the platforms whose
/// mapping std knows (ENOSPC on unix); Windows raw codes are matched explicitly because a
/// `CreateDirectory`/`WriteFile` failure can arrive as an uncategorised
/// `ERROR_DISK_FULL` (112) or `ERROR_HANDLE_DISK_FULL` (39).
fn is_disk_full(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::StorageFull
        || (cfg!(windows) && matches!(e.raw_os_error(), Some(112) | Some(39)))
}

/// The volume the user has to free space on: `K:` on Windows, the mount root elsewhere.
/// Falls back to the path itself when it has no recognisable prefix (a relative path).
fn drive_hint(dir: &Path) -> String {
    use std::path::Component;
    match dir.components().next() {
        Some(Component::Prefix(p)) => p.as_os_str().to_string_lossy().to_string(),
        Some(Component::RootDir) => "/".to_string(),
        _ => dir.display().to_string(),
    }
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
///
/// Windows has no rung on that ladder, so the kernel returns `NullSandbox` — which refuses
/// every spawn, killing the VERIFY half of Plan-Execute-Verify (HARNESS_BEHAVIOR.md §B2/§D4).
/// There we substitute autocode's own unconfined-but-scoped process adapter, which reports
/// `reduced_guarantees` and a name that says it confines nothing. Only when the kernel itself
/// gave up (`null`): if it ever grows a real Windows backend, that backend wins — this must
/// never downgrade a host that *can* enforce.
pub fn sandbox() -> Arc<dyn auto_policy::sandbox::SandboxAdapter> {
    let kernel = default_sandbox();
    #[cfg(windows)]
    if kernel.capabilities().name == "null" {
        return Arc::new(sandbox_win::WindowsProcessSandbox::new());
    }
    kernel
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enospc(raw: i32) -> std::io::Error {
        std::io::Error::from_raw_os_error(raw)
    }

    /// The live failure: `SessionStore::new` on a full `K:` came back as bare `os error 112`.
    #[test]
    fn a_full_disk_is_named_as_such_with_the_volume_to_free() {
        let dir = Path::new(r"K:\projects\ws\.auto\sessions");
        let msg = store_open_context(dir, Some(&enospc(112)));
        assert!(msg.contains("disk full"), "{msg}");
        assert!(
            msg.contains(r"K:\projects\ws\.auto\sessions"),
            "names the store path: {msg}"
        );
        if cfg!(windows) {
            assert!(msg.contains("free space on K:"), "names the volume: {msg}");
        }
    }

    /// Every other failure keeps the plain wording — we must not claim a full disk on, say, a
    /// permission error, and the source error carries the real reason anyway.
    #[test]
    fn other_io_failures_do_not_claim_a_full_disk() {
        let dir = Path::new("/ws/.auto/sessions");
        let msg = store_open_context(
            dir,
            Some(&std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
        );
        assert!(!msg.contains("disk full"), "{msg}");
        assert!(msg.contains("/ws/.auto/sessions"), "{msg}");
        assert!(!store_open_context(dir, None).contains("disk full"));
    }

    #[test]
    fn disk_full_recognises_the_kind_and_the_windows_raw_codes() {
        assert!(is_disk_full(&std::io::Error::from(
            std::io::ErrorKind::StorageFull
        )));
        assert_eq!(is_disk_full(&enospc(112)), cfg!(windows), "ERROR_DISK_FULL");
        assert_eq!(
            is_disk_full(&enospc(39)),
            cfg!(windows),
            "ERROR_HANDLE_DISK_FULL"
        );
        assert!(!is_disk_full(&std::io::Error::from(
            std::io::ErrorKind::NotFound
        )));
    }

    #[test]
    fn drive_hint_picks_the_volume() {
        assert_eq!(drive_hint(Path::new("/ws/.auto")), "/");
        assert_eq!(drive_hint(Path::new(".auto/sessions")), ".auto/sessions");
        if cfg!(windows) {
            assert_eq!(drive_hint(Path::new(r"K:\projects\ws")), "K:");
        }
    }
}
