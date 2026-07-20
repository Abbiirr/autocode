//! The canonical normalizer — codex app-server protocol → autocode's `on_agent_event`
//! session-event vocabulary (SDK-INTEGRATION-PLAN §1c/§4a). One job: a provider-native
//! message becomes one canonical shape the IDE already renders. This is the Rust analogue of
//! t3code's `providerRuntime.ts` funnel, scoped to the surface S1 actually consumes.
//!
//! ## Provenance is stamped HERE and nowhere else (§4b, the fabrication invariant)
//! Every SDK event carries `transport:"sdk"` and `evidence:"provider-asserted"`. The provider
//! *told* us a thing happened; autocode did not independently observe it. The `confirmed` tier
//! is reserved for effects autocode watched itself (a real sandboxed `process.spawn`, a git
//! working-tree diff it computed) and an SDK event may NEVER claim it. [`stamp`] is the single
//! choke point, so it is structurally impossible for a normalized SDK event to masquerade as
//! terminal/verified evidence (tests/sdk_codex.rs asserts the invariant over every branch).

use serde_json::{Value, json};

/// The only evidence tier an SDK event may carry. Never `confirmed` (§4b).
pub const EVIDENCE: &str = "provider-asserted";
/// Transport marker on every SDK session + event.
pub const TRANSPORT: &str = "sdk";

/// Stamp a canonical event body with SDK transport + provider-asserted provenance. The single
/// place provenance is written — the whole honesty contract rides on this being the choke point.
pub fn stamp(mut ev: Value) -> Value {
    if let Some(o) = ev.as_object_mut() {
        o.insert("transport".into(), json!(TRANSPORT));
        o.insert("evidence".into(), json!(EVIDENCE));
    }
    ev
}

/// Pull the common `(threadId, turnId, itemId)` correlation triple when present.
fn ids(p: &Value) -> Value {
    let mut o = serde_json::Map::new();
    for (src, dst) in [("threadId", "thread_id"), ("turnId", "turn_id"), ("itemId", "item_id")] {
        if let Some(v) = p.get(src) {
            if !v.is_null() {
                o.insert(dst.into(), v.clone());
            }
        }
    }
    Value::Object(o)
}

/// Merge extra fields into a `{type: ...}` base (both must be objects).
fn ev(kind: &str, extra: Value) -> Value {
    let mut base = json!({ "type": kind });
    if let (Some(b), Some(e)) = (base.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            b.insert(k.clone(), v.clone());
        }
    }
    base
}

