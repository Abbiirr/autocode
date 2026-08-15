//! Regression coverage for non-edit completion, bounded tool synthesis, and honest round caps.

use std::sync::Arc;

use auto_policy::ResolvedPolicy;
use autocode::agent::{Agent, Profile};
use autocode::gateway::Gateway;
use serde_json::{Value, json};
use tokio::sync::Mutex;

#[derive(Clone, Copy)]
enum Behavior {
    AnswerImmediately,
    RepeatThenAnswer,
    AlternateThenAnswer,
    RepeatForever,
}

#[derive(Clone)]
struct State {
    behavior: Behavior,
    requests: Arc<Mutex<Vec<Value>>>,
}

async fn completions(
    axum::extract::State(state): axum::extract::State<State>,
    axum::Json(body): axum::Json<Value>,
) -> axum::Json<Value> {
    let mut requests = state.requests.lock().await;
    requests.push(body.clone());
    let tools_enabled = body
        .get("tools")
        .and_then(Value::as_array)
        .is_some_and(|tools| !tools.is_empty());
    let answer = matches!(state.behavior, Behavior::AnswerImmediately)
        || matches!(
            state.behavior,
            Behavior::RepeatThenAnswer | Behavior::AlternateThenAnswer
        ) && !tools_enabled;
    let request_number = requests.len();
    drop(requests);

    if answer {
        return axum::Json(json!({
            "choices": [{
                "message": { "content": "Authentication - https://playwright.dev/docs/auth" },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 6 }
        }));
    }

    let tool_name =
        if matches!(state.behavior, Behavior::AlternateThenAnswer) && request_number % 2 == 0 {
            "get_tree"
        } else {
            "list_files"
        };
    axum::Json(json!({
        "choices": [{
            "message": {
                "content": null,
                "tool_calls": [{
                    "id": "repeat-list",
                    "type": "function",
                    "function": { "name": tool_name, "arguments": "{}" }
                }]
            },
            "finish_reason": "tool_calls"
        }],
        "usage": { "prompt_tokens": 10, "completion_tokens": 4 }
    }))
}

async fn harness(behavior: Behavior, rounds: u32) -> (Agent, State, tempfile::TempDir) {
    let state = State {
        behavior,
        requests: Arc::new(Mutex::new(Vec::new())),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = axum::Router::new()
        .route("/v1/chat/completions", axum::routing::post(completions))
        .with_state(state.clone());
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("context-marker.rs"), "fn marker() {}\n").unwrap();
    let store = auto_session::SessionStore::new(dir.path().join(".auto/sessions")).unwrap();
    let session = autocode::new_session(&store).unwrap();
    let agent = Agent::build(
        Profile::Autocode,
        "mock",
        dir.path(),
        Gateway::new(base, "test"),
        session,
        ResolvedPolicy::workspace_write(dir.path()),
        autocode::sandbox(),
        rounds,
    );
    (agent, state, dir)
}

#[tokio::test]
async fn repeated_tool_loop_gets_a_tool_free_synthesis_round() {
    let (mut agent, state, _dir) = harness(Behavior::RepeatThenAnswer, 6).await;
    let report = agent
        .run("search Google for playwright login and return the first title and URL")
        .await;

    assert!(report.finished, "report should finish: {:?}", report.error);
    assert!(
        report.error.is_none(),
        "successful synthesis is not an error"
    );
    assert_eq!(
        report.final_text,
        "Authentication - https://playwright.dev/docs/auth"
    );
    let requests = state.requests.lock().await;
    assert_eq!(
        requests.len(),
        4,
        "three repeats then one synthesis request"
    );
    assert!(
        requests.last().unwrap().get("tools").is_none(),
        "the synthesis request must not advertise tools"
    );
}

#[tokio::test]
async fn final_configured_round_is_reserved_for_synthesis() {
    let (mut agent, state, _dir) = harness(Behavior::RepeatThenAnswer, 2).await;
    let report = agent
        .run("search Google for playwright login and return the first title and URL")
        .await;

    assert!(report.finished, "report should finish: {:?}", report.error);
    let requests = state.requests.lock().await;
    assert_eq!(
        requests.len(),
        2,
        "one tool round then the reserved synthesis round"
    );
    assert!(requests.last().unwrap().get("tools").is_none());
}

#[tokio::test]
async fn repository_map_is_reattached_after_history_exists() {
    let (mut agent, state, _dir) = harness(Behavior::AnswerImmediately, 2).await;
    agent.push_history("hello", "hello back");
    let report = agent.run("explain the repository").await;
    assert!(report.finished, "report should finish: {:?}", report.error);

    let requests = state.requests.lock().await;
    let messages = requests[0]["messages"].as_array().unwrap();
    let current = messages.last().unwrap()["content"].as_str().unwrap();
    assert!(current.contains("context-marker.rs"));
    assert!(current.contains("# Task\nexplain the repository"));
    assert_eq!(messages[1]["content"], "hello", "stored history stays raw");
}

#[tokio::test]
async fn exhausting_rounds_is_an_explicit_failure_not_blank_success() {
    let (mut agent, _state, _dir) = harness(Behavior::RepeatForever, 2).await;
    let report = agent
        .run("inspect the repository and report what you find")
        .await;

    assert!(!report.finished);
    assert!(report.final_text.is_empty());
    assert_eq!(
        report.error.as_deref(),
        Some("round limit exceeded after 2 model rounds without a final answer")
    );
}

#[tokio::test]
async fn alternating_tool_churn_gets_a_bounded_synthesis_round() {
    let (mut agent, state, _dir) = harness(Behavior::AlternateThenAnswer, 12).await;
    let report = agent
        .run("search Google for playwright login and return the first title and URL")
        .await;

    assert!(report.finished, "report should finish: {:?}", report.error);
    assert_eq!(
        report.final_text,
        "Authentication - https://playwright.dev/docs/auth"
    );
    let requests = state.requests.lock().await;
    assert_eq!(
        requests.len(),
        9,
        "eight tool rounds then one synthesis request"
    );
    assert!(requests.last().unwrap().get("tools").is_none());
}
