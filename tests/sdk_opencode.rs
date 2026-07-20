//! S2 — opencode `serve` SDK adapter, driven against a MOCK REST+SSE server built from `axum`
//! (already a dependency — no new mocking crate). Covers session create, prompt/turn-lifecycle
//! with the empirically-derived done signal, live model switch, permission-request mapping +
//! reply, and — on every emitted frame — the `transport:"sdk"` / `evidence:"provider-asserted"`
//! provenance the fabrication invariant requires (§4b). A final version-drift guard (opencode-
//! gated, skips if absent/mismatched) fetches `/doc` from the real, pinned-version binary and
//! asserts the consumed endpoint/event surface is still present.

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use autocode::sdk::bindings;
use autocode::sdk::opencode_server::OpencodeDriver;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use tokio::sync::{Mutex, Notify, mpsc};

// ---------------------------------------------------------------------------------------------
// Mock opencode server: the handful of `/api/*` routes the driver actually calls.
// ---------------------------------------------------------------------------------------------

#[derive(Default)]
struct MockInner {
    prompts: Mutex<Vec<Value>>,
    model_switches: Mutex<Vec<Value>>,
    permission_replies: Mutex<Vec<(String, Value)>>,
    sse_tx: Mutex<Option<mpsc::UnboundedSender<String>>>,
    sse_ready: Notify,
}

#[derive(Clone, Default)]
struct MockState(Arc<MockInner>);

async fn health() -> Json<Value> {
    Json(json!({ "healthy": true }))
}

async fn create_session(State(_st): State<MockState>, Json(body): Json<Value>) -> Json<Value> {
    let model = body.get("model").cloned().unwrap_or(json!({ "id": "coding", "providerID": "litellm-local" }));
    Json(json!({
        "data": {
            "id": "ses_mock1", "projectID": "p1", "cost": 0,
            "tokens": { "input": 0, "output": 0, "reasoning": 0, "cache": { "read": 0, "write": 0 } },
            "time": { "created": 0, "updated": 0 }, "title": "", "location": body.get("location"),
            "model": model,
        }
    }))
}

async fn prompt(
    State(st): State<MockState>,
    Path(sid): Path<String>,
    Json(body): Json<Value>,
) -> Json<Value> {
    st.0.prompts.lock().await.push(body.clone());
    Json(json!({
        "data": {
            "admittedSeq": 1, "id": "msg_mock1", "sessionID": sid,
            "prompt": body.get("prompt"), "delivery": "steer", "timeCreated": 0,
        }
    }))
}

async fn switch_model(
    State(st): State<MockState>,
    Path(_sid): Path<String>,
    Json(body): Json<Value>,
) -> StatusCode {
    st.0.model_switches.lock().await.push(body);
    StatusCode::NO_CONTENT
}

async fn interrupt(State(_st): State<MockState>, Path(_sid): Path<String>) -> StatusCode {
    StatusCode::NO_CONTENT
}

async fn permission_reply(
    State(st): State<MockState>,
    Path((_sid, rid)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> StatusCode {
    let reply = body.get("reply").cloned().unwrap_or(Value::Null);
    st.0.permission_replies.lock().await.push((rid, reply));
    StatusCode::NO_CONTENT
}

/// `GET /api/event`: registers an mpsc sender the test pushes raw `data: {...}\n\n` frames into,
/// streamed straight through as the SSE response body.
async fn events(State(st): State<MockState>) -> Response {
    let (tx, rx) = mpsc::unbounded_channel::<String>();
    *st.0.sse_tx.lock().await = Some(tx);
    st.0.sse_ready.notify_one();
    let stream = futures::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|s| (Ok::<String, std::convert::Infallible>(s), rx))
    });
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .body(Body::from_stream(stream))
        .unwrap()
}

fn mock_router(state: MockState) -> Router {
    Router::new()
        .route("/api/health", get(health))
        .route("/api/session", post(create_session))
        .route("/api/session/{sessionID}/prompt", post(prompt))
        .route("/api/session/{sessionID}/model", post(switch_model))
        .route("/api/session/{sessionID}/interrupt", post(interrupt))
        .route("/api/session/{sessionID}/permission/{requestID}/reply", post(permission_reply))
        .route("/api/event", get(events))
        .with_state(state)
}

/// Bind an ephemeral loopback port, serve the mock router in the background, return its base URL.
async fn start_mock() -> (MockState, String) {
    let state = MockState::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let router = mock_router(state.clone());
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (state, format!("http://127.0.0.1:{port}"))
}

