//! opencode `serve` session driver — REST + SSE over a per-session localhost HTTP server
//! (SDK-INTEGRATION-PLAN §1b(opencode)/§2b/§7 S2).
//!
//! Spawns `opencode serve --port <ephemeral> --hostname 127.0.0.1` as a subprocess autocode owns
//! (pinned opencode 1.17.18, see [`crate::sdk::bindings`]), creates one `POST /api/session` for
//! the autocode session, drives turns via `POST .../prompt`, and reads the server-wide
//! `GET /api/event` SSE stream (filtered to this session's id) for lifecycle/transcript/approval
//! events. Normalized (`provider_event::normalize_opencode`) and pushed to the IDE as
//! `on_agent_event` frames, identical in envelope to codex's driver and the agentd/PTY bridge.
//!
//! **One `opencode serve` process per autocode session** — mirrors S1's one-`app-server`-per-
//! session model rather than sharing a server across sessions. This is the simplest *correct*
//! lifecycle: `terminate` kills exactly the process this session owns, with no shared-server
//! reference counting. opencode boots in low hundreds of ms (measured locally), so the per-session
//! cost is small at this scope (interactive dev usage, not a high-concurrency fleet) — see
//! SDK-INTEGRATION-PLAN §3 rejection of a sibling daemon for the same "don't pay for isolation you
//! don't need yet" reasoning, applied one level down.
//!
//! ## Done-detection (verified live against 1.17.18 — SDK-INTEGRATION-PLAN §2b/§7 S2, "verify from
//! /doc + one live observation, do not guess")
//! opencode's OpenAPI schema declares a `session.idle` event that *looks* like the obvious
//! done-signal — but across ~90s of live `/api/event` capture spanning two separate prompts in
//! this pass, it never fired. What DID fire reliably, and is what this adapter actually keys off:
//! `session.next.step.ended` whose `finish` field is anything other than `"tool-calls"`. opencode
//! runs a prompt as one or more agent "steps" (one LLM completion each); a step that ends with
//! `finish:"tool-calls"` is followed by another step (the tool results feed back in); a step
//! ending any other way (`"stop"`, `"length"`, …) is the last one. `session.idle` is still mapped
//! defensively as a secondary done-source in case a future release makes it fire — redundant
//! `turn.completed` frames are harmless (idempotent for the IDE).
//!
//! The protocol core is decoupled from process spawning ([`OpencodeDriver::attach`]) so unit tests
//! drive it against a small in-process mock HTTP+SSE server (`tests/sdk_opencode.rs`) — no real
//! opencode, no network, no subscription spend.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;

use super::provider_event as pe;
pub use super::codex_appserver::ERR_SDK_UPSTREAM;

/// Bound on any single REST call (create/prompt/model/permission/interrupt). The long-lived
/// `/api/event` GET is the one request NOT wrapped in this — it is meant to hang open.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// How long [`OpencodeDriver::spawn`] polls `/api/health` before giving up on a cold boot.
const READY_TIMEOUT: Duration = Duration::from_secs(10);
const READY_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Errors from the driver, mapped to JSON-RPC errors for the IDE by [`DriverError::rpc`]. Reuses
/// codex's `ERR_SDK_UPSTREAM` code (not a fresh one) so the IDE handles both SDK transports'
/// upstream failures identically — the same "aligned error range" stance codex's own driver notes.
#[derive(Debug)]
pub enum DriverError {
    /// `opencode serve` could not be spawned (binary missing, port bind race, etc.).
    Spawn(String),
    /// A transport-level failure (connection refused/reset, DNS, TLS — none expected on
    /// loopback, but reqwest surfaces them uniformly).
    Http(String),
    /// No response within [`REQUEST_TIMEOUT`].
    Timeout,
    /// opencode answered with a non-2xx HTTP status.
    Status(u16, String),
    /// A protocol expectation was violated (missing field in a response we depend on, or a
    /// method called before `create_session`).
    Protocol(String),
}

