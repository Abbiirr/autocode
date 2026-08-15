//! End-to-end test for the agentd bridge in `autocode serve` (the `agent.*` proxy).
//!
//! Stands up a mock agentd WebSocket daemon (bearer-token checked, canned profiles/create/event
//! frames), points a real `autocode serve` at it, connects an IDE WebSocket client, and asserts:
//!   - `agent.profiles` passes the upstream catalog through verbatim,
//!   - `agent.create` returns the created session, and
//!   - an upstream `event` frame arrives at the IDE as an `on_agent_event` notification.

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::MaybeTlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};

type Ide = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

/// Minimal agentd stand-in: verifies the bearer token, greets with `hello`, and answers
/// `profiles`/`create` with canned frames (create also pushes an unsolicited session event).
#[allow(clippy::result_large_err)]
async fn run_mock(listener: tokio::net::TcpListener, token: String) {
    while let Ok((stream, _)) = listener.accept().await {
        let token = token.clone();
        tokio::spawn(async move {
            let check = move |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
                let got = req
                    .headers()
                    .get("Authorization")
                    .and_then(|v| v.to_str().ok());
                if got == Some(format!("Bearer {token}").as_str()) {
                    Ok(resp)
                } else {
                    Err(ErrorResponse::new(Some("unauthorized".to_string())))
                }
            };
            let Ok(ws) = tokio_tungstenite::accept_hdr_async(stream, check).await else {
                return;
            };
            let (mut sink, mut stream) = ws.split();
            let _ = sink
                .send(Message::Text(
                    json!({ "kind": "hello", "protocol_version": 1, "token_ok": true })
                        .to_string()
                        .into(),
                ))
                .await;
            while let Some(Ok(msg)) = stream.next().await {
                let Message::Text(t) = msg else { continue };
                let Ok(v) = serde_json::from_str::<Value>(&t) else {
                    continue;
                };
                let req_id = v.get("req_id").cloned().unwrap_or(Value::Null);
                let reply = match v.get("kind").and_then(Value::as_str) {
                    Some("profiles") => json!({
                        "kind": "profiles", "req_id": req_id,
                        "profiles": [{
                            "profile_id": "codex",
                            "model": { "default": "gpt", "options": [{ "id": "gpt", "label": "GPT" }] },
                            "installed": true
                        }]
                    }),
                    // profiles.health is a read-only QUERY op (kind frame); canned health advisories.
                    Some("profiles.health") => json!({
                        "kind": "profiles.health", "req_id": req_id,
                        "profiles": [{
                            "profile_id": "codex",
                            "installed": true,
                            "version": "0.142.5",
                            "tested": true,
                            "latest": "0.143.0",
                            "update_available": true
                        }]
                    }),
                    Some("create") => json!({
                        "kind": "created", "req_id": req_id,
                        "session": {
                            "session_id": "S1", "generation": 1, "substrate": "tmux",
                            "profile": "codex", "alive": true, "state": "running", "last_sequence": 0
                        }
                    }),
                    // session.diff is a read-only QUERY op (kind frame), not a command; canned lane diff.
                    Some("session.diff") => json!({
                        "kind": "session.diff", "req_id": req_id,
                        "diff": "diff --git a/app.ts b/app.ts\n+changed\n",
                        "truncated": false, "insertions": 1, "deletions": 0,
                        "files": [{ "path": "app.ts", "status": "M" }, { "path": "new.ts", "status": "??" }]
                    }),
                    // session.checkpoints is a read-only QUERY op (kind frame); canned checkpoint list.
                    Some("session.checkpoints") => json!({
                        "kind": "session.checkpoints", "req_id": req_id,
                        "checkpoints": [
                            { "n": 1, "ref": "refs/autocode/S1/1", "commit": "abc123", "tree": "def456",
                              "turn_label": "turn-1", "created_at": "2026-07-12T00:00:00Z" },
                            { "n": 2, "ref": "refs/autocode/S1/2", "commit": "ghi789", "tree": "jkl012",
                              "created_at": "2026-07-12T00:01:00Z" }
                        ]
                    }),
                    // session.checkpoint_diff is a read-only QUERY op; the canned diff encodes the
                    // received from/to so the test can assert the bridge passed them through.
                    Some("session.checkpoint_diff") => {
                        let from = v.get("from").and_then(Value::as_u64);
                        let to = v.get("to").and_then(Value::as_u64);
                        let diff = match (from, to) {
                            (Some(f), Some(t)) => {
                                format!("diff --git a/app.ts b/app.ts\n+range {f}..{t}\n")
                            }
                            _ => "diff --git a/app.ts b/app.ts\n+checkpoint-changed\n".to_string(),
                        };
                        json!({
                            "kind": "session.checkpoint_diff", "req_id": req_id,
                            "diff": diff, "truncated": false, "insertions": 2, "deletions": 1,
                            "files": [{ "path": "app.ts", "status": "M" }]
                        })
                    }
                    // session.journal is a read-only QUERY op; the canned page encodes the received
                    // after_sequence so the test can assert cursor passthrough.
                    Some("session.journal") => {
                        let after = v.get("after_sequence").and_then(Value::as_u64).unwrap_or(0);
                        json!({
                            "kind": "session.journal", "req_id": req_id,
                            "events": [
                                { "sequence": after + 1, "type": "terminal.output.delta",
                                  "occurred_at": "2026-07-12T00:00:00Z", "payload": {} },
                                { "sequence": after + 2, "type": "automation.state.changed",
                                  "occurred_at": "2026-07-12T00:00:01Z", "payload": { "state": "turn_quiescent" } }
                            ],
                            "done": true, "last_sequence": after + 2
                        })
                    }
                    // session.model.change is a direct-kind mutating op (unlike the command_frame
                    // family): the daemon answers on the SAME kind with ok:true|false rather than an
                    // ack. "no-such-model" is canned to fail with an upstream business code; anything
                    // else succeeds against a fixed previous_model.
                    Some("session.model.change") => {
                        let model = v.get("model").and_then(Value::as_str).unwrap_or("");
                        if model == "no-such-model" {
                            json!({
                                "kind": "session.model.change", "req_id": req_id,
                                "ok": false, "code": "invalid_model",
                                "message": "no-such-model is not in the catalog", "model": model
                            })
                        } else {
                            json!({
                                "kind": "session.model.change", "req_id": req_id,
                                "ok": true, "model": model, "previous_model": "gpt-4"
                            })
                        }
                    }
                    // session.resize (and other session.* commands) arrive as {kind:"command", command:{type,...}}.
                    Some("command") => json!({ "kind": "ack", "req_id": req_id }),
                    _ => {
                        json!({ "kind": "error", "req_id": req_id, "code": "unknown_kind", "message": "nope" })
                    }
                };
                let _ = sink.send(Message::Text(reply.to_string().into())).await;
                // After creating a session, push an unsolicited event to exercise on_agent_event.
                if v.get("kind").and_then(Value::as_str) == Some("create") {
                    let _ = sink
                        .send(Message::Text(
                            json!({
                                "kind": "event", "session_id": "S1",
                                "event": { "type": "output", "data": "hi" }
                            })
                            .to_string()
                            .into(),
                        ))
                        .await;
                    // Unsolicited registry lifecycle broadcasts (a session created/removed elsewhere,
                    // e.g. by another client or the CLI) — the bridge must surface these as
                    // on_agent_session notifications so a running IDE reconciles live.
                    let _ = sink
                        .send(Message::Text(
                            json!({
                                "kind": "session.created",
                                "session": {
                                    "session_id": "S2", "generation": 1, "substrate": "tmux",
                                    "profile": "codex", "alive": true, "state": "running", "last_sequence": 0
                                }
                            })
                            .to_string()
                            .into(),
                        ))
                        .await;
                    let _ = sink
                        .send(Message::Text(
                            json!({ "kind": "session.removed", "session_id": "S2" })
                                .to_string()
                                .into(),
                        ))
                        .await;
                }
                // On a successful model switch the daemon also journals `session.model.changed` to
                // attached clients; pushed here as an unsolicited `event` frame (same shape as any
                // other journal event) so the test can prove it reaches the IDE as on_agent_event
                // without any new pass-through arm in agentd.rs's reader.
                if v.get("kind").and_then(Value::as_str) == Some("session.model.change")
                    && v.get("model").and_then(Value::as_str) != Some("no-such-model")
                {
                    let session_id = v.get("session_id").cloned().unwrap_or(Value::Null);
                    let model = v.get("model").cloned().unwrap_or(Value::Null);
                    let _ = sink
                        .send(Message::Text(
                            json!({
                                "kind": "event", "session_id": session_id,
                                "event": {
                                    "type": "session.model.changed",
                                    "payload": { "model": model, "previous_model": "gpt-4" }
                                }
                            })
                            .to_string()
                            .into(),
                        ))
                        .await;
                }
                // Received command commands (agent.input/keys/resize/...) are echoed back as an
                // unsolicited event so tests can assert on exactly what the bridge sent upstream.
                if v.get("kind").and_then(Value::as_str) == Some("command")
                    && let Some(command) = v.get("command").cloned()
                {
                    let session_id = command.get("session_id").cloned().unwrap_or(Value::Null);
                    let _ = sink
                        .send(Message::Text(
                            json!({
                                "kind": "event", "session_id": session_id,
                                "event": { "type": "command_echo", "command": command }
                            })
                            .to_string()
                            .into(),
                        ))
                        .await;
                }
            }
        });
    }
}