/// Normalize a codex server→client **notification** into a canonical session-event body
/// (unstamped — the driver calls [`stamp`] before emitting). Returns `None` for notifications
/// we deliberately drop (MCP startup noise, remote-control status, realtime audio, fs watch, …):
/// forwarding them verbatim would leak codex internals the IDE has no contract for.
pub fn normalize_notification(method: &str, p: &Value) -> Option<Value> {
    let with_ids = |kind: &str, extra: Value| {
        let mut base = ev(kind, ids(p));
        if let (Some(b), Some(e)) = (base.as_object_mut(), extra.as_object()) {
            for (k, v) in e {
                b.insert(k.clone(), v.clone());
            }
        }
        base
    };
    let s = |k: &str| p.get(k).cloned().unwrap_or(Value::Null);
    Some(match method {
        // ---- session / thread lifecycle ----
        "thread/started" => with_ids(
            "session.configured",
            json!({ "thread": p.get("thread").cloned().unwrap_or(Value::Null) }),
        ),
        "thread/status/changed" => with_ids("session.state", json!({ "status": s("status") })),
        "thread/tokenUsage/updated" => {
            with_ids("token.usage", json!({ "token_usage": s("tokenUsage") }))
        }
        // Per-turn settings echo — carries the model actually in effect for the turn, so a live
        // `agent.model.change` is provable *from the event stream* (§5a), not just our own request.
        "thread/settings/updated" => {
            let ts = p.get("threadSettings").cloned().unwrap_or(Value::Null);
            with_ids(
                "session.settings",
                json!({
                    "model": ts.get("model").cloned().unwrap_or(Value::Null),
                    "effort": ts.get("effort").cloned().unwrap_or(Value::Null),
                    "settings": ts,
                }),
            )
        }
        "thread/compacted" => with_ids("context.compaction", json!({})),

        // ---- turn lifecycle ----
        "turn/started" => with_ids("turn.started", json!({ "state": "running" })),
        // The headline win: an EXPLICIT done signal, no PTY quiescence guessing (§4a).
        "turn/completed" => {
            let turn = p.get("turn").cloned().unwrap_or(Value::Null);
            with_ids(
                "turn.completed",
                json!({
                    "done": true,
                    "status": turn.get("status").cloned().unwrap_or(Value::Null),
                    "error": turn.get("error").cloned().unwrap_or(Value::Null),
                }),
            )
        }
        "turn/diff/updated" => with_ids("turn.diff.updated", json!({ "diff": s("diff") })),
        "turn/plan/updated" => with_ids(
            "turn.plan.updated",
            json!({ "plan": s("plan"), "explanation": s("explanation") }),
        ),

        // ---- transcript items ----
        "item/started" => {
            let item = p.get("item").cloned().unwrap_or(Value::Null);
            with_ids(
                "item.started",
                json!({ "item_type": item.get("type").cloned().unwrap_or(Value::Null), "item": item }),
            )
        }
        "item/completed" => {
            let item = p.get("item").cloned().unwrap_or(Value::Null);
            // Assistant text is surfaced as `text` for the common render path; the full item
            // rides along under `item` for anything richer.
            with_ids(
                "item.completed",
                json!({
                    "item_type": item.get("type").cloned().unwrap_or(Value::Null),
                    "text": item.get("text").cloned().unwrap_or(Value::Null),
                    "item": item,
                }),
            )
        }
        "item/agentMessage/delta" => with_ids("content.delta", json!({ "delta": s("delta") })),
        "item/reasoning/textDelta" | "item/reasoning/summaryTextDelta" => {
            with_ids("reasoning.delta", json!({ "delta": s("delta") }))
        }
        "item/commandExecution/outputDelta" => {
            with_ids("tool.output.delta", json!({ "delta": s("delta") }))
        }
        "item/fileChange/patchUpdated" => {
            with_ids("file.change", json!({ "changes": s("changes") }))
        }

        // ---- model / diagnostics ----
        "model/rerouted" => with_ids(
            "model.rerouted",
            json!({ "from": s("fromModel"), "to": s("toModel"), "reason": s("reason") }),
        ),
        // A codex error/warning is the PROVIDER's report, not autocode's verdict — it renders as a
        // provider-asserted runtime event, never promoted into an autocode-owned failure claim.
        "error" => with_ids(
            "runtime.error",
            json!({ "error": s("error"), "will_retry": s("willRetry") }),
        ),
        "warning" => with_ids("runtime.warning", json!({ "message": s("message") })),

        // Everything else (MCP startup, remote control, realtime, fs watch, …) is codex-internal
        // noise with no IDE contract — dropped rather than leaked.
        _ => return None,
    })
}

/// The canonical approval/user-input request kinds (SDK-INTEGRATION-PLAN §1c `CanonicalRequestType`).
fn request_kind(method: &str) -> &'static str {
    match method {
        "item/commandExecution/requestApproval" | "execCommandApproval" => {
            "command_execution_approval"
        }
        "item/fileChange/requestApproval" | "applyPatchApproval" => "file_change_approval",
        "item/permissions/requestApproval" => "permissions_approval",
        "item/tool/requestUserInput" => "tool_user_input",
        _ => "unknown",
    }
}

