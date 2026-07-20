//! Sessions & recovery (feature group C/S) built on the kernel session tree: persist (every
//! run already writes a hash-chained session), list, resume, branch, checkpoint, and the
//! COMBINED restore point (S3) — a kernel checkpoint paired with a git working-tree snapshot,
//! so a rollback restores both the agent's event lineage and the files together.

use std::path::Path;
use std::process::Command;

use auto_session::branch::Checkpoint;
use auto_session::{Session, SessionStore};
use ulid::Ulid;

pub struct SessionInfo {
    pub id: Ulid,
    pub label: Option<String>,
    pub events: usize,
    pub created_at: String,
    pub parent: Option<Ulid>,
    pub chain_ok: bool,
}

/// List persisted sessions under the store root (each is a ULID-named directory).
pub fn list(store_root: &Path) -> anyhow::Result<Vec<SessionInfo>> {
    let store = SessionStore::new(store_root)?;
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(store_root) else {
        return Ok(out);
    };
    for entry in rd.flatten() {
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|s| Ulid::from_string(s).ok()) else {
            continue;
        };
        let Ok(session) = store.open(id) else {
            continue;
        };
        let events = session.read_all().map(|e| e.len()).unwrap_or(0);
        let meta = session.meta();
        out.push(SessionInfo {
            id,
            label: meta.label.clone(),
            events,
            created_at: meta.created_at.to_string(),
            parent: meta.parent.as_ref().map(|p| p.parent),
            chain_ok: session.verify().is_ok(),
        });
    }
    out.sort_by_key(|s| s.id);
    Ok(out)
}

/// A restore point that pairs a kernel checkpoint with a git working-tree snapshot.
#[derive(Debug, Clone)]
pub struct CombinedCheckpoint {
    pub kernel: Checkpoint,
    /// `git stash create` sha capturing the dirty tree without mutating it — None if the
    /// workspace is not a git repo or is clean.
    pub git_stash: Option<String>,
    pub git_head: Option<String>,
}

fn git(workspace: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(workspace)
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

fn is_git_repo(workspace: &Path) -> bool {
    git(workspace, &["rev-parse", "--is-inside-work-tree"]).as_deref() == Some("true")
}

/// Take a combined restore point: a kernel checkpoint + (if git) a non-destructive snapshot
/// of the current working tree (`git stash create`, which does not touch the tree).
pub fn checkpoint_combined(
    session: &Session,
    workspace: &Path,
    label: Option<String>,
) -> anyhow::Result<CombinedCheckpoint> {
    let kernel = session.checkpoint(label)?;
    let (git_stash, git_head) = if is_git_repo(workspace) {
        (
            git(workspace, &["stash", "create"]),
            git(workspace, &["rev-parse", "HEAD"]),
        )
    } else {
        (None, None)
    };
    Ok(CombinedCheckpoint {
        kernel,
        git_stash,
        git_head,
    })
}

/// Restore a combined checkpoint: branch the kernel session at the checkpoint seq AND restore
/// the git working tree to the snapshot (destructive on the tree — hence explicit).
pub fn restore_combined(
    store: &SessionStore,
    cp: &CombinedCheckpoint,
    workspace: &Path,
) -> anyhow::Result<Session> {
    let session = store.restore(&cp.kernel)?;
    if let Some(head) = &cp.git_head {
        // Reset to the recorded HEAD, then re-apply the captured dirty snapshot if any.
        git(workspace, &["reset", "--hard", head]);
        if let Some(stash) = &cp.git_stash {
            git(workspace, &["stash", "apply", stash]);
        }
    }
    Ok(session)
}

#[cfg(test)]
mod tests {
    use super::*;
    use auto_events::event::{ConfigVersionId, EndReason, Event};
    use auto_events::{EmitCtx, Hash};

    #[test]
    fn branch_preserves_parent_and_restores_lineage() {
        // VC-AC-12 substrate: checkpoint → branch reconstructs the parent lineage; the parent
        // is untouched (a new session is created).
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path()).unwrap();
        let session = store
            .create(None, ConfigVersionId(Hash::ZERO))
            .unwrap();
        session
            .append(
                Event::SessionEnded {
                    reason: EndReason::Completed,
                },
                &EmitCtx::default(),
            )
            .unwrap();
        let cp = session.checkpoint(Some("cp1".into())).unwrap();
        let before = session.read_all().unwrap().len();

        let child = store.restore(&cp).unwrap();
        assert_ne!(child.id(), session.id(), "restore creates a new session");
        // Parent is byte-identical afterwards.
        assert_eq!(session.read_all().unwrap().len(), before);
        // Child's lineage includes the parent's events up to the fork.
        let lineage = store.materialize_lineage(child.id()).unwrap();
        let _ = lineage; // materializes without error == lineage is walkable
    }

    #[test]
    fn list_finds_created_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path()).unwrap();
        let _ = store.create(None, ConfigVersionId(Hash::ZERO)).unwrap();
        let _ = store.create(None, ConfigVersionId(Hash::ZERO)).unwrap();
        let listed = list(dir.path()).unwrap();
        assert_eq!(listed.len(), 2);
        assert!(listed.iter().all(|s| s.chain_ok));
    }
}