impl DriverError {
    pub fn rpc(&self) -> (i64, String) {
        match self {
            DriverError::Spawn(m) => (ERR_SDK_UPSTREAM, format!("opencode serve spawn failed: {m}")),
            DriverError::Http(m) => (ERR_SDK_UPSTREAM, format!("opencode transport error: {m}")),
            DriverError::Timeout => (ERR_SDK_UPSTREAM, "opencode request timed out".into()),
            DriverError::Status(code, m) => (ERR_SDK_UPSTREAM, format!("opencode HTTP {code}: {m}")),
            DriverError::Protocol(m) => (ERR_SDK_UPSTREAM, format!("opencode protocol: {m}")),
        }
    }
}

/// How to spawn an opencode session.
pub struct SpawnCfg {
    pub binary: String,
    pub cwd: Option<PathBuf>,
}

impl Default for SpawnCfg {
    fn default() -> Self {
        SpawnCfg { binary: "opencode".into(), cwd: None }
    }
}

/// Split a `"providerID/modelID"` string (autocode's model-ref convention for opencode — the
/// live-proof's `zai-coding-plan/glm-5.2` shape) into its two parts. `None` if there is no `/`
/// or either half is empty — a structured refusal, never a silent guess at the provider.
pub fn parse_model_ref(s: &str) -> Option<(String, String)> {
    let (provider, id) = s.split_once('/')?;
    if provider.is_empty() || id.is_empty() {
        return None;
    }
    Some((provider.to_string(), id.to_string()))
}

/// The protocol core shared between REST calls and the SSE reader.
struct Inner {
    /// autocode's session id — the `on_agent_event` envelope's `session_id`.
    session_id: String,
    base_url: String,
    http: reqwest::Client,
    ide_tx: mpsc::UnboundedSender<String>,
    /// opencode's `ses_...` id, set once [`OpencodeDriver::create_session`] returns. `None` before
    /// that — the SSE filter (`spawn_sse_reader`) matches nothing until it is set, which is
    /// correct: there is no session yet to report events for.
    oc_session_id: Mutex<Option<String>>,
    /// Last-known `(providerID, id)`, purely informational (session envelope / previous-model on
    /// a switch) — opencode's model switch is immediate server-side (§5a), unlike codex's
    /// next-turn sticky override, so this is never *applied* at `send_turn` time.
    model: Mutex<Option<(String, String)>>,
}

impl Inner {
    fn emit(&self, body: Value) {
        let frame = json!({
            "jsonrpc": "2.0",
            "method": "on_agent_event",
            "params": { "session_id": self.session_id, "event": pe::stamp(body) },
        });
        let _ = self.ide_tx.send(frame.to_string());
    }

    /// Send `req`, bounded by [`REQUEST_TIMEOUT`]. Returns the status and parsed JSON body (`Null`
    /// for a `204 No Content` — every mutating endpoint this driver calls except session-create
    /// uses it). A non-2xx status is NOT itself an `Err` here; callers decide how to react.
    async fn call(&self, req: reqwest::RequestBuilder) -> Result<(StatusCode, Value), DriverError> {
        // Log the outbound request before it is consumed by `send()`; `try_clone` fails only for
        // streaming bodies, which this driver never sends.
        if let Some(r) = req.try_clone().and_then(|r| r.build().ok()) {
            crate::debuglog::record(
                "sdk-opencode",
                "http_out",
                &json!({"method": r.method().as_str(), "url": r.url().as_str()}),
            );
        }
        let resp = tokio::time::timeout(REQUEST_TIMEOUT, req.send())
            .await
            .map_err(|_| DriverError::Timeout)?
            .map_err(|e| DriverError::Http(e.to_string()))?;
        let status = resp.status();
        let v = if status == StatusCode::NO_CONTENT {
            Value::Null
        } else {
            tokio::time::timeout(REQUEST_TIMEOUT, resp.json::<Value>())
                .await
                .map_err(|_| DriverError::Timeout)?
                .unwrap_or(Value::Null)
        };
        crate::debuglog::record(
            "sdk-opencode",
            "http_in",
            &json!({"status": status.as_u16(), "body": v}),
        );
        Ok((status, v))
    }
}