async fn read_frame(ide: &mut Ide) -> Value {
    loop {
        match ide.next().await {
            Some(Ok(Message::Text(t))) => return serde_json::from_str(&t).unwrap(),
            Some(Ok(_)) => continue,
            other => panic!("ide socket closed: {other:?}"),
        }
    }
}

async fn send_rpc(ide: &mut Ide, id: u64, method: &str, params: Value) {
    let frame = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
    ide.send(Message::Text(frame.to_string().into()))
        .await
        .unwrap();
}

#[tokio::test]
async fn agentd_bridge_proxies_profiles_create_and_events() {
    // Token on disk (leading/trailing whitespace to prove the bridge trims it).
    let dir = tempfile::tempdir().unwrap();
    let token = "secret-token-123";
    let token_path = dir.path().join("token");
    std::fs::write(&token_path, format!("  {token}\n")).unwrap();

    // Mock agentd on an ephemeral loopback port.
    let mock = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_port = mock.local_addr().unwrap().port();
    tokio::spawn(run_mock(mock, token.to_string()));

    // A free port for `autocode serve` (bind-then-drop to discover it).
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);

    let ws_dir = tempfile::tempdir().unwrap();
    let cfg = autocode::agentd::AgentConfig {
        url: Some(format!("ws://127.0.0.1:{mock_port}/ws")),
        token_file: Some(token_path),
    };
    tokio::spawn(autocode::server::serve(
        ws_dir.path().to_path_buf(),
        port,
        ws_dir.path().join("no-ide"),
        cfg,
    ));

    // Wait for the bridge to accept connections.
    for _ in 0..200 {
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    let (mut ide, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws"))
        .await
        .expect("connect to autocode serve /ws");

    // agent.profiles → verbatim passthrough of the upstream catalog.
    send_rpc(&mut ide, 1, "agent.profiles", json!({})).await;
    let mut profiles = None;
    for _ in 0..20 {
        let v = read_frame(&mut ide).await;
        if v.get("id") == Some(&json!(1)) {
            profiles = Some(v);
            break;
        }
    }
    let profiles = profiles.expect("agent.profiles reply");
    assert_eq!(profiles["result"]["profiles"][0]["profile_id"], "codex");
    assert_eq!(profiles["result"]["profiles"][0]["installed"], true);

    // agent.health → verbatim passthrough of the upstream `profiles.health` advisories.
    send_rpc(&mut ide, 9, "agent.health", json!({})).await;
    let mut health = None;
    for _ in 0..20 {
        let v = read_frame(&mut ide).await;
        if v.get("id") == Some(&json!(9)) {
            health = Some(v);
            break;
        }
    }
    let health = health.expect("agent.health reply");
    assert_eq!(health["result"]["profiles"][0]["profile_id"], "codex");
    assert_eq!(health["result"]["profiles"][0]["version"], "0.142.5");
    assert_eq!(health["result"]["profiles"][0]["tested"], true);
    assert_eq!(health["result"]["profiles"][0]["update_available"], true);

    // agent.create → created session, plus the upstream event delivered as on_agent_event, plus the
    // two unsolicited registry lifecycle broadcasts the mock pushes after create, which must arrive
    // as on_agent_session notifications: a `created` (carrying the SessionInfo) and a `removed`.
    //
    // All four are collected by ONE loop because the upstream send order is not the IDE arrival
    // order: a notification reaches the IDE sink directly from the bridge reader, while a correlated
    // reply takes an extra task hop through the pending-request oneshot, so the notifications
    // routinely overtake the `id:2` reply. Draining them in separate loops would let the first loop
    // consume the lifecycle frames the second is still waiting for, and the second would block
    // forever.
    send_rpc(&mut ide, 2, "agent.create", json!({ "profile": "codex" })).await;
    let mut session_id = None;
    let mut got_event = false;
    let mut got_created = false;
    let mut got_removed = false;
    for _ in 0..40 {
        let v = read_frame(&mut ide).await;
        if v.get("id") == Some(&json!(2)) {
            session_id = Some(v["result"]["session"]["session_id"].clone());
        }
        if v.get("method") == Some(&json!("on_agent_event")) {
            assert_eq!(v["params"]["session_id"], "S1");
            assert_eq!(v["params"]["event"]["type"], "output");
            got_event = true;
        }
        if v.get("method") == Some(&json!("on_agent_session")) {
            match v["params"]["action"].as_str() {
                Some("created") => {
                    assert_eq!(v["params"]["session"]["session_id"], "S2");
                    got_created = true;
                }
                Some("removed") => {
                    assert_eq!(v["params"]["session_id"], "S2");
                    got_removed = true;
                }
                _ => {}
            }
        }
        if session_id.is_some() && got_event && got_created && got_removed {
            break;
        }
    }
    assert_eq!(session_id.expect("created session"), json!("S1"));
    assert!(
        got_event,
        "expected on_agent_event notification from upstream event frame"
    );
    assert!(
        got_created,
        "expected on_agent_session created from a session.created broadcast"
    );
    assert!(
        got_removed,
        "expected on_agent_session removed from a session.removed broadcast"
    );

    // agent.resize → proxied to upstream `session.resize` and accepted; the mock echoes the
    // command it received via an on_agent_event so we can assert on the exact upstream framing.
    send_rpc(
        &mut ide,
        3,
        "agent.resize",
        json!({ "session_id": "S1", "cols": 120, "rows": 40 }),
    )
    .await;
    let mut resize_accepted = false;
    let mut echoed_command = None;
    for _ in 0..40 {
        let v = read_frame(&mut ide).await;
        if v.get("id") == Some(&json!(3)) {
            assert_eq!(v["result"]["accepted"], true);
            resize_accepted = true;
        }
        if v.get("method") == Some(&json!("on_agent_event"))
            && v["params"]["event"]["type"] == "command_echo"
        {
            echoed_command = Some(v["params"]["event"]["command"].clone());
        }
        if resize_accepted && echoed_command.is_some() {
            break;
        }
    }
    assert!(
        resize_accepted,
        "expected agent.resize {{accepted: true}} reply"
    );
    let echoed_command = echoed_command.expect("expected upstream session.resize command echo");
    assert_eq!(echoed_command["type"], "session.resize");
    assert_eq!(echoed_command["session_id"], "S1");
    assert_eq!(echoed_command["cols"], 120);
    assert_eq!(echoed_command["rows"], 40);

    // Out-of-range cols/rows are rejected before ever reaching the upstream bridge.
    send_rpc(
        &mut ide,
        4,
        "agent.resize",
        json!({ "session_id": "S1", "cols": 0, "rows": 40 }),
    )
    .await;
    let mut rejected = false;
    for _ in 0..40 {
        let v = read_frame(&mut ide).await;
        if v.get("id") == Some(&json!(4)) {
            assert!(
                v.get("error").is_some(),
                "expected an error for cols=0, got {v:?}"
            );
            rejected = true;
            break;
        }
    }
    assert!(rejected, "expected agent.resize to reject cols=0");

    // agent.diff → proxied to the upstream `session.diff` query; the combined lane diff passes
    // through as {diff, truncated, insertions, deletions, files}.
    send_rpc(&mut ide, 5, "agent.diff", json!({ "session_id": "S1" })).await;
    let mut diff = None;
    for _ in 0..40 {
        let v = read_frame(&mut ide).await;
        if v.get("id") == Some(&json!(5)) {
            diff = Some(v);
            break;
        }
    }
    let diff = diff.expect("agent.diff reply");
    assert_eq!(
        diff["result"]["diff"],
        "diff --git a/app.ts b/app.ts\n+changed\n"
    );
    assert_eq!(diff["result"]["truncated"], false);
    assert_eq!(diff["result"]["insertions"], 1);
    assert_eq!(diff["result"]["deletions"], 0);
    assert_eq!(diff["result"]["files"][0]["path"], "app.ts");
    assert_eq!(diff["result"]["files"][0]["status"], "M");
    assert_eq!(diff["result"]["files"][1]["status"], "??");

    // agent.checkpoints → proxied to the upstream `session.checkpoints` query.
    send_rpc(
        &mut ide,
        6,
        "agent.checkpoints",
        json!({ "session_id": "S1" }),
    )
    .await;
    let mut checkpoints = None;
    for _ in 0..40 {
        let v = read_frame(&mut ide).await;
        if v.get("id") == Some(&json!(6)) {
            checkpoints = Some(v);
            break;
        }
    }
    let checkpoints = checkpoints.expect("agent.checkpoints reply");
    assert_eq!(checkpoints["result"]["checkpoints"][0]["n"], 1);
    assert_eq!(checkpoints["result"]["checkpoints"][0]["commit"], "abc123");
    assert_eq!(checkpoints["result"]["checkpoints"][1]["n"], 2);
    assert_eq!(checkpoints["result"]["checkpoints"][1]["tree"], "jkl012");

    // agent.checkpoint_diff with no from/to → upstream default (latest-1 → latest).
    send_rpc(
        &mut ide,
        7,
        "agent.checkpoint_diff",
        json!({ "session_id": "S1" }),
    )
    .await;
    let mut default_diff = None;
    for _ in 0..40 {
        let v = read_frame(&mut ide).await;
        if v.get("id") == Some(&json!(7)) {
            default_diff = Some(v);
            break;
        }
    }
    let default_diff = default_diff.expect("agent.checkpoint_diff reply (default)");
    assert_eq!(
        default_diff["result"]["diff"],
        "diff --git a/app.ts b/app.ts\n+checkpoint-changed\n"
    );

    // agent.checkpoint_diff with explicit from/to (0 = base_ref is a valid checkpoint number) →
    // both pass through to the upstream query, proven by the canned diff echoing them back.
    send_rpc(
        &mut ide,
        8,
        "agent.checkpoint_diff",
        json!({ "session_id": "S1", "from": 0, "to": 2 }),
    )
    .await;
    let mut ranged_diff = None;
    for _ in 0..40 {
        let v = read_frame(&mut ide).await;
        if v.get("id") == Some(&json!(8)) {
            ranged_diff = Some(v);
            break;
        }
    }
    let ranged_diff = ranged_diff.expect("agent.checkpoint_diff reply (ranged)");
    assert_eq!(
        ranged_diff["result"]["diff"],
        "diff --git a/app.ts b/app.ts\n+range 0..2\n"
    );
    assert_eq!(ranged_diff["result"]["insertions"], 2);
    assert_eq!(ranged_diff["result"]["deletions"], 1);
    assert_eq!(ranged_diff["result"]["files"][0]["path"], "app.ts");

    // A non-integer `from` is rejected locally before ever reaching the upstream bridge.
    send_rpc(
        &mut ide,
        9,
        "agent.checkpoint_diff",
        json!({ "session_id": "S1", "from": "oops" }),
    )
    .await;
    let mut rejected_cp = false;
    for _ in 0..40 {
        let v = read_frame(&mut ide).await;
        if v.get("id") == Some(&json!(9)) {
            assert!(
                v.get("error").is_some(),
                "expected an error for from=\"oops\", got {v:?}"
            );
            rejected_cp = true;
            break;
        }
    }
    assert!(
        rejected_cp,
        "expected agent.checkpoint_diff to reject non-integer from"
    );

    // agent.journal → proxied to the upstream `session.journal` query; the mock encodes the
    // received after_sequence into the page so cursor passthrough is provable.
    send_rpc(
        &mut ide,
        10,
        "agent.journal",
        json!({ "session_id": "S1", "after_sequence": 41 }),
    )
    .await;
    let mut journal = None;
    for _ in 0..40 {
        let v = read_frame(&mut ide).await;
        if v.get("id") == Some(&json!(10)) {
            journal = Some(v);
            break;
        }
    }
    let journal = journal.expect("agent.journal reply");
    assert_eq!(journal["result"]["events"][0]["sequence"], 42);
    assert_eq!(
        journal["result"]["events"][1]["type"],
        "automation.state.changed"
    );
    assert_eq!(journal["result"]["done"], true);
    assert_eq!(journal["result"]["last_sequence"], 43);

    // A non-integer cursor is rejected locally before ever reaching the upstream bridge.
    send_rpc(
        &mut ide,
        11,
        "agent.journal",
        json!({ "session_id": "S1", "after_sequence": -1 }),
    )
    .await;
    let mut rejected_journal = false;
    for _ in 0..40 {
        let v = read_frame(&mut ide).await;
        if v.get("id") == Some(&json!(11)) {
            assert!(
                v.get("error").is_some(),
                "expected an error for after_sequence=-1, got {v:?}"
            );
            rejected_journal = true;
            break;
        }
    }
    assert!(
        rejected_journal,
        "expected agent.journal to reject a negative cursor"
    );

    // agent.model.change (success) → proxied to the upstream `session.model.change` direct-kind op;
    // ok:true maps to {model, previous_model}, and the daemon's follow-up `session.model.changed`
    // journal event arrives at the IDE as on_agent_event — same generic `event` pass-through as
    // everything else, no special-cased frame kind needed in agentd.rs.
    send_rpc(
        &mut ide,
        12,
        "agent.model.change",
        json!({ "session_id": "S1", "model": "gpt-5" }),
    )
    .await;
    let mut changed = None;
    let mut got_changed_event = false;
    for _ in 0..40 {
        let v = read_frame(&mut ide).await;
        if v.get("id") == Some(&json!(12)) {
            changed = Some(v.clone());
        }
        if v.get("method") == Some(&json!("on_agent_event"))
            && v["params"]["event"]["type"] == "session.model.changed"
        {
            assert_eq!(v["params"]["session_id"], "S1");
            assert_eq!(v["params"]["event"]["payload"]["model"], "gpt-5");
            assert_eq!(v["params"]["event"]["payload"]["previous_model"], "gpt-4");
            got_changed_event = true;
        }
        if changed.is_some() && got_changed_event {
            break;
        }
    }
    let changed = changed.expect("agent.model.change reply");
    assert_eq!(changed["result"]["model"], "gpt-5");
    assert_eq!(changed["result"]["previous_model"], "gpt-4");
    assert!(
        got_changed_event,
        "expected on_agent_event carrying the session.model.changed journal event"
    );

    // agent.model.change (upstream business failure, ok:false) → JSON-RPC error carrying the
    // daemon's code+message, the same -32093 convention as any other agentd upstream error.
    send_rpc(
        &mut ide,
        13,
        "agent.model.change",
        json!({ "session_id": "S1", "model": "no-such-model" }),
    )
    .await;
    let mut failed = None;
    for _ in 0..40 {
        let v = read_frame(&mut ide).await;
        if v.get("id") == Some(&json!(13)) {
            failed = Some(v);
            break;
        }
    }
    let failed = failed.expect("agent.model.change failure reply");
    assert_eq!(
        failed["error"]["code"],
        autocode::agentd::ERR_AGENT_UPSTREAM
    );
    let msg = failed["error"]["message"].as_str().unwrap_or("");
    assert!(
        msg.contains("invalid_model"),
        "expected daemon code in message, got {msg:?}"
    );
    assert!(
        msg.contains("no-such-model is not in the catalog"),
        "expected daemon message text, got {msg:?}"
    );

    // A missing `model` param is rejected locally before ever reaching the upstream bridge (the
    // same "needs X" bad-params convention as `chat`/`session.model.set`/etc.).
    send_rpc(
        &mut ide,
        14,
        "agent.model.change",
        json!({ "session_id": "S1" }),
    )
    .await;
    let mut rejected_model = false;
    for _ in 0..40 {
        let v = read_frame(&mut ide).await;
        if v.get("id") == Some(&json!(14)) {
            assert!(
                v.get("error").is_some(),
                "expected an error for missing model, got {v:?}"
            );
            rejected_model = true;
            break;
        }
    }
    assert!(
        rejected_model,
        "expected agent.model.change to reject a missing model"
    );
}