/// Push one SSE event through the mock's currently-connected `/api/event` stream (panics if no
/// client has connected yet — tests await `sse_ready` first).
async fn push_event(state: &MockState, kind: &str, data: Value) {
    let frame = json!({ "id": "evt_1", "type": kind, "data": data });
    let tx = state.0.sse_tx.lock().await.clone().expect("no SSE client connected");
    tx.send(format!("data: {}\n\n", frame)).unwrap();
}

async fn next_event(rx: &mut mpsc::UnboundedReceiver<String>) -> Value {
    loop {
        let s = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("event timeout")
            .expect("ide channel closed");
        let v: Value = serde_json::from_str(&s).unwrap();
        if v.get("method").and_then(Value::as_str) == Some("on_agent_event") {
            return v["params"]["event"].clone();
        }
    }
}

// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn create_session_sends_location_and_model() {
    let (state, base_url) = start_mock().await;
    let (ide_tx, _ide_rx) = mpsc::unbounded_channel::<String>();
    let driver = OpencodeDriver::attach("S-sdk-1".into(), base_url, ide_tx).await.expect("attach");
    state.0.sse_ready.notified().await;

    let created = driver
        .create_session("/tmp/scratch".into(), Some(("opencode".into(), "deepseek-v4-flash-free".into())))
        .await
        .expect("create_session");
    assert_eq!(created["data"]["id"], json!("ses_mock1"));
    assert_eq!(created["data"]["model"]["providerID"], json!("opencode"));
    assert_eq!(created["data"]["model"]["id"], json!("deepseek-v4-flash-free"));
}

#[tokio::test]
async fn turn_lifecycle_streams_events_and_detects_done_via_finish_reason() {
    let (state, base_url) = start_mock().await;
    let (ide_tx, mut ide_rx) = mpsc::unbounded_channel::<String>();
    let driver = OpencodeDriver::attach("S-sdk-1".into(), base_url, ide_tx).await.expect("attach");
    state.0.sse_ready.notified().await;
    driver.create_session("/tmp/scratch".into(), None).await.expect("create_session");

    let turn = driver.send_turn("create DONE.txt").await.expect("send_turn");
    assert_eq!(turn["sessionID"], json!("ses_mock1"));
    assert_eq!(turn["id"], json!("msg_mock1"));
    assert_eq!(state.0.prompts.lock().await[0]["prompt"]["text"], json!("create DONE.txt"));

    // Replay the EXACT event sequence observed live against opencode 1.17.18 (module docs of
    // `opencode_server`): step started -> text delta -> a step.ended whose `finish` is NOT
    // "tool-calls" -> the explicit done signal.
    push_event(
        &state, "session.next.step.started",
        json!({ "sessionID": "ses_mock1", "assistantMessageID": "m1", "agent": "build", "model": { "id": "deepseek-v4-flash-free", "providerID": "opencode" } }),
    ).await;
    push_event(
        &state, "session.next.text.delta",
        json!({ "sessionID": "ses_mock1", "assistantMessageID": "m1", "textID": "t0", "delta": "ok" }),
    ).await;
    push_event(
        &state, "session.next.step.ended",
        json!({ "sessionID": "ses_mock1", "assistantMessageID": "m1", "finish": "stop", "tokens": {}, "cost": 0 }),
    ).await;

    let e1 = next_event(&mut ide_rx).await;
    assert_eq!(e1["type"], json!("turn.started"));
    let e2 = next_event(&mut ide_rx).await;
    assert_eq!(e2["type"], json!("content.delta"));
    assert_eq!(e2["delta"], json!("ok"));
    let e3 = next_event(&mut ide_rx).await;
    assert_eq!(e3["type"], json!("turn.completed"), "explicit done signal (finish != tool-calls)");
    assert_eq!(e3["done"], json!(true));
    assert_eq!(e3["status"], json!("stop"));

    for e in [&e1, &e2, &e3] {
        assert_eq!(e["transport"], json!("sdk"));
        assert_eq!(e["evidence"], json!("provider-asserted"));
        assert_ne!(e["evidence"], json!("confirmed"));
    }
}

