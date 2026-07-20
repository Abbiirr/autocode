//! S1 — codex app-server SDK adapter, driven against a MOCK app-server over in-memory duplex
//! pipes (no real codex, no subscription spend). Covers the handshake, turn lifecycle + explicit
//! done-detection, structured approval mapping, per-turn model override, and — on every emitted
//! frame — the `transport:"sdk"` / `evidence:"provider-asserted"` provenance the fabrication
//! invariant requires (§4b). A final version-drift guard (codex-gated, skips if absent) diffs the
//! pinned protocol surface against the installed binary's self-description.

use std::time::Duration;

use autocode::sdk::bindings;
use autocode::sdk::codex_appserver::CodexDriver;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf};
use tokio::sync::mpsc;

/// The mock codex end of the stdio pipe: reads client frames, writes server frames.
struct Mock {
    lines: tokio::io::Lines<BufReader<ReadHalf<DuplexStream>>>,
    w: WriteHalf<DuplexStream>,
}

impl Mock {
    /// Next client→server frame.
    async fn recv(&mut self) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(2), self.lines.next_line())
            .await
            .expect("mock recv timeout")
            .expect("mock read error")
            .expect("client closed");
        serde_json::from_str(&line).expect("client sent non-json")
    }

    /// Push a server→client frame (notification / response / request).
    async fn send(&mut self, v: Value) {
        let mut s = v.to_string();
        s.push('\n');
        self.w.write_all(s.as_bytes()).await.unwrap();
        self.w.flush().await.unwrap();
    }
}

/// Wire a driver to a mock over a duplex pair. Returns (driver, mock, ide_rx).
fn harness() -> (
    std::sync::Arc<CodexDriver>,
    Mock,
    mpsc::UnboundedReceiver<String>,
) {
    let (client, server) = tokio::io::duplex(64 * 1024);
    let (c_read, c_write) = tokio::io::split(client);
    let (s_read, s_write) = tokio::io::split(server);
    let (ide_tx, ide_rx) = mpsc::unbounded_channel::<String>();
    let driver = CodexDriver::from_io("S-sdk-1".into(), c_write, BufReader::new(c_read), ide_tx);
    let mock = Mock { lines: BufReader::new(s_read).lines(), w: s_write };
    (driver, mock, ide_rx)
}