/// A driven opencode session. Cheaply cloneable via the inner `Arc`.
pub struct OpencodeDriver {
    inner: Arc<Inner>,
    child: Mutex<Option<Child>>,
    /// The SSE reader task, aborted explicitly on [`terminate`](Self::terminate) — not relied on
    /// to exit via connection death, so no background task outlives its driver.
    sse_task: Mutex<Option<JoinHandle<()>>>,
}

impl OpencodeDriver {
    /// Spawn `opencode serve` on a freshly-picked loopback port, wait for `/api/health`, then
    /// connect the SSE stream. The child is tracked for [`terminate`](Self::terminate)/drop.
    pub async fn spawn(
        session_id: String,
        cfg: SpawnCfg,
        ide_tx: mpsc::UnboundedSender<String>,
    ) -> Result<Arc<OpencodeDriver>, DriverError> {
        let port = pick_ephemeral_port().map_err(|e| DriverError::Spawn(e.to_string()))?;
        let mut cmd = Command::new(&cfg.binary);
        cmd.args(["serve", "--port", &port.to_string(), "--hostname", "127.0.0.1"]);
        if let Some(cwd) = &cfg.cwd {
            cmd.current_dir(cwd);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // Backstop against orphans, same stance as the codex driver. Unlike codex's stdio
            // pipe, a headless HTTP server has no stdin-EOF graceful-shutdown hook, so
            // `terminate()` below goes straight to SIGKILL rather than codex's close-then-wait.
            .kill_on_drop(true);
        let child = cmd.spawn().map_err(|e| DriverError::Spawn(e.to_string()))?;
        let base_url = format!("http://127.0.0.1:{port}");
        wait_for_health(&base_url).await?;
        let driver = Self::start(session_id, base_url, ide_tx).await?;
        *driver.child.lock().await = Some(child);
        Ok(driver)
    }

    /// Attach to an already-running opencode server (or mock) at `base_url` — the test seam.
    pub async fn attach(
        session_id: String,
        base_url: String,
        ide_tx: mpsc::UnboundedSender<String>,
    ) -> Result<Arc<OpencodeDriver>, DriverError> {
        Self::start(session_id, base_url, ide_tx).await
    }

    /// Shared by `spawn`/`attach`: build the HTTP client, open the `/api/event` SSE connection
    /// (awaiting response headers, so the subscription is registered before the caller proceeds
    /// to `create_session` — best-effort ordering against the `session.created` race, see module
    /// docs), and start the reader task.
    async fn start(
        session_id: String,
        base_url: String,
        ide_tx: mpsc::UnboundedSender<String>,
    ) -> Result<Arc<OpencodeDriver>, DriverError> {
        let http = reqwest::Client::builder()
            .build()
            .map_err(|e| DriverError::Http(e.to_string()))?;
        let events_url = format!("{base_url}/api/event");
        let resp = http
            .get(&events_url)
            .send()
            .await
            .map_err(|e| DriverError::Http(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(DriverError::Status(resp.status().as_u16(), "GET /api/event failed".into()));
        }
        let inner = Arc::new(Inner {
            session_id,
            base_url,
            http,
            ide_tx,
            oc_session_id: Mutex::new(None),
            model: Mutex::new(None),
        });
        let task = spawn_sse_reader(inner.clone(), resp);
        Ok(Arc::new(OpencodeDriver {
            inner,
            child: Mutex::new(None),
            sse_task: Mutex::new(Some(task)),
        }))
    }

    /// `POST /api/session` — the opencode analogue of codex's `thread/start`. `model`, if given,
    /// is set at creation (opencode's create body accepts it directly, no separate switch call
    /// needed); the response's `data` is returned verbatim (the caller extracts what it needs —
    /// `id`, `model`, …) mirroring how `CodexDriver::handshake` hands back the raw thread object.
    pub async fn create_session(
        &self,
        cwd: String,
        model: Option<(String, String)>,
    ) -> Result<Value, DriverError> {
        let mut body = json!({ "location": { "directory": cwd } });
        if let Some((provider_id, id)) = &model {
            body["model"] = json!({ "providerID": provider_id, "id": id });
        }
        let url = format!("{}/api/session", self.inner.base_url);
        let (status, v) = self.inner.call(self.inner.http.post(&url).json(&body)).await?;
        if !status.is_success() {
            return Err(DriverError::Status(status.as_u16(), v.to_string()));
        }
        let data = v
            .get("data")
            .ok_or_else(|| DriverError::Protocol("session create: missing data".into()))?;
        let oc_id = data
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| DriverError::Protocol("session create: missing data.id".into()))?
            .to_string();
        *self.inner.oc_session_id.lock().await = Some(oc_id);
        *self.inner.model.lock().await = model;
        Ok(v)
    }

    /// `POST /api/session/{id}/prompt` — durably admits the input and schedules the agent loop;
    /// the turn's activity streams back as `/api/event` notifications until the explicit
    /// done-signal (module docs). Returns the admitted-input object (`SessionInputAdmitted`,
    /// carrying the opencode message id under `id` — the turn-id analogue the caller surfaces).
    pub async fn send_turn(&self, text: &str) -> Result<Value, DriverError> {
        let sid = self.require_session().await?;
        let url = format!("{}/api/session/{sid}/prompt", self.inner.base_url);
        let body = json!({ "prompt": { "text": text } });
        let (status, v) = self.inner.call(self.inner.http.post(&url).json(&body)).await?;
        if !status.is_success() {
            return Err(DriverError::Status(status.as_u16(), v.to_string()));
        }
        Ok(v.get("data").cloned().unwrap_or(v))
    }

    /// `POST /api/session/{id}/model` — LIVE model switch (§5a), unlike codex's next-turn sticky
    /// override: this takes effect immediately, no waiting for the next prompt. `effort` is
    /// accepted for trait-signature parity with codex's driver but is currently a no-op — opencode
    /// exposes no equivalent reasoning-effort dial on this endpoint (an honest gap, not silently
    /// dropped: nothing claims the effort was applied). Returns `(previous_model, new_model)` as
    /// `"providerID/id"` strings.
    pub async fn set_model(
        &self,
        model: String,
        _effort: Option<String>,
    ) -> Result<(Option<String>, String), DriverError> {
        let (provider_id, id) = parse_model_ref(&model)
            .ok_or_else(|| DriverError::Protocol("model must be \"providerID/modelID\"".into()))?;
        let sid = self.require_session().await?;
        let url = format!("{}/api/session/{sid}/model", self.inner.base_url);
        let body = json!({ "model": { "providerID": provider_id, "id": id } });
        let (status, v) = self.inner.call(self.inner.http.post(&url).json(&body)).await?;
        if !status.is_success() {
            return Err(DriverError::Status(status.as_u16(), v.to_string()));
        }
        let mut guard = self.inner.model.lock().await;
        let previous = guard.take().map(|(p, i)| format!("{p}/{i}"));
        *guard = Some((provider_id, id));
        Ok((previous, model))
    }

    /// `POST /api/session/{id}/permission/{requestID}/reply` — answer a pending approval the
    /// human decided on. `request_id` is the opencode `per_...` id carried on the `request.opened`
    /// event ([`pe::normalize_opencode`]); unlike codex, no local pending-request bookkeeping is
    /// needed — REST addresses the request by id directly. The human's binary intent maps to
    /// `once`/`reject` ([`pe::opencode_approval_reply`]), never `always` (VC-AC-7: no silent
    /// broadening into a standing rule).
    pub async fn reply_approval(&self, request_id: &str, approved: bool) -> Result<(), DriverError> {
        let sid = self.require_session().await?;
        let url = format!("{}/api/session/{sid}/permission/{request_id}/reply", self.inner.base_url);
        let body = json!({ "reply": pe::opencode_approval_reply(approved) });
        let (status, v) = self.inner.call(self.inner.http.post(&url).json(&body)).await?;
        if !status.is_success() {
            return Err(DriverError::Status(status.as_u16(), v.to_string()));
        }
        Ok(())
    }

    /// `GET /api/model` — the live model catalog (§5a's transport-scoped G0 carve-out), the
    /// opencode analogue of `CodexDriver::model_list`.
    pub async fn model_list(&self) -> Result<Value, DriverError> {
        let url = format!("{}/api/model", self.inner.base_url);
        let (status, v) = self.inner.call(self.inner.http.get(&url)).await?;
        if !status.is_success() {
            return Err(DriverError::Status(status.as_u16(), v.to_string()));
        }
        Ok(v)
    }

    /// Interrupt any running turn (best-effort — a no-session driver is a no-op, mirroring
    /// `CodexDriver::interrupt`'s stance).
    pub async fn interrupt(&self) -> Result<(), DriverError> {
        let Some(sid) = self.inner.oc_session_id.lock().await.clone() else {
            return Ok(());
        };
        let url = format!("{}/api/session/{sid}/interrupt", self.inner.base_url);
        let _ = self.inner.call(self.inner.http.post(&url)).await;
        Ok(())
    }

    /// Terminate the session: best-effort interrupt, stop the SSE reader task, then kill the
    /// child process. No graceful-shutdown handshake (see [`spawn`](Self::spawn) doc note) —
    /// SIGKILL is the only path, same backstop `kill_on_drop` guarantees if this is never called.
    /// Idempotent.
    pub async fn terminate(&self) {
        let _ = self.interrupt().await;
        if let Some(task) = self.sse_task.lock().await.take() {
            task.abort();
        }
        if let Some(mut child) = self.child.lock().await.take() {
            let _ = child.start_kill();
            let _ = child.wait().await;
        }
    }

    async fn require_session(&self) -> Result<String, DriverError> {
        self.inner
            .oc_session_id
            .lock()
            .await
            .clone()
            .ok_or_else(|| DriverError::Protocol("no session (create_session not run)".into()))
    }
}

/// Bind loopback port 0 (OS-assigned free port) and immediately release it so `opencode serve`
/// can bind the same number. A known, accepted TOCTOU race (another process could grab the port
/// in between) — vanishingly rare on a local dev host and the same trade-off widely used for
/// "pick a free port" test/tooling code; `spawn`'s `wait_for_health` poll will simply fail loudly
/// (a clean `DriverError::Timeout`, never a silent hang) if it ever loses the race.
fn pick_ephemeral_port() -> std::io::Result<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    listener.local_addr().map(|a| a.port())
}