#[tokio::test]
async fn intermediate_step_ended_with_tool_calls_is_not_done() {
    let (state, base_url) = start_mock().await;
    let (ide_tx, mut ide_rx) = mpsc::unbounded_channel::<String>();
    let driver = OpencodeDriver::attach("S-sdk-1".into(), base_url, ide_tx).await.expect("attach");
    state.0.sse_ready.notified().await;
    driver.create_session("/tmp/scratch".into(), None).await.expect("create_session");
    driver.send_turn("do a thing").await.expect("send_turn");

    push_event(
        &state, "session.next.step.ended",
        json!({ "sessionID": "ses_mock1", "assistantMessageID": "m1", "finish": "tool-calls", "tokens": {}, "cost": 0 }),
    ).await;
    let e1 = next_event(&mut ide_rx).await;
    assert_eq!(e1["type"], json!("turn.step.ended"), "tool-calls finish is NOT the done signal");
    assert!(e1.get("done").is_none());
}

#[tokio::test]
async fn model_switch_is_live_and_recorded_by_the_server() {
    let (state, base_url) = start_mock().await;
    let (ide_tx, _ide_rx) = mpsc::unbounded_channel::<String>();
    let driver = OpencodeDriver::attach("S-sdk-1".into(), base_url, ide_tx).await.expect("attach");
    state.0.sse_ready.notified().await;
    driver
        .create_session("/tmp/scratch".into(), Some(("opencode".into(), "deepseek-v4-flash-free".into())))
        .await
        .expect("create_session");

    let (previous, model) = driver
        .set_model("zai-coding-plan/glm-5.2".into(), None)
        .await
        .expect("set_model");
    assert_eq!(previous, Some("opencode/deepseek-v4-flash-free".to_string()));
    assert_eq!(model, "zai-coding-plan/glm-5.2");

    let switches = state.0.model_switches.lock().await;
    assert_eq!(switches[0]["model"]["providerID"], json!("zai-coding-plan"));
    assert_eq!(switches[0]["model"]["id"], json!("glm-5.2"), "the LIVE POST /model the TUI path never had");
}

#[tokio::test]
async fn model_switch_event_confirms_from_the_stream_too() {
    let (state, base_url) = start_mock().await;
    let (ide_tx, mut ide_rx) = mpsc::unbounded_channel::<String>();
    let driver = OpencodeDriver::attach("S-sdk-1".into(), base_url, ide_tx).await.expect("attach");
    state.0.sse_ready.notified().await;
    driver.create_session("/tmp/scratch".into(), None).await.expect("create_session");

    push_event(
        &state, "session.next.model.switched",
        json!({ "sessionID": "ses_mock1", "messageID": "msg_1", "model": { "id": "glm-5.2", "providerID": "zai-coding-plan" } }),
    ).await;
    let ev = next_event(&mut ide_rx).await;
    assert_eq!(ev["type"], json!("session.settings"));
    assert_eq!(ev["model_id"], json!("zai-coding-plan/glm-5.2"));
    assert_eq!(ev["evidence"], json!("provider-asserted"));
}

#[tokio::test]
async fn approval_request_maps_and_reply_reaches_opencode() {
    let (state, base_url) = start_mock().await;
    let (ide_tx, mut ide_rx) = mpsc::unbounded_channel::<String>();
    let driver = OpencodeDriver::attach("S-sdk-1".into(), base_url, ide_tx).await.expect("attach");
    state.0.sse_ready.notified().await;
    driver.create_session("/tmp/scratch".into(), None).await.expect("create_session");

    // opencode asks us to approve a shell command (a `permission.v2.asked` ambient SSE event).
    push_event(
        &state, "permission.v2.asked",
        json!({ "id": "per_9", "sessionID": "ses_mock1", "action": "bash", "resources": ["rm -rf /tmp/x"] }),
    ).await;

    let opened = next_event(&mut ide_rx).await;
    assert_eq!(opened["type"], json!("request.opened"));
    assert_eq!(opened["request_type"], json!("command_execution_approval"));
    assert_eq!(opened["evidence"], json!("provider-asserted"));
    let request_id = opened["request_id"].as_str().unwrap().to_string();
    assert_eq!(request_id, "per_9");

    // Human approves -> the driver POSTs the reply to the exact permission id.
    driver.reply_approval(&request_id, true).await.expect("reply");
    let replies = state.0.permission_replies.lock().await;
    assert_eq!(replies[0].0, "per_9");
    assert_eq!(replies[0].1, json!("once"), "approve maps to a one-shot reply, never a durable `always`");
}

