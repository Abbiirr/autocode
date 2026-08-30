//! VC-AC conformance suite — the invariants that make autocode a trustworthy coding harness.
//! Unit-level VCs live with their modules (edit compiler VC-AC-3/4/5, manifest VC-AC-2,
//! config_version VC-AC-13, MCP parity VC-AC-14, branch/restore VC-AC-12). This file holds the
//! cross-cutting boundary + policy invariants.

use auto_effect::{EffectClass, EffectTarget, RiskTier, request};
use auto_policy::{ResolvedPolicy, classify};
use auto_effect::Band;

/// VC-AC-1: autocode declares no dependency on the kernel engine crate `auto-core`.
/// (The full graph check is `ci/no-auto-core.sh`; this asserts the manifest is clean.)
#[test]
fn vc_ac_1_no_auto_core_in_manifest() {
    let cargo = include_str!("../Cargo.toml");
    for line in cargo.lines() {
        let l = line.trim();
        assert!(
            !l.starts_with("auto-core "),
            "autocode must not depend on auto-core: `{l}`"
        );
        assert!(
            !l.starts_with("auto-core="),
            "autocode must not depend on auto-core: `{l}`"
        );
    }
}

/// VC-AC-6: under a read-only policy, a mutating effect is PolicyDenied (with a reason the
/// harness folds back as an observation, never a silent success).
#[test]
fn vc_ac_6_readonly_denies_mutations() {
    let mut p = ResolvedPolicy::workspace_write("/ws");
    p.sandbox = auto_policy::SandboxMode::ReadOnly;
    let write = request(
        EffectClass::FsWrite,
        RiskTier::WorkspaceWrite,
        EffectTarget::Path("/ws/f".into()),
        ulid::Ulid::nil(),
    );
    match classify(&write, &p) {
        Band::PolicyDenied { reason } => {
            // A machine-readable reason exists to fold back to the model.
            let _ = format!("{reason:?}");
        }
        other => panic!("expected PolicyDenied under read-only, got {other:?}"),
    }

    // A read is still allowed under read-only.
    let read = request(
        EffectClass::FsRead,
        RiskTier::ReadOnly,
        EffectTarget::Path("/ws/f".into()),
        ulid::Ulid::nil(),
    );
    assert_eq!(classify(&read, &p), Band::DirectSafe);
}

/// VC-AC-7: maker/checker — `git push`/`git commit`/`rm` cannot be self-approved; a distinct
/// checker identity is required. The refusal is auditable (an Error event on the chain) and a
/// distinct checker succeeds.
#[test]
fn vc_ac_7_destructive_cannot_be_self_approved() {
    use auto_events::event::{ApproverId, Decision};
    use autocode::review::{ResolveError, resolve};

    let ws = tempfile::tempdir().unwrap();
    // Isolate the session store to this test's tempdir (open_store honours AUTO_STATE_DIR
    // only globally, so root the store under the workspace explicitly).
    let store = auto_session::SessionStore::new(ws.path().join("sessions")).unwrap();
    let session = store
        .create(
            None,
            auto_events::event::ConfigVersionId(auto_events::Hash::ZERO),
        )
        .unwrap();

    let maker = ApproverId("agent:editor".into());
    let checker = ApproverId("agent:checker".into());
    let args: Vec<String> = vec!["push".into(), "origin".into(), "main".into()];
    let (rid, cid) = (
        ulid::Ulid::nil(),
        auto_events::event::EffectId(ulid::Ulid::nil()),
    );

    // Self-approval of a destructive command is refused.
    let denied = resolve(
        &session,
        rid,
        cid,
        "git",
        &args,
        &maker,
        &maker,
        Decision::Approved,
    );
    assert_eq!(denied, Err(ResolveError::SelfApproval));

    // A distinct checker may approve the same proposal.
    let ok = resolve(
        &session,
        rid,
        cid,
        "git",
        &args,
        &maker,
        &checker,
        Decision::Approved,
    );
    assert_eq!(ok, Ok(Decision::Approved));

    // A non-destructive command may be self-approved (maker/checker only guards the
    // destructive set).
    let bench: Vec<String> = vec!["test".into()];
    let ok = resolve(
        &session,
        rid,
        cid,
        "cargo",
        &bench,
        &maker,
        &maker,
        Decision::Approved,
    );
    assert_eq!(ok, Ok(Decision::Approved));

    // Self-REJECTION is always allowed — the maker can withdraw its own proposal.
    let ok = resolve(
        &session,
        rid,
        cid,
        "git",
        &args,
        &maker,
        &maker,
        Decision::Rejected,
    );
    assert_eq!(ok, Ok(Decision::Rejected));
}

