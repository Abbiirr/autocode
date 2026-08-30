//! `AutoCtx` — autocode's `ToolCtx`, the effect broker composed from KERNEL primitives.
//!
//! This mirrors the kernel engine's `EngineCtx` but lives in autocode so autocode has NO
//! dependency path into `auto-core` (VC-AC-1). It changes nothing about the enforcement: the
//! emission gate is the kernel's `any_covers`, the banding is the kernel's `classify` (P2 —
//! only the policy crate decides), execution routes process spawns through the kernel
//! `SandboxAdapter`, and every transition is a kernel `Event` on the hash-chained log (P3).
//! autocode only orchestrates the sequence; it holds no policy authority of its own.

use std::path::{Path, PathBuf};

use auto_effect::spec::any_covers;
use auto_effect::{
    Band, DenyReason, EffectClass, EffectRequest, EffectSpec, EffectTarget, SecretHandle,
};
use auto_events::event::{
    ApproverId, EffectId, ErrorScope, Event, ReviewKind, ReviewState, ToolCallId,
};
use auto_events::{EmitCtx, new_ulid};
use auto_policy::classify;
use auto_policy::sandbox::{SandboxAdapter, SandboxCommand, SandboxScope};
use auto_policy::{ResolvedPolicy, SecretRegistry};
use auto_session::Session;
use auto_tool::{EffectOutcome, ToolCtx};
use serde_json::{Value, json};
use ulid::Ulid;

/// Execute a banded effect. fs ops run in-process (confined to the workspace by policy scope
/// + the process sandbox); process spawns route through the kernel sandbox adapter.
pub fn execute_effect(
    req: &EffectRequest,
    sandbox: &dyn SandboxAdapter,
    workspace: &Path,
) -> Result<Value, String> {
    match req.class {
        EffectClass::FsWrite | EffectClass::ArtifactWrite => {
            let path = path_target(req)?;
            let content = req
                .params
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("");
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(&path, content).map_err(|e| e.to_string())?;
            Ok(json!({ "written": path.display().to_string(), "bytes": content.len() }))
        }
        EffectClass::FsRead => {
            let path = path_target(req)?;
            if path.is_dir() {
                // A directory read is brokered too: autocode's domain walk (skip VCS/build
                // dirs) lives here in autocode's execute path, never in the kernel.
                Ok(json!({ "entries": walk_dir(&path, &path, 4000) }))
            } else {
                let content = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
                Ok(json!({ "content": content }))
            }
        }
        EffectClass::ProcessSpawn => {
            let program = req
                .params
                .get("program")
                .and_then(Value::as_str)
                .ok_or("process.spawn needs a program")?;
            let args: Vec<String> = req
                .params
                .get("args")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            let scope = SandboxScope {
                read: vec![workspace.to_path_buf()],
                write: vec![workspace.to_path_buf()],
                egress: Default::default(),
                allow_network: false,
            };
            // Wall-clock bound EVERY spawn: a model can easily produce (or "fix" into)
            // code that never terminates; without this a single infinite loop hangs the
            // whole harness. `timeout -k` SIGKILLs if SIGTERM is ignored.
            let secs =
                cmd_timeout_secs(std::env::var("AUTOCODE_CMD_TIMEOUT_SECS").ok().as_deref());
            let (prog, argv) = wrap_timeout(program, args, secs);
            let cmd = SandboxCommand {
                program: prog,
                args: argv,
                cwd: workspace.to_path_buf(),
            };
            // The spawn blocks for up to the whole wall-clock bound. On the multi-thread
            // runtime, tell tokio so the parked worker is backfilled instead of starving
            // concurrent I/O (SSE readers, WS writers) for the duration; in sync or
            // current-thread contexts run inline as before.
            let run = || sandbox.run(&cmd, &scope);
            let out = match tokio::runtime::Handle::try_current() {
                Ok(h) if h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
                    tokio::task::block_in_place(run)
                }
                _ => run(),
            }
            .map_err(|e| e.to_string())?;
            Ok(json!({
                "exit": out.status,
                "stdout": String::from_utf8_lossy(&out.stdout),
                "stderr": String::from_utf8_lossy(&out.stderr),
            }))
        }
        _ => Ok(json!({})),
    }
}

fn path_target(req: &EffectRequest) -> Result<PathBuf, String> {
    match &req.target {
        EffectTarget::Path(p) => Ok(p.clone()),
        _ => Err("effect needs a path target".into()),
    }
}

/// Wall-clock bound for spawned commands, in seconds. Default 25 keeps a stuck process from
/// hanging a whole turn; `AUTOCODE_CMD_TIMEOUT_SECS` raises it for real build/test suites.
/// Floored at 5 so a typo cannot make every command fail instantly. Pure for unit-testability.
fn cmd_timeout_secs(raw: Option<&str>) -> u32 {
    raw.and_then(|s| s.trim().parse::<u32>().ok())
        .map(|v| v.max(5))
        .unwrap_or(25)
}

/// Wrap `program args…` in `timeout -k 5 <secs> program args…` if `timeout(1)` is available,
/// so no spawned process can run unbounded. Falls back to the bare command otherwise.
pub fn wrap_timeout(program: &str, args: Vec<String>, secs: u32) -> (String, Vec<String>) {
    if which_timeout() {
        let mut argv = vec!["-k".into(), "5".into(), secs.to_string(), program.to_string()];
        argv.extend(args);
        ("timeout".into(), argv)
    } else {
        (program.into(), args)
    }
}

