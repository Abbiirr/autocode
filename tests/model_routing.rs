//! Regression tests for the ceiling-task model-routing gate (agent.rs, Fix 4,
//! `bench/NATIVE-FAILURE-ANALYSIS.md`), driven against a MOCK OpenAI-compatible gateway built
//! from `axum` (already a dependency — no new mocking crate, same pattern as
//! `tests/sdk_opencode.rs`). Each test exercises a real `Agent::run()` round trip so the fix is
//! proven end to end, not just at the pure-logic-function level (those live in `src/agent.rs`'s
//! own `#[cfg(test)]` module).

use std::sync::Arc;

use autocode::agent::{Agent, Profile};
use autocode::gateway::Gateway;
use auto_policy::ResolvedPolicy;
use serde_json::{Value, json};
use tokio::sync::Mutex;

// ---------------------------------------------------------------------------------------------
// Mock gateway: the one `/v1/chat/completions` route `Gateway::chat` calls. `fail_models` names
// which `model` field values should always get a hard 400 (simulating the routed model being
// unreachable); anything else gets a canned successful completion.
// ---------------------------------------------------------------------------------------------

#[derive(Default)]
struct GwInner {
    seen_models: Mutex<Vec<String>>,
    fail_models: Vec<String>,
}

#[derive(Clone)]
struct GwState(Arc<GwInner>);

async fn chat_completions(
    axum::extract::State(st): axum::extract::State<GwState>,
    axum::Json(body): axum::Json<Value>,
) -> axum::response::Response {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    let model = body.get("model").and_then(Value::as_str).unwrap_or("").to_string();
    st.0.seen_models.lock().await.push(model.clone());
    if st.0.fail_models.iter().any(|m| m == &model) {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({ "error": { "message": "mock: forced failure for this model" } })),
        )
            .into_response();
    }
    (
        StatusCode::OK,
        axum::Json(json!({
            "choices": [{ "message": { "content": "done" }, "finish_reason": "stop" }],
            "usage": { "prompt_tokens": 1, "completion_tokens": 1 },
        })),
    )
        .into_response()
}

/// Bind an ephemeral loopback port, serve the mock gateway in the background, return
/// (shared state, base URL).
async fn start_mock_gateway(fail_models: Vec<String>) -> (GwState, String) {
    let state = GwState(Arc::new(GwInner {
        seen_models: Mutex::new(Vec::new()),
        fail_models,
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let router = axum::Router::new()
        .route("/v1/chat/completions", axum::routing::post(chat_completions))
        .with_state(state.clone());
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (state, format!("http://127.0.0.1:{port}"))
}

/// A minimal, real (non-mock) Agent wired to the mock gateway above. `Profile::Bash` is used
/// throughout so the apply-before-answer gate never engages — these tests are about model
/// routing/budget accounting, not the PEV discipline.
fn build_agent(base_url: &str, base_model: &str, workspace: &std::path::Path, max_rounds: u32) -> Agent {
    let store = auto_session::SessionStore::new(workspace.join(".auto/sessions")).unwrap();
    let session = autocode::new_session(&store).unwrap();
    let gateway = Gateway::new(base_url, "test-key");
    Agent::build(
        Profile::Bash,
        base_model,
        workspace,
        gateway,
        session,
        ResolvedPolicy::workspace_write(workspace),
        autocode::sandbox(),
        max_rounds,
    )
}

/// HIGH-1 regression (agent.rs round loop / fallback): with `max_rounds == 1`, a gateway failure
/// on the routed model must retry the SAME round rather than consuming the only one — the base
/// model has to actually get called within that budget, never silently finish with
/// `error: None` and no model having ever answered.
#[tokio::test]
async fn ceiling_fallback_retries_same_round_with_max_rounds_one() {
    let dir = tempfile::tempdir().unwrap();
    let (state, base_url) = start_mock_gateway(vec!["route-big-mock".into()]).await;
    let mut agent = build_agent(&base_url, "base-small-mock", dir.path(), 1);
    agent.set_model_routing(true);
    agent.set_route_model("route-big-mock");

    let report = agent
        .run("refactor the module across a.rs, b.rs and c.rs")
        .await;

    let seen = state.0.seen_models.lock().await.clone();
    assert_eq!(
        seen,
        vec!["route-big-mock", "base-small-mock"],
        "the routed model's failure must not skip the base-model retry: {seen:?}"
    );
    assert!(report.error.is_none(), "base-model retry should have succeeded: {:?}", report.error);
    assert!(report.finished, "the base-model call actually ran and finished the turn");
    assert_eq!(
        report.model, "base-small-mock",
        "the report reflects the model that actually answered"
    );
}

/// HIGH-2 regression (agent.rs `run()`): after a successful ceiling run, `model` must not stay
/// pinned to `route_model` — a reused `Agent` running a later, ordinary (non-ceiling) task has to
/// go back to the base model, not silently keep using the bigger one.
#[tokio::test]
async fn model_resets_to_base_after_a_ceiling_run() {
    let dir = tempfile::tempdir().unwrap();
    // Nothing fails in this test — it is purely about which model each of two runs is billed to.
    let (state, base_url) = start_mock_gateway(vec![]).await;
    let mut agent = build_agent(&base_url, "base-small-mock", dir.path(), 5);
    agent.set_model_routing(true);
    agent.set_route_model("route-big-mock");

    let first = agent.run("refactor the module across a.rs, b.rs and c.rs").await;
    let second = agent.run("fix the off-by-one in src/pagination.rs").await;

    assert_eq!(first.model, "route-big-mock", "the ceiling task routed to the big model");
    assert_eq!(
        second.model, "base-small-mock",
        "the very next, ordinary task must run on the base model again, not stay on the big one"
    );
    let seen = state.0.seen_models.lock().await.clone();
    assert_eq!(seen, vec!["route-big-mock", "base-small-mock"]);
}

/// HIGH-3 regression (agent.rs `run()`): the one-shot routed-model fallback must reset per
/// top-level run, not live for the whole `Agent`'s lifetime — a second ceiling run, after a
/// fallback already fired once, must still be able to fall back again if its own routed-model
/// call fails.
#[tokio::test]
async fn fallback_fires_again_on_a_second_ceiling_run() {
    let dir = tempfile::tempdir().unwrap();
    // The routed model always fails; the base model always succeeds — for BOTH runs.
    let (state, base_url) = start_mock_gateway(vec!["route-big-mock".into()]).await;
    let mut agent = build_agent(&base_url, "base-small-mock", dir.path(), 1);
    agent.set_model_routing(true);
    agent.set_route_model("route-big-mock");

    let first = agent.run("refactor the module across a.rs, b.rs and c.rs").await;
    let second = agent.run("migrate the pipeline across x.rs, y.rs and z.rs").await;

    assert!(first.error.is_none() && first.finished, "first run's fallback should succeed");
    assert!(
        second.error.is_none() && second.finished,
        "second run's fallback must fire again (not permanently spent by the first run): {:?}",
        second.error
    );
    let seen = state.0.seen_models.lock().await.clone();
    assert_eq!(
        seen,
        vec!["route-big-mock", "base-small-mock", "route-big-mock", "base-small-mock"],
        "each run independently tries the routed model, fails, then falls back: {seen:?}"
    );
}