/// Normalize a codex server→client **request** (an approval / user-input it asks *us*) into a
/// canonical `request.opened` body. `request_id` is our stringified JSON-RPC id — the token the
/// IDE echoes back on `agent.approval` so the driver can answer the exact pending request (§5b).
/// This is the structured approval surface external PTY agents never had (their approvals are
/// keystroke-injected into a TUI); the human decision still passes through untouched (VC-AC-7).
pub fn normalize_request(method: &str, request_id: &str, p: &Value) -> Value {
    let mut base = ev("request.opened", ids(p));
    if let Some(o) = base.as_object_mut() {
        o.insert("request_id".into(), json!(request_id));
        o.insert("request_type".into(), json!(request_kind(method)));
        o.insert("codex_method".into(), json!(method));
        // Human-readable context the approval UI renders (command / reason / permissions).
        for key in ["command", "reason", "cwd", "permissions", "questions", "changes"] {
            if let Some(v) = p.get(key) {
                if !v.is_null() {
                    o.insert(key.into(), v.clone());
                }
            }
        }
    }
    base
}

/// Map a human decision (`approved` / `denied`) to the codex reply payload for the request
/// method that raised it. codex's decision vocabularies differ per request kind; this keeps the
/// human's binary intent faithful while speaking each mechanism's exact enum.
pub fn approval_reply(method: &str, approved: bool) -> Value {
    match method {
        // Modern per-item approvals: accept / decline.
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            json!({ "decision": if approved { "accept" } else { "decline" } })
        }
        // Legacy exec/apply-patch approvals: approved / denied (ReviewDecision).
        "execCommandApproval" | "applyPatchApproval" => {
            json!({ "decision": if approved { "approved" } else { "denied" } })
        }
        // Anything else we route through the same accept/decline shape as a safe default.
        _ => json!({ "decision": if approved { "accept" } else { "decline" } }),
    }
}

// ============================================================================================
// opencode `serve` normalizer (SDK-INTEGRATION-PLAN §2b/§4a S2). opencode's `/api/event` SSE
// stream carries one flat envelope per event — `{id, type, data, durable?, location?}` — where
// `type` is a dotted literal (`session.next.step.ended`, …) and `data` holds the payload. This is
// the opencode analogue of [`normalize_notification`] above; same job, same [`stamp`] choke point,
// same honesty invariant (never `confirmed`).
// ============================================================================================

/// Pull the opencode correlation ids present on a given event payload (opencode has no single
/// `threadId`/`turnId`/`itemId` triple like codex — different event kinds carry different subsets
/// of `messageID`/`assistantMessageID`/`textID`/`reasoningID`/`callID`). Whichever are present are
/// folded onto `message_id`/`text_id`/`reasoning_id`/`call_id` for the IDE to correlate on.
fn oc_ids(d: &Value) -> Value {
    let mut o = serde_json::Map::new();
    for (src, dst) in [
        ("messageID", "message_id"),
        ("assistantMessageID", "message_id"),
        ("textID", "text_id"),
        ("reasoningID", "reasoning_id"),
        ("callID", "call_id"),
    ] {
        if let Some(v) = d.get(src) {
            if !v.is_null() {
                o.entry(dst.to_string()).or_insert_with(|| v.clone());
            }
        }
    }
    Value::Object(o)
}

/// Render an opencode `ModelRef` (`{id, providerID, variant?}`) as our `providerID/id` model
/// string convention (the same shape `agent.create`/`agent.model.change` accept for opencode).
pub fn model_ref_to_string(m: &Value) -> Option<String> {
    let id = m.get("id").and_then(Value::as_str)?;
    let provider = m.get("providerID").and_then(Value::as_str)?;
    Some(format!("{provider}/{id}"))
}

/// The canonical approval/user-input request kind for an opencode permission `action` string.
/// Unlike codex's method-name funnel (an exact, versioned enum), opencode's `action` is an open
/// string with no published enum (`"type": "string"` in the OpenAPI schema) — this is therefore a
/// best-effort substring classifier, not a verified exact-match table; anything it can't place
/// lands honestly in `unknown` rather than guessing.
fn opencode_request_kind(action: &str) -> &'static str {
    let a = action.to_ascii_lowercase();
    if a.contains("bash") || a.contains("shell") || a.contains("exec") {
        "command_execution_approval"
    } else if a.contains("write") || a.contains("edit") || a.contains("patch") {
        "file_change_approval"
    } else {
        "unknown"
    }
}