fn which_timeout() -> bool {
    std::path::Path::new("/usr/bin/timeout").exists()
        || std::path::Path::new("/bin/timeout").exists()
}

const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "__pycache__",
    ".venv",
    "venv",
    ".auto",
    ".mypy_cache",
    ".pytest_cache",
    // Heavy JS/TS build + cache output — walking these on a real monorepo (e.g. a 20-repo workspace)
    // was the difference between an empty/laggy tree and a fast one; they hold generated artifacts, not
    // source, so the editor never wants them.
    "dist",
    "build",
    "out",
    "coverage",
    ".next",
    ".nuxt",
    ".cache",
    ".turbo",
    ".nyc_output",
    "vendor",
    ".gradle",
    ".idea",
    ".vscode",
];

/// Recursive, deterministic (sorted) file listing rooted at `root`, returning paths relative
/// to `base`. Skips VCS/build dirs and caps output. Pure domain logic — autocode's, not the
/// kernel's.
///
/// Breadth-first (FIFO): on a large multi-repo workspace this fills the `cap` with the shallow,
/// representative files across ALL top-level repos first, instead of DFS burrowing into one deep
/// subtree and exhausting the cap there (which left most repos invisible in the editor tree).
pub fn walk_dir(root: &Path, base: &Path, cap: usize) -> Vec<String> {
    use std::collections::VecDeque;
    let mut out = Vec::new();
    let mut queue: VecDeque<std::path::PathBuf> = VecDeque::new();
    queue.push_back(root.to_path_buf());
    while let Some(dir) = queue.pop_front() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
        entries.sort();
        for p in entries {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if p.is_dir() {
                if !SKIP_DIRS.contains(&name) && !name.starts_with('.') {
                    queue.push_back(p);
                }
            } else if let Ok(rel) = p.strip_prefix(base) {
                out.push(rel.to_string_lossy().to_string());
                if out.len() >= cap {
                    out.sort();
                    return out;
                }
            }
        }
    }
    out.sort();
    out
}

/// The world-access surface handed to a tool. All fields are borrows of agent-owned state;
/// the Session's internal locking makes appends safe across the async tool call.
pub struct AutoCtx<'a> {
    pub session: &'a Session,
    pub policy: &'a ResolvedPolicy,
    pub sandbox: &'a dyn SandboxAdapter,
    pub secrets: &'a SecretRegistry,
    pub workspace: &'a Path,
    pub declared: &'a [EffectSpec],
    pub turn_id: Ulid,
    /// The tool call this context is serving. Every effect it emits records this as its
    /// parent, so an effect can be traced back to the call that produced it.
    pub tool_call_id: ToolCallId,
}

impl ToolCtx for AutoCtx<'_> {
    fn emit_effect(&self, req: EffectRequest) -> EffectOutcome {
        let ctx = EmitCtx::turn(self.turn_id);

        // Emission gate (VC-AC-2 / kernel VC-EF-2): a request outside the tool's declared
        // EffectSpecs is a violation and never reaches classify/sandbox.
        if !any_covers(self.declared, &req, self.workspace) {
            let _ = self.session.append(
                Event::Error {
                    scope: ErrorScope::Broker,
                    code: "policy_violation".into(),
                    message: format!("undeclared effect {:?}", req.class),
                },
                &ctx,
            );
            return EffectOutcome::Denied {
                reason: DenyReason::PolicyViolation,
            };
        }

        let effect_id = EffectId::new();
        let band = classify(&req, self.policy); // P2: the kernel policy crate decides.
        let _ = self.session.append(
            Event::EffectClassified {
                effect_id,
                tool_call_id: self.tool_call_id,
                request: req.clone(),
                band: band.clone(),
            },
            &ctx,
        );

        match band {
            Band::DirectSafe => match execute_effect(&req, self.sandbox, self.workspace) {
                Ok(output) => EffectOutcome::Executed { output },
                Err(e) => EffectOutcome::Denied {
                    reason: DenyReason::Other(e),
                },
            },
            Band::StagedForReview { .. } => {
                // v0: record the proposal; a mutating effect under a staging policy waits for
                // approval. The benchmark runs under workspace-write+on-request, so in-scope
                // fs/process effects are DirectSafe and this path is exercised by policy tests.
                let review_id = new_ulid();
                let _ = self.session.append(
                    Event::ReviewProposed {
                        review_id,
                        effect_id,
                        kind: ReviewKind::GenericEffectCard,
                    },
                    &ctx,
                );
                let _ = self.session.append(
                    Event::ReviewTransition {
                        review_id,
                        to: ReviewState::Staged,
                    },
                    &EmitCtx::default(),
                );
                let _ = ApproverId("autocode".to_string());
                EffectOutcome::Staged { review_id }
            }
            Band::PolicyDenied { reason } => EffectOutcome::Denied { reason },
        }
    }

    fn emit_event(&self, kind: Event) {
        let _ = self.session.append(kind, &EmitCtx::turn(self.turn_id));
    }

    fn secret(&self, name: &str) -> Option<SecretHandle> {
        self.secrets.handle(name)
    }

    fn cwd(&self) -> &Path {
        self.workspace
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cmd_timeout_defaults_floors_and_overrides() {
        assert_eq!(cmd_timeout_secs(None), 25);
        assert_eq!(cmd_timeout_secs(Some("garbage")), 25);
        assert_eq!(cmd_timeout_secs(Some("300")), 300);
        assert_eq!(cmd_timeout_secs(Some("1")), 5);
    }
}