#[tokio::test]
async fn session_error_is_a_terminal_done_signal_too() {
    let (state, base_url) = start_mock().await;
    let (ide_tx, mut ide_rx) = mpsc::unbounded_channel::<String>();
    let driver = OpencodeDriver::attach("S-sdk-1".into(), base_url, ide_tx).await.expect("attach");
    state.0.sse_ready.notified().await;
    driver.create_session("/tmp/scratch".into(), None).await.expect("create_session");
    driver.send_turn("go").await.expect("send_turn");

    push_event(
        &state, "session.error",
        json!({ "sessionID": "ses_mock1", "error": { "type": "unknown", "message": "provider down" } }),
    ).await;
    let ev = next_event(&mut ide_rx).await;
    assert_eq!(ev["type"], json!("turn.completed"));
    assert_eq!(ev["done"], json!(true));
    assert_eq!(ev["status"], json!("error"));
}

/// Events for a DIFFERENT opencode session id (as could arrive if another local session happened
/// to share this ambient `/api/event` stream) must never leak into this driver's on_agent_event
/// output — the per-session filter in `opencode_server::spawn_sse_reader`.
#[tokio::test]
async fn events_for_other_sessions_are_filtered_out() {
    let (state, base_url) = start_mock().await;
    let (ide_tx, mut ide_rx) = mpsc::unbounded_channel::<String>();
    let driver = OpencodeDriver::attach("S-sdk-1".into(), base_url, ide_tx).await.expect("attach");
    state.0.sse_ready.notified().await;
    driver.create_session("/tmp/scratch".into(), None).await.expect("create_session");

    push_event(&state, "session.error", json!({ "sessionID": "ses_OTHER", "error": { "message": "not ours" } })).await;
    push_event(&state, "session.error", json!({ "sessionID": "ses_mock1", "error": { "message": "ours" } })).await;

    let ev = next_event(&mut ide_rx).await;
    assert_eq!(ev["error"]["message"], json!("ours"), "only this session's events surface");
}

/// Version-drift guard (SDK-INTEGRATION-PLAN §7 S2 risks): fetch `/doc` from a REAL, pinned-
/// version `opencode serve` and assert every endpoint/event-type this adapter depends on is still
/// present. Skips (does not fail) when opencode is absent or a different version, so the suite is
/// green everywhere while catching real drift on a host that has the pinned binary.
#[tokio::test]
async fn opencode_protocol_matches_pinned_surface() {
    let bin = std::env::var("AUTOCODE_OPENCODE_BIN").unwrap_or_else(|_| "opencode".into());
    let ver = std::process::Command::new(&bin).arg("--version").output();
    let Ok(ver) = ver else {
        eprintln!("SKIP drift guard: opencode not on PATH");
        return;
    };
    let ver = String::from_utf8_lossy(&ver.stdout);
    if !ver.contains(bindings::OPENCODE_VERSION) {
        eprintln!(
            "SKIP drift guard: installed opencode ({}) != pinned {} — re-baseline is a deliberate act",
            ver.trim(),
            bindings::OPENCODE_VERSION
        );
        return;
    }

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let port = listener.local_addr().unwrap().port();
    drop(listener);

    let mut child = tokio::process::Command::new(&bin)
        .args(["serve", "--port", &port.to_string(), "--hostname", "127.0.0.1"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("spawn opencode serve");

    let base = format!("http://127.0.0.1:{port}");
    let http = reqwest::Client::new();
    // Each poll attempt is individually bounded (not just the overall deadline) — a single
    // hung connect (e.g. a loaded host scheduling the fresh process slowly) must not stall the
    // whole loop past the deadline check.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let r = tokio::time::timeout(Duration::from_secs(2), http.get(format!("{base}/api/health")).send()).await;
        if let Ok(Ok(r)) = r
            && r.status().is_success()
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "opencode serve never became healthy"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    let doc: Value = http.get(format!("{base}/doc")).send().await.expect("GET /doc").json().await.expect("doc json");

    let missing_endpoints = bindings::opencode_endpoints_present(&doc);
    assert!(missing_endpoints.is_empty(), "DRIFT: endpoints missing from live /doc: {missing_endpoints:?}");

    let live_types = bindings::opencode_event_types_in_doc(&doc);
    for &wanted in bindings::OPENCODE_EVENT_TYPES {
        assert!(
            live_types.iter().any(|t| t == wanted),
            "DRIFT: pinned event type `{wanted}` missing from live V2Event — opencode {} moved it",
            bindings::OPENCODE_VERSION
        );
    }

    let _ = child.start_kill();
    let _ = child.wait().await;
    eprintln!("drift guard OK: opencode {} matches pinned surface", bindings::OPENCODE_VERSION);
}