/// Map a human decision to opencode's `PermissionV2Reply` enum (`once | always | reject`).
/// `once` (not `always`) is the honest choice for an approve: it grants exactly the decision the
/// human made for exactly this request, not a standing rule — the human's binary intent (VC-AC-7)
/// must not be silently broadened into a durable allow.
pub fn opencode_approval_reply(approved: bool) -> &'static str {
    if approved { "once" } else { "reject" }
}

/// Normalize one opencode `/api/event` envelope (`kind` = its `type` literal, `d` = its `data`
/// object — for `session.idle`, whose schema uniquely uses `properties` instead of `data`, the
/// caller passes that object in `d`'s place) into a canonical session-event body (unstamped — the
/// driver calls [`stamp`] before emitting). Returns `None` for opencode-internal noise (skill/
/// context injection, raw tool-input-delta JSON fragments, shell/compaction/revert bookkeeping,
/// catalog/integration/plugin/file-watcher chatter, …) we deliberately don't leak to the IDE —
/// same stance as codex's noise-drop in [`normalize_notification`].
pub fn normalize_opencode(kind: &str, d: &Value) -> Option<Value> {
    let with_ids = |k: &str, extra: Value| {
        let mut base = ev(k, oc_ids(d));
        if let (Some(b), Some(e)) = (base.as_object_mut(), extra.as_object()) {
            for (key, v) in e {
                b.insert(key.clone(), v.clone());
            }
        }
        base
    };
    let s = |k: &str| d.get(k).cloned().unwrap_or(Value::Null);
    Some(match kind {
        // ---- session lifecycle ----
        "session.created" => with_ids("session.configured", json!({ "session": s("info") })),
        "session.updated" => with_ids("session.state", json!({ "session": s("info") })),

        // ---- turn / step lifecycle ----
        "session.next.step.started" => {
            with_ids("turn.started", json!({ "state": "running", "agent": s("agent"), "model": s("model") }))
        }
        // The headline win, EMPIRICALLY derived (bindings::OPENCODE_EVENT_TYPES doc comment): a
        // step ending with anything other than `tool-calls` means no further step is coming for
        // this turn — the explicit done signal, no PTY quiescence guessing (§4a).
        "session.next.step.ended" => {
            let finish = d.get("finish").and_then(Value::as_str).unwrap_or("");
            if finish == "tool-calls" {
                with_ids("turn.step.ended", json!({ "finish": finish, "tokens": s("tokens"), "cost": s("cost") }))
            } else {
                with_ids(
                    "turn.completed",
                    json!({ "done": true, "status": finish, "tokens": s("tokens"), "cost": s("cost") }),
                )
            }
        }
        // A step-level failure is NOT necessarily turn-terminal (opencode can retry a step —
        // `session.next.retried` exists in its event set) — reported as a provider error, not
        // promoted to `turn.completed`. `session.error` below is the terminal error signal.
        "session.next.step.failed" => with_ids("runtime.error", json!({ "error": s("error") })),
        // A session-level fatal error IS terminal — no further steps follow.
        "session.error" => {
            with_ids("turn.completed", json!({ "done": true, "status": "error", "error": s("error") }))
        }
        // Declared in the schema (`SessionIdle`/`session.idle`) but never observed firing live in
        // this pass (bindings.rs doc comment) — mapped defensively as a second, coarser done
        // source. Harmless if redundant: the IDE treating `turn.completed` as idempotent.
        "session.idle" => with_ids("turn.completed", json!({ "done": true, "status": "idle" })),

        // ---- transcript: assistant text / reasoning ----
        "session.next.reasoning.delta" => with_ids("reasoning.delta", json!({ "delta": s("delta") })),
        "session.next.text.delta" => with_ids("content.delta", json!({ "delta": s("delta") })),
        "session.next.text.ended" => {
            with_ids("item.completed", json!({ "item_type": "agentMessage", "text": s("text") }))
        }

        // ---- transcript: tool calls ----
        "session.next.tool.called" => with_ids(
            "item.started",
            json!({ "item_type": "tool_call", "item": { "tool": s("tool"), "call_id": s("callID"), "input": s("input") } }),
        ),
        "session.next.tool.success" => with_ids(
            "item.completed",
            json!({
                "item_type": "tool_call", "ok": true,
                "item": { "call_id": s("callID"), "content": s("content"), "structured": s("structured"), "output_paths": s("outputPaths") },
            }),
        ),
        "session.next.tool.failed" => with_ids(
            "item.completed",
            json!({ "item_type": "tool_call", "ok": false, "item": { "call_id": s("callID"), "error": s("error") } }),
        ),

        // ---- model ----
        // Per-turn settings echo, proving a live `agent.model.change` *from the event stream*
        // (§5a), not just our own request — the opencode analogue of codex's `thread/settings/updated`.
        "session.next.model.switched" => {
            with_ids("session.settings", json!({ "model": s("model"), "model_id": model_ref_to_string(&s("model")) }))
        }

        // ---- approvals ----
        "permission.v2.asked" => with_ids(
            "request.opened",
            json!({
                "request_id": s("id"), "request_type": opencode_request_kind(s("action").as_str().unwrap_or("")),
                "action": s("action"), "resources": s("resources"), "source": s("source"),
            }),
        ),
        "permission.v2.replied" => {
            with_ids("request.resolved", json!({ "request_id": s("requestID"), "decision": s("reply") }))
        }

        // Everything else (prompt admission bookkeeping, skill/context injection, raw tool-input
        // JSON fragments, shell/compaction/revert/retry bookkeeping, catalog/integration/plugin/
        // file-watcher/pty chatter, …) is opencode-internal noise with no IDE contract — dropped.
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdk::bindings;

    /// Every notification we claim to map produces a canonical body, and every mapped body — once
    /// stamped — is `provider-asserted`, NEVER `confirmed`. This is the fabrication-oracle guard
    /// (§4b, cross-cutting risk 2): an SDK event may never masquerade as terminal/verified
    /// evidence. It sweeps the whole depended-notification set from `bindings`, so a new mapped
    /// method that forgot the honesty contract can't slip through.
    #[test]
    fn every_mapped_notification_is_provider_asserted_never_confirmed() {
        for &method in bindings::SERVER_NOTIFICATIONS {
            // A minimally-populated params object with the common correlation ids.
            let p = json!({
                "threadId": "T1", "turnId": "U1", "itemId": "I1",
                "status": "completed", "delta": "x", "diff": "d",
                "turn": { "status": "completed" },
                "item": { "type": "agentMessage", "text": "hi" },
                "threadSettings": { "model": "gpt-5.3-codex-spark", "effort": "low" },
                "fromModel": "a", "toModel": "b", "reason": "r",
                "error": "boom", "message": "warn", "tokenUsage": {},
                "plan": [], "changes": [], "thread": { "id": "T1" },
            });
            let body = normalize_notification(method, &p)
                .unwrap_or_else(|| panic!("no mapping for depended method {method}"));
            let stamped = stamp(body);
            assert_eq!(stamped["transport"], json!("sdk"), "{method}: transport");
            assert_eq!(
                stamped["evidence"],
                json!("provider-asserted"),
                "{method}: evidence must be provider-asserted"
            );
            assert_ne!(
                stamped["evidence"],
                json!("confirmed"),
                "{method}: an SDK event must NEVER claim confirmed evidence"
            );
        }
    }

    /// codex-internal noise (MCP startup, remote control, realtime, fs watch) is dropped, never
    /// leaked to the IDE as an untyped event.
    #[test]
    fn unknown_notifications_are_dropped() {
        for noise in [
            "mcpServer/startupStatus/updated",
            "remoteControl/status/changed",
            "thread/realtime/started",
            "fs/changed",
        ] {
            assert!(normalize_notification(noise, &json!({})).is_none(), "{noise} should drop");
        }
    }

    /// Approval requests normalize to `request.opened` carrying the reply token + canonical kind,
    /// and are provider-asserted once stamped.
    #[test]
    fn approval_request_normalizes_with_reply_token() {
        let body = normalize_request(
            "item/fileChange/requestApproval",
            "req-7",
            &json!({ "threadId": "T1", "turnId": "U1", "itemId": "I1", "reason": "write file" }),
        );
        let stamped = stamp(body);
        assert_eq!(stamped["type"], json!("request.opened"));
        assert_eq!(stamped["request_id"], json!("req-7"));
        assert_eq!(stamped["request_type"], json!("file_change_approval"));
        assert_eq!(stamped["evidence"], json!("provider-asserted"));
    }

    /// The human's binary intent maps to each codex mechanism's exact decision vocabulary.
    #[test]
    fn approval_reply_speaks_each_mechanism() {
        assert_eq!(
            approval_reply("item/fileChange/requestApproval", true)["decision"],
            json!("accept")
        );
        assert_eq!(
            approval_reply("item/commandExecution/requestApproval", false)["decision"],
            json!("decline")
        );
        assert_eq!(approval_reply("execCommandApproval", true)["decision"], json!("approved"));
        assert_eq!(approval_reply("applyPatchApproval", false)["decision"], json!("denied"));
    }

    // ---- opencode ----

    /// Every opencode event `type` this adapter claims to map (`bindings::OPENCODE_EVENT_TYPES`)
    /// produces a canonical body, and every mapped body is `provider-asserted`, NEVER `confirmed`
    /// — the same fabrication-oracle sweep as the codex test above, over the opencode event set.
    #[test]
    fn every_mapped_opencode_event_is_provider_asserted_never_confirmed() {
        for &kind in bindings::OPENCODE_EVENT_TYPES {
            let d = json!({
                "sessionID": "ses_1", "messageID": "msg_1", "assistantMessageID": "msg_2",
                "textID": "text-0", "reasoningID": "reasoning-0", "callID": "call_1",
                "finish": "stop", "tokens": {}, "cost": 0, "delta": "x", "text": "done",
                "tool": "write", "input": {}, "content": [], "structured": {}, "outputPaths": [],
                "error": { "type": "unknown", "message": "boom" },
                "model": { "id": "glm-5.2", "providerID": "zai-coding-plan" },
                "agent": "build", "info": { "id": "ses_1" },
                "id": "per_1", "action": "bash", "resources": ["x"], "source": {},
                "requestID": "per_1", "reply": "once",
            });
            let body = normalize_opencode(kind, &d)
                .unwrap_or_else(|| panic!("no mapping for depended opencode type {kind}"));
            let stamped = stamp(body);
            assert_eq!(stamped["transport"], json!("sdk"), "{kind}: transport");
            assert_eq!(
                stamped["evidence"],
                json!("provider-asserted"),
                "{kind}: evidence must be provider-asserted"
            );
            assert_ne!(
                stamped["evidence"],
                json!("confirmed"),
                "{kind}: an SDK event must NEVER claim confirmed evidence"
            );
        }
    }

    /// opencode-internal noise (prompt admission bookkeeping, tool-input-delta fragments, skill
    /// injection, catalog/plugin chatter, …) is dropped, never leaked to the IDE untyped.
    #[test]
    fn unknown_opencode_events_are_dropped() {
        for noise in [
            "session.next.prompted",
            "session.next.prompt.admitted",
            "session.next.context.updated",
            "session.next.tool.input.delta",
            "session.next.agent.switched",
            "message.part.delta",
            "catalog.updated",
        ] {
            assert!(normalize_opencode(noise, &json!({})).is_none(), "{noise} should drop");
        }
    }

    /// The empirically-derived done signal: a step ending with `finish:"tool-calls"` is an
    /// intermediate step (another step follows); anything else is the explicit turn-done signal.
    #[test]
    fn step_ended_finish_reason_gates_done_detection() {
        let intermediate = normalize_opencode(
            "session.next.step.ended",
            &json!({ "assistantMessageID": "m1", "finish": "tool-calls" }),
        )
        .unwrap();
        assert_eq!(intermediate["type"], json!("turn.step.ended"));
        assert!(intermediate.get("done").is_none());

        let done = normalize_opencode(
            "session.next.step.ended",
            &json!({ "assistantMessageID": "m1", "finish": "stop" }),
        )
        .unwrap();
        assert_eq!(done["type"], json!("turn.completed"));
        assert_eq!(done["done"], json!(true));
        assert_eq!(done["status"], json!("stop"));
    }

    /// A session-level fatal error is terminal (`turn.completed` with an error status); a
    /// step-level failure is not (opencode can retry a step) — reported as `runtime.error` only.
    #[test]
    fn session_error_is_terminal_step_failure_is_not() {
        let fatal = normalize_opencode("session.error", &json!({ "error": { "message": "boom" } })).unwrap();
        assert_eq!(fatal["type"], json!("turn.completed"));
        assert_eq!(fatal["done"], json!(true));
        assert_eq!(fatal["status"], json!("error"));

        let step_fail = normalize_opencode(
            "session.next.step.failed",
            &json!({ "assistantMessageID": "m1", "error": { "message": "retryable" } }),
        )
        .unwrap();
        assert_eq!(step_fail["type"], json!("runtime.error"));
        assert!(step_fail.get("done").is_none());
    }

    /// Permission requests normalize to `request.opened` with a best-effort canonical kind from
    /// the (unenumerated) `action` string; replies normalize to `request.resolved`.
    #[test]
    fn opencode_permission_normalizes_open_and_resolved() {
        let opened = normalize_opencode(
            "permission.v2.asked",
            &json!({ "id": "per_9", "sessionID": "ses_1", "action": "bash", "resources": ["ls"] }),
        )
        .unwrap();
        let stamped = stamp(opened);
        assert_eq!(stamped["type"], json!("request.opened"));
        assert_eq!(stamped["request_id"], json!("per_9"));
        assert_eq!(stamped["request_type"], json!("command_execution_approval"));
        assert_eq!(stamped["evidence"], json!("provider-asserted"));

        let resolved = normalize_opencode(
            "permission.v2.replied",
            &json!({ "sessionID": "ses_1", "requestID": "per_9", "reply": "once" }),
        )
        .unwrap();
        assert_eq!(resolved["type"], json!("request.resolved"));
        assert_eq!(resolved["request_id"], json!("per_9"));
    }

    #[test]
    fn opencode_request_kind_classifies_by_action_substring() {
        assert_eq!(opencode_request_kind("bash"), "command_execution_approval");
        assert_eq!(opencode_request_kind("shell.exec"), "command_execution_approval");
        assert_eq!(opencode_request_kind("write"), "file_change_approval");
        assert_eq!(opencode_request_kind("edit_file"), "file_change_approval");
        assert_eq!(opencode_request_kind("webfetch"), "unknown");
    }

    /// The human's binary intent maps to opencode's `PermissionV2Reply` enum; approve is `once`
    /// (this decision only), never `always` (a durable rule the human didn't ask for — VC-AC-7).
    #[test]
    fn opencode_approval_reply_is_once_or_reject() {
        assert_eq!(opencode_approval_reply(true), "once");
        assert_eq!(opencode_approval_reply(false), "reject");
    }

    #[test]
    fn model_ref_to_string_formats_provider_slash_id() {
        assert_eq!(
            model_ref_to_string(&json!({ "id": "glm-5.2", "providerID": "zai-coding-plan" })),
            Some("zai-coding-plan/glm-5.2".to_string())
        );
        assert_eq!(model_ref_to_string(&json!({ "id": "x" })), None);
    }
}
