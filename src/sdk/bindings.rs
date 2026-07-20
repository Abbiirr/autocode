//! Version pin + protocol snapshot for the codex `app-server` (SDK-INTEGRATION-PLAN §0.4, §7 S1
//! risks). codex's protocol is `[experimental]` and already `v1/v2`-versioned — drift is real and
//! observed live — so we pin the tested binary exactly and snapshot the *surface autocode actually
//! consumes* (not the full 200-message schema). The drift guard (tests/sdk_codex.rs) regenerates
//! `codex app-server generate-json-schema` from the installed binary and asserts every method below
//! is still present with the same spelling; a codex bump that moves any of them fails the test
//! loudly, making a re-baseline a deliberate, dated act rather than a silent break.
//!
//! This is the "smallest honest form" of the plan's codegen-driven bindings: the pinned method
//! sets ARE the checked-in schema snapshot; the live diff is the regeneration check.

/// The codex-cli version this adapter was written and tested against (SDK-INTEGRATION-PLAN §0.4).
pub const CODEX_CLI_VERSION: &str = "0.144.6";

/// Client→server request methods autocode sends (must exist in the live `ClientRequest` enum).
pub const CLIENT_REQUESTS: &[&str] = &[
    "initialize",
    "thread/start",
    "turn/start",
    "turn/interrupt",
    "model/list",
];

/// The single client→server notification autocode sends (in the live `ClientNotification` enum).
pub const CLIENT_NOTIFICATIONS: &[&str] = &["initialized"];

/// Server→client notifications the normalizer maps (must exist in the live `ServerNotification`
/// enum). Notifications outside this set are dropped, so drift there is non-fatal — but these we
/// depend on for lifecycle, done-detection, transcript, and the model-change echo.
pub const SERVER_NOTIFICATIONS: &[&str] = &[
    "thread/started",
    "thread/status/changed",
    "thread/tokenUsage/updated",
    "thread/settings/updated",
    "thread/compacted",
    "turn/started",
    "turn/completed",
    "turn/diff/updated",
    "turn/plan/updated",
    "item/started",
    "item/completed",
    "item/agentMessage/delta",
    "item/reasoning/textDelta",
    "item/reasoning/summaryTextDelta",
    "item/commandExecution/outputDelta",
    "item/fileChange/patchUpdated",
    "model/rerouted",
    "error",
    "warning",
];

/// Server→client requests (approvals / user-input) the normalizer maps to `request.opened` and
/// answers via `agent.approval` (must exist in the live `ServerRequest` enum).
pub const SERVER_REQUESTS: &[&str] = &[
    "item/commandExecution/requestApproval",
    "item/fileChange/requestApproval",
    "item/permissions/requestApproval",
    "item/tool/requestUserInput",
    "execCommandApproval",
    "applyPatchApproval",
];

/// Parse the `method` enum values out of a codex `generate-json-schema` request/notification
/// schema file (a top-level `oneOf` of objects, each with a single-value `method.enum`). Used by
/// the drift guard to compare live output against the pinned sets above.
pub fn methods_in_schema(schema: &serde_json::Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(variants) = schema.get("oneOf").and_then(|v| v.as_array()) {
        for v in variants {
            if let Some(en) = v
                .get("properties")
                .and_then(|p| p.get("method"))
                .and_then(|m| m.get("enum"))
                .and_then(|e| e.as_array())
            {
                for m in en {
                    if let Some(s) = m.as_str() {
                        out.push(s.to_string());
                    }
                }
            }
        }
    }
    out
}

// ============================================================================================
// opencode `serve` (SDK-INTEGRATION-PLAN §2b/§7 S2). opencode's protocol is a stable OpenAPI 3.1
// document served live at `/doc` (no separate schema-gen subcommand like codex's) — lower
// protocol-drift risk than codex, but pinned anyway. The pinned sets below are, like codex's, the
// "surface autocode actually consumes" (not the full ~100-route/~90-event-type document); the
// drift guard (tests/sdk_opencode.rs) fetches `/doc` from the INSTALLED, version-matched binary
// and asserts every path and event `type` literal below is still present.
// ============================================================================================

/// The opencode version this adapter was written and verified against (SDK-INTEGRATION-PLAN §0.4).
pub const OPENCODE_VERSION: &str = "1.17.18";

/// REST endpoint paths autocode calls, spelled exactly as their OpenAPI `paths` keys (including
/// `{param}` placeholders) so the drift guard can do a direct key lookup against a live `/doc`.
pub const OPENCODE_ENDPOINTS: &[&str] = &[
    "/api/health",
    "/api/session",
    "/api/session/{sessionID}",
    "/api/session/{sessionID}/prompt",
    "/api/session/{sessionID}/model",
    "/api/session/{sessionID}/interrupt",
    "/api/session/{sessionID}/permission/{requestID}/reply",
    "/api/event",
    "/api/model",
];