fn resp(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// Await the next `on_agent_event` frame and return its inner `event` body.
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

/// Mock the initialize → initialized → thread/start handshake, echoing `model`.
async fn mock_handshake(mock: &mut Mock, model: &str) {
    let init = mock.recv().await;
    assert_eq!(init["method"], json!("initialize"));
    assert_eq!(init["params"]["clientInfo"]["name"], json!("autocode"));
    mock.send(resp(&init["id"], json!({ "userAgent": "codex", "platformOs": "linux" }))).await;

    let n = mock.recv().await;
    assert_eq!(n["method"], json!("initialized"), "initialized notification completes handshake");
    assert!(n.get("id").map(|i| i.is_null()).unwrap_or(true), "notification carries no id");

    let ts = mock.recv().await;
    assert_eq!(ts["method"], json!("thread/start"));
    mock.send(resp(
        &ts["id"],
        json!({ "thread": { "id": "T1", "model": model, "sessionId": "T1" } }),
    ))
    .await;
}

#[tokio::test]
async fn handshake_opens_a_thread() {
    let (driver, mut mock, _rx) = harness();
    let (thread, _) = tokio::join!(
        driver.handshake(Some("gpt-5.3-codex-spark".into()), Some("low".into()), Some("never".into()), None, Some("/tmp/ws".into())),
        mock_handshake(&mut mock, "gpt-5.3-codex-spark"),
    );
    let thread = thread.expect("handshake ok");
    assert_eq!(thread["id"], json!("T1"));
    assert_eq!(thread["model"], json!("gpt-5.3-codex-spark"));
}

#[tokio::test]
async fn turn_lifecycle_streams_events_and_detects_done() {
    let (driver, mut mock, mut rx) = harness();
    let (h, ()) = tokio::join!(driver.handshake(None, None, None, None, None), mock_handshake(&mut mock, "m")); h.expect("handshake");

    // Start a turn; the mock acks the turn/start request, then streams the turn's activity.
    let (turn, ()) = tokio::join!(driver.send_turn("make DONE.txt"), async {
        let ts = mock.recv().await;
        assert_eq!(ts["method"], json!("turn/start"));
        assert_eq!(ts["params"]["threadId"], json!("T1"));
        assert_eq!(ts["params"]["input"][0]["text"], json!("make DONE.txt"));
        mock.send(resp(&ts["id"], json!({ "turn": { "id": "U1", "status": "in_progress" } }))).await;
        // Stream: turn started → assistant text → item completed → EXPLICIT done.
        mock.send(json!({ "method": "turn/started", "params": { "threadId": "T1", "turn": { "id": "U1" } } })).await;
        mock.send(json!({ "method": "item/agentMessage/delta", "params": { "threadId": "T1", "turnId": "U1", "itemId": "I1", "delta": "done" } })).await;
        mock.send(json!({ "method": "item/completed", "params": { "threadId": "T1", "turnId": "U1", "completedAtMs": 1, "item": { "type": "agentMessage", "text": "done" } } })).await;
        mock.send(json!({ "method": "turn/completed", "params": { "threadId": "T1", "turn": { "id": "U1", "status": "completed" } } })).await;
    });
    assert_eq!(turn.unwrap()["turn"]["id"], json!("U1"));

    let e1 = next_event(&mut rx).await;
    assert_eq!(e1["type"], json!("turn.started"));
    assert_eq!(e1["state"], json!("running"));
    let e2 = next_event(&mut rx).await;
    assert_eq!(e2["type"], json!("content.delta"));
    assert_eq!(e2["delta"], json!("done"));
    let e3 = next_event(&mut rx).await;
    assert_eq!(e3["type"], json!("item.completed"));
    assert_eq!(e3["text"], json!("done"));
    let e4 = next_event(&mut rx).await;
    assert_eq!(e4["type"], json!("turn.completed"), "explicit done signal");
    assert_eq!(e4["done"], json!(true));
    assert_eq!(e4["status"], json!("completed"));

    // Every one of those events is provider-asserted SDK evidence — never confirmed.
    for e in [&e1, &e2, &e3, &e4] {
        assert_eq!(e["transport"], json!("sdk"));
        assert_eq!(e["evidence"], json!("provider-asserted"));
        assert_ne!(e["evidence"], json!("confirmed"));
    }
}

#[tokio::test]
async fn approval_request_maps_and_reply_reaches_codex() {
    let (driver, mut mock, mut rx) = harness();
    let (h, ()) = tokio::join!(driver.handshake(None, None, None, None, None), mock_handshake(&mut mock, "m")); h.expect("handshake");

    // codex asks us to approve a file change (a server→client REQUEST with an id).
    mock.send(json!({
        "id": 4242, "method": "item/fileChange/requestApproval",
        "params": { "threadId": "T1", "turnId": "U1", "itemId": "I9", "reason": "write DONE.txt" }
    }))
    .await;

    let opened = next_event(&mut rx).await;
    assert_eq!(opened["type"], json!("request.opened"));
    assert_eq!(opened["request_type"], json!("file_change_approval"));
    assert_eq!(opened["evidence"], json!("provider-asserted"));
    let request_id = opened["request_id"].as_str().unwrap().to_string();

    // Human approves → the driver answers codex with the exact request id + accept decision.
    let (reply, got) = tokio::join!(driver.reply_approval(&request_id, true), mock.recv());
    reply.expect("reply ok");
    assert_eq!(got["id"], json!(4242), "reply correlates to codex's request id");
    assert_eq!(got["result"]["decision"], json!("accept"));
}

#[tokio::test]
async fn model_override_applies_to_next_turn() {
    let (driver, mut mock, mut rx) = harness();
    let (h, ()) = tokio::join!(driver.handshake(Some("gpt-5.5".into()), None, None, None, None), mock_handshake(&mut mock, "gpt-5.5")); h.expect("handshake");

    // Mid-session switch (the codex per-turn override, §5a).
    let (prev, newm) = driver.set_model("gpt-5.3-codex-spark".into(), Some("low".into())).await;
    assert_eq!(prev, Some("gpt-5.5".into()));
    assert_eq!(newm, "gpt-5.3-codex-spark");

    // The next turn/start carries the switched model + effort.
    let (_turn, ()) = tokio::join!(driver.send_turn("go"), async {
        let ts = mock.recv().await;
        assert_eq!(ts["params"]["model"], json!("gpt-5.3-codex-spark"));
        assert_eq!(ts["params"]["effort"], json!("low"));
        mock.send(resp(&ts["id"], json!({ "turn": { "id": "U2" } }))).await;
    });
    // A settings-updated echo from codex proves the switch from the event stream, too.
    mock.send(json!({ "method": "thread/settings/updated", "params": { "threadId": "T1", "threadSettings": { "model": "gpt-5.3-codex-spark", "approvalPolicy": "never", "approvalsReviewer": "none", "collaborationMode": "solo", "cwd": "/tmp", "modelProvider": "openai", "sandboxPolicy": {} } } })).await;
    let ev = next_event(&mut rx).await;
    assert_eq!(ev["type"], json!("session.settings"));
    assert_eq!(ev["model"], json!("gpt-5.3-codex-spark"));
    assert_eq!(ev["evidence"], json!("provider-asserted"));
}

/// Version-drift guard (SDK-INTEGRATION-PLAN §7 S1 risks): regenerate the codex protocol schema
/// from the INSTALLED binary and assert every method the adapter depends on is still present with
/// the same spelling. Skips (does not fail) when codex is absent or a different version, so the
/// suite is green everywhere while catching a real drift on the developer/CI host that has codex.
#[tokio::test]
async fn codex_protocol_matches_pinned_surface() {
    let bin = std::env::var("AUTOCODE_CODEX_BIN").unwrap_or_else(|_| "codex".into());
    let ver = std::process::Command::new(&bin).arg("--version").output();
    let Ok(ver) = ver else {
        eprintln!("SKIP drift guard: codex not on PATH");
        return;
    };
    let ver = String::from_utf8_lossy(&ver.stdout);
    if !ver.contains(bindings::CODEX_CLI_VERSION) {
        eprintln!(
            "SKIP drift guard: installed codex ({}) != pinned {} — re-baseline is a deliberate act",
            ver.trim(),
            bindings::CODEX_CLI_VERSION
        );
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let out = std::process::Command::new(&bin)
        .args(["app-server", "generate-json-schema", "--out"])
        .arg(dir.path())
        .output()
        .expect("generate-json-schema");
    assert!(out.status.success(), "generate-json-schema failed");

    let load = |f: &str| -> Value {
        serde_json::from_slice(&std::fs::read(dir.path().join(f)).unwrap()).unwrap()
    };
    let check = |file: &str, wanted: &[&str]| {
        let live = bindings::methods_in_schema(&load(file));
        for m in wanted {
            assert!(
                live.iter().any(|l| l == m),
                "DRIFT: pinned method `{m}` missing from live {file} — codex {} moved it; re-baseline bindings.rs",
                bindings::CODEX_CLI_VERSION
            );
        }
    };
    check("ClientRequest.json", bindings::CLIENT_REQUESTS);
    check("ClientNotification.json", bindings::CLIENT_NOTIFICATIONS);
    check("ServerNotification.json", bindings::SERVER_NOTIFICATIONS);
    check("ServerRequest.json", bindings::SERVER_REQUESTS);
    eprintln!("drift guard OK: codex {} matches pinned surface", bindings::CODEX_CLI_VERSION);
}
