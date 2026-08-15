//! Subagents (feature group F). An explorer/reviewer/test-runner runs in a CHILD session
//! (branched from the parent, so it appears in the session tree) under a policy that is
//! strictly ≤ the parent's (tighten-only, VC-AC-11): a subagent can never hold a wider profile
//! than its parent. Its findings fold back to the parent as an observation.

use std::path::{Path, PathBuf};

use auto_policy::SandboxMode;
use auto_session::{Session, SessionStore};

use crate::agent::{Agent, Profile, RunReport};
use crate::config::Config;
use crate::gateway::Gateway;

#[derive(Clone, Copy, Debug)]
pub enum SubagentKind {
    /// Read-only recon.
    Explorer,
    /// Read-only critique of the working tree / staged changes.
    Reviewer,
    /// Runs the verification profile (may write only to run tests).
    TestRunner,
}

impl SubagentKind {
    fn prompt(&self) -> &'static str {
        match self {
            SubagentKind::Explorer => {
                "You are an EXPLORER subagent (read-only). Investigate the \
                question using read_file/grep/list_files and report concise findings: the \
                relevant files, symbols, and where the answer lives. Do not edit anything."
            }
            SubagentKind::Reviewer => {
                "You are a REVIEWER subagent (read-only). Inspect the code \
                and report concrete correctness/risk findings, most severe first, each with \
                file:line and a one-line fix. Do not edit anything."
            }
            SubagentKind::TestRunner => {
                "You are a TEST-RUNNER subagent. Run the project's tests \
                with run_command and report the exact pass/fail result. Do not change source."
            }
        }
    }
    /// The widest sandbox this kind ever wants (still capped by the parent).
    fn desired(&self) -> SandboxMode {
        match self {
            SubagentKind::Explorer | SubagentKind::Reviewer => SandboxMode::ReadOnly,
            SubagentKind::TestRunner => SandboxMode::WorkspaceWrite,
        }
    }
}

/// Tighten-only fold: the child sandbox is the tighter of (parent, requested) — never wider
/// than the parent. `SandboxMode: Ord` (ReadOnly < WorkspaceWrite < DangerFullAccess) makes
/// `min` exactly "≤ both", hence ≤ parent (VC-AC-11).
pub fn tighten(parent: SandboxMode, requested: SandboxMode) -> SandboxMode {
    parent.min(requested)
}

/// Branch a child session at the parent's current head (records the parent link).
fn branch_child(store: &SessionStore, parent: &Session, label: &str) -> anyhow::Result<Session> {
    let cp = parent.checkpoint(Some(label.to_string()))?;
    Ok(store.restore(&cp)?)
}

/// Run a subagent as a child session under a tightened policy. Returns its report; the
/// caller folds `report.final_text` back to the parent as an observation.
pub async fn run(
    kind: SubagentKind,
    cfg: &Config,
    workspace: &Path,
    store: &SessionStore,
    parent: &Session,
    parent_sandbox: SandboxMode,
    task: &str,
) -> anyhow::Result<RunReport> {
    let child = branch_child(store, parent, "subagent")?;
    let mut policy = cfg.policy(workspace);
    policy.sandbox = tighten(parent_sandbox, kind.desired());

    let mut agent = Agent::build(
        Profile::Autocode,
        cfg.resolve(&cfg.model),
        workspace,
        Gateway::from_env()?.with_endpoints(cfg),
        child,
        policy,
        crate::sandbox(),
        10,
    );
    agent.set_verify_commands(cfg.verify.clone());
    agent.augment_system(kind.prompt());
    Ok(agent.run(task).await)
}

/// Start a subagent without borrowing the parent `Agent`, so interactive callers can keep their
/// composer and event loop responsive. The child session and its tightened sandbox are fixed
/// before the task is spawned; background execution therefore cannot widen the parent's ceiling.
pub fn spawn(
    kind: SubagentKind,
    cfg: &Config,
    workspace: &Path,
    parent: &Session,
    parent_sandbox: SandboxMode,
    task: String,
) -> anyhow::Result<tokio::task::JoinHandle<anyhow::Result<RunReport>>> {
    let store = crate::open_store(workspace)?;
    let child = branch_child(&store, parent, "subagent")?;
    let cfg = cfg.clone();
    let workspace = PathBuf::from(workspace);
    let child_sandbox = tighten(parent_sandbox, kind.desired());

    Ok(tokio::spawn(async move {
        let mut policy = cfg.policy(&workspace);
        policy.sandbox = child_sandbox;
        let mut agent = Agent::build(
            Profile::Autocode,
            cfg.resolve(&cfg.model),
            &workspace,
            Gateway::from_env()?.with_endpoints(&cfg),
            child,
            policy,
            crate::sandbox(),
            10,
        );
        agent.set_verify_commands(cfg.verify.clone());
        agent.augment_system(kind.prompt());
        Ok(agent.run(&task).await)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use auto_events::event::{ConfigVersionId, EndReason, Event};
    use auto_events::{EmitCtx, Hash};

    #[test]
    fn tighten_never_widens_past_parent() {
        // VC-AC-11: whatever a subagent asks for, it never exceeds the parent.
        use SandboxMode::*;
        assert_eq!(tighten(ReadOnly, WorkspaceWrite), ReadOnly);
        assert_eq!(tighten(WorkspaceWrite, DangerFullAccess), WorkspaceWrite);
        assert_eq!(tighten(WorkspaceWrite, ReadOnly), ReadOnly);
        for &p in &[ReadOnly, WorkspaceWrite, DangerFullAccess] {
            for &r in &[ReadOnly, WorkspaceWrite, DangerFullAccess] {
                assert!(tighten(p, r) <= p, "child must be ≤ parent");
            }
        }
    }

    #[test]
    fn subagent_runs_as_child_session() {
        // The subagent's session is a branch of the parent (appears in the session tree).
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path()).unwrap();
        let parent = store.create(None, ConfigVersionId(Hash::ZERO)).unwrap();
        parent
            .append(
                Event::SessionEnded {
                    reason: EndReason::Completed,
                },
                &EmitCtx::default(),
            )
            .unwrap();
        let child = branch_child(&store, &parent, "explorer").unwrap();
        assert_eq!(
            child.meta().parent.as_ref().map(|p| p.parent),
            Some(parent.id()),
            "child records the parent link"
        );
        assert_ne!(child.id(), parent.id());
    }
}