/// Poll `/api/health` until it answers 2xx or [`READY_TIMEOUT`] elapses — the explicit-signal
/// analogue of codex's `initialize` handshake, adapted to a boot-then-poll HTTP server instead of
/// a request/response handshake over a pipe that's inherently ready the moment it's writable.
async fn wait_for_health(base_url: &str) -> Result<(), DriverError> {
    let http = reqwest::Client::new();
    let url = format!("{base_url}/api/health");
    let deadline = tokio::time::Instant::now() + READY_TIMEOUT;
    loop {
        // Each poll is individually bounded, not just the overall deadline — a single hung
        // connect attempt (e.g. a loaded host scheduling the fresh process slowly) must not
        // stall the whole loop past the deadline check.
        let r = tokio::time::timeout(READY_POLL_INTERVAL.max(Duration::from_millis(500)), http.get(&url).send()).await;
        if let Ok(Ok(r)) = r
            && r.status().is_success()
        {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(DriverError::Timeout);
        }
        tokio::time::sleep(READY_POLL_INTERVAL).await;
    }
}

/// Minimal SSE line-buffer for opencode's `/api/event`: each event is one `data: {...}` line
/// followed by a blank line (occasional `: heartbeat` comment lines keep the connection alive) —
/// no multi-line `data:` continuations were observed live. Still byte-oriented and chunk-boundary
/// safe (a `\n` byte never falls inside a UTF-8 char), matching `gateway::StreamState`'s
/// discipline for the same reason: a read can split a line across two TCP chunks.
#[derive(Default)]
struct SseBuf {
    buf: Vec<u8>,
}