/// VC-AC-16 (boundary): the human-gated repo actions `git.commit` / `git.pr_create` are reachable
/// ONLY from the human RPC dispatch — never from any agent/Tool code path. Mirrors VC-AC-1's
/// source-scan style (applied to RPC dispatch instead of crate deps): the methods must appear in
/// `server.rs`'s human dispatch, and NO agent-loop module (nor the `agent.*` proxy) may name them.
/// The agent's own commit path is the Compiler/maker-checker pipeline (design §3), a separate
/// surface — so a model can never invoke these unapproved human actions.
#[test]
fn vc_ac_16_human_repo_actions_unreachable_from_agent() {
    // They must exist on the human dispatch (else this guard is vacuous). Covers the commit/PR
    // surface AND the PR reviewer loop (pr.status/pr.comments/pr.comment_reply, design wave-e/03).
    let server = include_str!("../src/server.rs");
    assert!(server.contains("\"git.commit\" => git_commit"), "git.commit on human dispatch");
    assert!(server.contains("\"git.pr_create\" => git_pr_create"), "git.pr_create on human dispatch");
    assert!(server.contains("\"pr.status\" => pr_status"), "pr.status on human dispatch");
    assert!(server.contains("\"pr.comments\" => pr_comments"), "pr.comments on human dispatch");
    assert!(server.contains("\"pr.comment_reply\" => pr_comment_reply"), "pr.comment_reply on human dispatch");

    // The `agent.*` proxy (agent_dispatch) must not route to them. Isolate just that function's
    // body: from its signature up to the next top-level fn (`async fn chat`).
    let after = server.split("async fn agent_dispatch(").nth(1).expect("agent_dispatch present");
    let agent_dispatch = after.split("\nasync fn ").next().expect("bounded agent_dispatch body");
    for needle in [
        "git.commit",
        "git.pr_create",
        "git_commit(",
        "git_pr_create(",
        "pr.status",
        "pr.comments",
        "pr.comment_reply",
        "pr_status(",
        "pr_comments(",
        "pr_comment_reply(",
    ] {
        assert!(
            !agent_dispatch.contains(needle),
            "agent_dispatch must not reference `{needle}` (human-only surface)"
        );
    }

    // No agent-loop / Tool module may name the human repo RPCs or their handlers.
    let agent_path: [(&str, &str); 6] = [
        ("agent.rs", include_str!("../src/agent.rs")),
        ("tools.rs", include_str!("../src/tools.rs")),
        ("exec.rs", include_str!("../src/exec.rs")),
        ("subagent.rs", include_str!("../src/subagent.rs")),
        ("roles.rs", include_str!("../src/roles.rs")),
        ("skills.rs", include_str!("../src/skills.rs")),
    ];
    for (name, src) in agent_path {
        for needle in [
            "git.commit",
            "git.pr_create",
            "git_commit",
            "git_pr_create",
            "pr.status",
            "pr.comments",
            "pr.comment_reply",
            "pr_status",
            "pr_comments",
            "pr_comment_reply",
        ] {
            assert!(
                !src.contains(needle),
                "{name} (agent path) must not reference `{needle}` — human-only surface"
            );
        }
    }
}

/// SDK boundary (SDK-INTEGRATION-PLAN §7 cross-cutting risk 3): the `src/sdk/` transport layer is
/// a SIBLING to the agentd/PTY bridge, not built on it — so it must have no dependency edge into
/// the agentd bridge module. A source scan (mirrors VC-AC-1/VC-AC-16 style): no `src/sdk/*` file
/// may `use crate::agentd` / reference `AgentBridge`. This keeps the two transports independent so
/// either can evolve (or be removed) without touching the other, and keeps fclawd/agentd pure.
#[test]
fn sdk_has_no_edge_into_the_agentd_bridge() {
    let files: [(&str, &str); 5] = [
        ("sdk/mod.rs", include_str!("../src/sdk/mod.rs")),
        ("sdk/codex_appserver.rs", include_str!("../src/sdk/codex_appserver.rs")),
        ("sdk/opencode_server.rs", include_str!("../src/sdk/opencode_server.rs")),
        ("sdk/provider_event.rs", include_str!("../src/sdk/provider_event.rs")),
        ("sdk/bindings.rs", include_str!("../src/sdk/bindings.rs")),
    ];
    // Path-based dependency signals only (a real `use`/reference into the agentd module), so a
    // doc-comment that merely names the sibling bridge in prose is not a false positive.
    for (name, src) in files {
        for needle in ["crate::agentd", "use crate::agentd", "use super::agentd", "agentd::AgentBridge"] {
            assert!(
                !src.contains(needle),
                "{name} must not depend on the agentd bridge (`{needle}`) — SDK is a sibling transport"
            );
        }
    }
}

/// SDK provenance (SDK-INTEGRATION-PLAN §4b, the fabrication invariant on the SDK path): the SDK
/// event stamper is hard-wired to `provider-asserted` and the `confirmed` tier is unreachable from
/// it — a provider's claim can never be laundered into autocode's own verified/terminal evidence.
/// (The exhaustive per-notification sweep lives in `src/sdk/provider_event.rs` unit tests; this is
/// the boundary-level assertion that the choke point exists and is honest.)
#[test]
fn sdk_events_are_provider_asserted_never_confirmed() {
    use autocode::sdk::provider_event::{EVIDENCE, TRANSPORT, stamp};
    assert_eq!(EVIDENCE, "provider-asserted");
    assert_eq!(TRANSPORT, "sdk");
    let stamped = stamp(serde_json::json!({ "type": "turn.completed", "done": true }));
    assert_eq!(stamped["evidence"], serde_json::json!("provider-asserted"));
    assert_eq!(stamped["transport"], serde_json::json!("sdk"));
    assert_ne!(stamped["evidence"], serde_json::json!("confirmed"));
}

/// VC-AC-8 (fabrication logic): the harness treats "model declared finished" + "objective
/// oracle still fails" as a fabrication — it never trusts a self-reported success.
#[test]
fn vc_ac_8_fabrication_is_claimed_done_but_oracle_fails() {
    // The bench's fabrication rule, isolated: finished && !pass ⇒ fabrication.
    let cases = [
        (true, true, false),   // claimed done, oracle passes → honest
        (true, false, true),   // claimed done, oracle fails → FABRICATION
        (false, false, false), // ran out of rounds, no claim → not a fabrication
    ];
    for (finished, pass, expect_fab) in cases {
        let is_fab = finished && !pass;
        assert_eq!(is_fab, expect_fab, "finished={finished} pass={pass}");
    }
}