/// `V2Event.type` literals the normalizer maps (`provider_event::normalize_opencode`). Verified
/// live against 1.17.18 (SDK-INTEGRATION-PLAN §2b live-observation pass) with ONE exception:
/// `session.idle` is declared in the OpenAPI schema and mapped defensively (a second, coarser
/// done-signal), but was never actually observed firing over ~90s of live `/api/event` capture
/// across two prompts in this pass — the empirically verified done-signal is
/// `session.next.step.ended` with `finish != "tool-calls"` (see `opencode_server` module docs).
pub const OPENCODE_EVENT_TYPES: &[&str] = &[
    "session.created",
    "session.updated",
    "session.next.step.started",
    "session.next.step.ended",
    "session.next.step.failed",
    "session.next.reasoning.delta",
    "session.next.text.delta",
    "session.next.text.ended",
    "session.next.tool.called",
    "session.next.tool.success",
    "session.next.tool.failed",
    "session.next.model.switched",
    "session.error",
    "permission.v2.asked",
    "permission.v2.replied",
    "session.idle",
];

/// Pull the `type.enum[0]` literal out of one component schema object (the shape every opencode
/// `V2Event`/`SessionDurableEvent` variant schema uses: `{properties:{type:{enum:["x.y.z"]}}}`).
fn event_type_literal(schema: &serde_json::Value) -> Option<String> {
    schema
        .get("properties")?
        .get("type")?
        .get("enum")?
        .as_array()?
        .first()?
        .as_str()
        .map(str::to_string)
}

/// Resolve every `V2Event` variant (`anyOf` of `$ref`s) in a live `/doc` OpenAPI document to its
/// declared `type` literal. Used by the drift guard to confirm the event-type strings this
/// adapter depends on are still spelled the way `OPENCODE_EVENT_TYPES` pins them.
pub fn opencode_event_types_in_doc(doc: &serde_json::Value) -> Vec<String> {
    let schemas = doc.pointer("/components/schemas");
    let Some(variants) = doc
        .pointer("/components/schemas/V2Event/anyOf")
        .and_then(|v| v.as_array())
    else {
        return Vec::new();
    };
    let Some(schemas) = schemas else { return Vec::new() };
    variants
        .iter()
        .filter_map(|v| v.get("$ref").and_then(|r| r.as_str()))
        .filter_map(|r| r.strip_prefix("#/components/schemas/"))
        .filter_map(|name| schemas.get(name))
        .filter_map(event_type_literal)
        .collect()
}

/// True iff every path in `OPENCODE_ENDPOINTS` is a key of `doc.paths`.
pub fn opencode_endpoints_present(doc: &serde_json::Value) -> Vec<&'static str> {
    let paths = doc.pointer("/paths").and_then(|v| v.as_object());
    OPENCODE_ENDPOINTS
        .iter()
        .filter(|&&p| !paths.map(|m| m.contains_key(p)).unwrap_or(false))
        .copied()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn methods_in_schema_parses_oneof_enum() {
        // The shape codex's generate-json-schema emits for ClientRequest et al.
        let schema = json!({
            "oneOf": [
                { "properties": { "method": { "enum": ["initialize"] } } },
                { "properties": { "method": { "enum": ["turn/start"] } } },
                { "properties": { "notMethod": { "enum": ["ignored"] } } },
            ]
        });
        assert_eq!(methods_in_schema(&schema), vec!["initialize", "turn/start"]);
    }

    #[test]
    fn version_is_pinned() {
        assert_eq!(CODEX_CLI_VERSION, "0.144.6");
        assert!(CLIENT_REQUESTS.contains(&"turn/start"));
        assert!(SERVER_NOTIFICATIONS.contains(&"turn/completed"));
    }

    #[test]
    fn opencode_version_is_pinned() {
        assert_eq!(OPENCODE_VERSION, "1.17.18");
        assert!(OPENCODE_ENDPOINTS.contains(&"/api/session/{sessionID}/prompt"));
        assert!(OPENCODE_EVENT_TYPES.contains(&"session.next.step.ended"));
    }

    #[test]
    fn opencode_endpoints_present_finds_gaps() {
        let doc = json!({ "paths": { "/api/session": {}, "/api/event": {} } });
        let missing = opencode_endpoints_present(&doc);
        assert!(missing.contains(&"/api/model"));
        assert!(!missing.contains(&"/api/session"));
        assert!(!missing.contains(&"/api/event"));
    }

    #[test]
    fn opencode_event_types_in_doc_resolves_anyof_refs() {
        let doc = json!({
            "components": {
                "schemas": {
                    "V2Event": { "anyOf": [
                        { "$ref": "#/components/schemas/SessionError" },
                        { "$ref": "#/components/schemas/SessionIdle" },
                    ] },
                    "SessionError": { "properties": { "type": { "enum": ["session.error"] } } },
                    "SessionIdle": { "properties": { "type": { "enum": ["session.idle"] } } },
                }
            }
        });
        let types = opencode_event_types_in_doc(&doc);
        assert_eq!(types, vec!["session.error", "session.idle"]);
    }
}