impl SseBuf {
    /// Feed a raw byte chunk. Returns the JSON text of every complete `data:` line this chunk
    /// completed; an incomplete trailing line is buffered for the next call.
    fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim();
            if let Some(data) = line.strip_prefix("data:") {
                out.push(data.trim().to_string());
            }
            // Blank lines (event boundary) and `:`-prefixed comment/heartbeat lines: no-op.
        }
        out
    }
}

/// Reader task: consumes the already-connected `/api/event` SSE body, normalizes every event that
/// belongs to this driver's opencode session, and pushes it to the IDE. No reconnect/gap-resync
/// (SDK-INTEGRATION-PLAN §7 S2 risk, accepted for this pass — "SSE gives no built-in gap-resync");
/// if the connection drops, the task simply ends. Aborted explicitly by
/// [`OpencodeDriver::terminate`], never relied on to exit only via process death.
fn spawn_sse_reader(inner: Arc<Inner>, resp: reqwest::Response) -> JoinHandle<()> {
    tokio::spawn(async move {
        use futures::StreamExt;
        let mut buf = SseBuf::default();
        let mut stream = resp.bytes_stream();
        while let Some(item) = stream.next().await {
            let Ok(bytes) = item else { break };
            for raw in buf.push(&bytes) {
                // Before the parse and before the session filter below: frames dropped for either
                // reason are precisely what a missed-completion investigation needs to see.
                crate::debuglog::record("sdk-opencode", "sse", &json!(raw));
                let Ok(v) = serde_json::from_str::<Value>(&raw) else { continue };
                let Some(kind) = v.get("type").and_then(Value::as_str).map(str::to_string) else {
                    continue;
                };
                // `session.idle` is the one V2Event variant whose schema carries its payload
                // under `properties` instead of `data` (bindings.rs doc comment).
                let d = if kind == "session.idle" {
                    v.get("properties").cloned().unwrap_or(json!({}))
                } else {
                    v.get("data").cloned().unwrap_or(json!({}))
                };
                let owned = inner.oc_session_id.lock().await.clone();
                let belongs = match (&owned, d.get("sessionID").and_then(Value::as_str)) {
                    (Some(want), Some(got)) => want == got,
                    // No session yet (or the event carries none) — nothing to attribute it to.
                    _ => false,
                };
                if !belongs {
                    continue;
                }
                if let Some(body) = pe::normalize_opencode(&kind, &d) {
                    inner.emit(body);
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_model_ref_splits_on_first_slash() {
        assert_eq!(
            parse_model_ref("zai-coding-plan/glm-5.2"),
            Some(("zai-coding-plan".to_string(), "glm-5.2".to_string()))
        );
        assert_eq!(parse_model_ref("no-slash"), None);
        assert_eq!(parse_model_ref("/missing-provider"), None);
        assert_eq!(parse_model_ref("missing-id/"), None);
    }

    #[test]
    fn sse_buf_yields_data_lines_and_ignores_comments_and_blanks() {
        let mut buf = SseBuf::default();
        let out = buf.push(b"data: {\"a\":1}\n\n: heartbeat\n\ndata: {\"b\":2}\n");
        assert_eq!(out, vec!["{\"a\":1}".to_string(), "{\"b\":2}".to_string()]);
    }

    #[test]
    fn sse_buf_survives_a_line_split_across_chunks() {
        let mut buf = SseBuf::default();
        assert!(buf.push(b"data: {\"a\"").is_empty());
        let out = buf.push(b":1}\n");
        assert_eq!(out, vec!["{\"a\":1}".to_string()]);
    }
}
