//! Hooks (feature group G). Manifest/config-declared commands that fire at lifecycle and
//! tool-call boundaries. A hook is NOT special: it runs as a `process.spawn` effect through
//! the same classify + sandbox + event path as any tool (H1 — "the kernel treats hooks as
//! effects"), so a hook can't escape policy. Loaded from `.autocode/hooks.toml`.

use std::path::Path;

use auto_effect::{EffectClass, EffectRequest, EffectTarget, RiskTier, request};
use auto_events::event::{Band, EffectId, Event, StepId, ToolCallId, ToolId};
use auto_events::{EmitCtx, new_ulid};
use auto_policy::sandbox::SandboxAdapter;
use auto_policy::{ResolvedPolicy, classify};
use auto_session::Session;
use serde::Deserialize;
use serde_json::json;
use ulid::Ulid;

#[derive(Deserialize, Debug, Clone)]
pub struct Hook {
    /// Lifecycle/tool event: session_start | session_end | pre_tool_call | post_tool_call.
    pub on: String,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Deserialize, Default)]
struct HooksFile {
    #[serde(default)]
    hooks: Vec<Hook>,
}

/// Load hooks from `.autocode/hooks.toml` (absent ⇒ none).
pub fn load(workspace: &Path) -> Vec<Hook> {
    let path = workspace.join(".autocode/hooks.toml");
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| toml::from_str::<HooksFile>(&s).ok())
        .map(|f| f.hooks)
        .unwrap_or_default()
}

/// Fire all hooks registered for `event`, each as a banded, recorded `process.spawn`. Returns
/// the number fired. A denied hook (policy too tight) is skipped, not fatal.
pub fn fire(
    hooks: &[Hook],
    event: &str,
    session: &Session,
    policy: &ResolvedPolicy,
    sandbox: &dyn SandboxAdapter,
    workspace: &Path,
    turn_id: Ulid,
) -> usize {
    let mut fired = 0;
    for h in hooks.iter().filter(|h| h.on == event) {
        let mut req: EffectRequest = request(
            EffectClass::ProcessSpawn,
            RiskTier::WorkspaceWrite,
            EffectTarget::None,
            new_ulid(),
        );
        req.params = json!({ "program": h.program, "args": h.args });
        let band = classify(&req, policy);
        let tool_call_id = ToolCallId::new();
        let ctx = EmitCtx::turn(turn_id);
        let _ = session.append(
            Event::ToolCall {
                call_id: tool_call_id,
                step_id: StepId::new(),
                tool: ToolId(format!("hook:{event}")),
                args_digest: auto_events::digest(&auto_events::jcs::canonicalize(&req.params)),
            },
            &ctx,
        );
        let _ = session.append(
            Event::EffectClassified {
                effect_id: EffectId::new(),
                tool_call_id,
                request: req.clone(),
                band: band.clone(),
            },
            &ctx,
        );
        if let Band::DirectSafe = band {
            let _ = crate::exec::execute_effect(&req, sandbox, workspace);
            fired += 1;
        }
    }
    fired
}

#[cfg(test)]
mod tests {
    use super::*;
    use auto_events::Hash;
    use auto_events::event::ConfigVersionId;
    use auto_policy::default_sandbox;
    use auto_session::SessionStore;

    #[test]
    fn loads_and_fires_hooks_through_banding() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".autocode")).unwrap();
        std::fs::write(
            dir.path().join(".autocode/hooks.toml"),
            "[[hooks]]\non = \"session_start\"\nprogram = \"true\"\nargs = []\n",
        )
        .unwrap();
        let hooks = load(dir.path());
        assert_eq!(hooks.len(), 1);
        assert_eq!(hooks[0].on, "session_start");

        let store = SessionStore::new(dir.path().join(".auto")).unwrap();
        let session = store.create(None, ConfigVersionId(Hash::ZERO)).unwrap();
        let policy = ResolvedPolicy::workspace_write(dir.path());
        let n = fire(
            &hooks,
            "session_start",
            &session,
            &policy,
            default_sandbox().as_ref(),
            dir.path(),
            Ulid::nil(),
        );
        assert_eq!(n, 1, "the session_start hook fired");
        let events = session.read_all().unwrap();
        let (effect_index, parent) = events
            .iter()
            .enumerate()
            .find_map(|(index, envelope)| match &envelope.kind {
                Event::EffectClassified { tool_call_id, .. } => Some((index, *tool_call_id)),
                _ => None,
            })
            .expect("hook emitted an EffectClassified event");
        assert!(events[..effect_index].iter().any(|envelope| matches!(
            &envelope.kind,
            Event::ToolCall { call_id, .. } if *call_id == parent
        )));
    }
}
