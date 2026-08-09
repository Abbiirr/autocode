//! codex `app-server` session driver — JSON-RPC 2.0 over stdio (SDK-INTEGRATION-PLAN §1b/§2a).
//!
//! Spawns `codex app-server` as a subprocess autocode owns, speaks the versioned app-server
//! protocol (pinned codex-cli 0.144.6, see [`crate::sdk::bindings`]), and drives one thread per
//! autocode session: `initialize` → `initialized` → `thread/start`, then `turn/start` per prompt.
//! Server→client notifications and approval requests are normalized (`provider_event`) and pushed
//! to the IDE as `on_agent_event` frames, identical in envelope to the agentd/PTY bridge.
//!
//! The protocol core is decoupled from process spawning ([`CodexDriver::from_io`]) so unit tests
//! drive it over in-memory duplex pipes with a mock app-server — no real codex, no network, no
//! subscription spend (tests/sdk_codex.rs).

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, mpsc, oneshot};

use super::provider_event as pe;

/// A single request waits this long for its correlated reply. Generous: `thread/start` can block
/// on codex booting MCP servers, and a `turn/start` reply itself is fast (the turn *runs* async
/// via notifications), but the initial `initialize` on a cold codex can take a beat.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Errors from the driver, mapped to JSON-RPC errors for the IDE by [`DriverError::rpc`].
#[derive(Debug)]
pub enum DriverError {
    /// `codex app-server` could not be spawned (binary missing, etc.).
    Spawn(String),
    /// The stdio pipe closed / codex exited mid-request.
    Closed,
    /// No reply within [`REQUEST_TIMEOUT`].
    Timeout,
    /// codex answered our request with a JSON-RPC `error`.
    Rpc(Value),
    /// A protocol expectation was violated (missing field in a reply we depend on).
    Protocol(String),
}

/// Not-configured / upstream error codes, aligned with the agentd bridge's range so the IDE
/// handles SDK and PTY transport errors uniformly.
pub const ERR_SDK_UPSTREAM: i64 = -32093;

impl DriverError {
    pub fn rpc(&self) -> (i64, String) {
        match self {
            DriverError::Spawn(m) => (ERR_SDK_UPSTREAM, format!("codex app-server spawn failed: {m}")),
            DriverError::Closed => (ERR_SDK_UPSTREAM, "codex app-server disconnected".into()),
            DriverError::Timeout => (ERR_SDK_UPSTREAM, "codex app-server request timed out".into()),
            DriverError::Rpc(v) => {
                let msg = v
                    .get("message")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| v.to_string());
                (ERR_SDK_UPSTREAM, format!("codex error: {msg}"))
            }
            DriverError::Protocol(m) => (ERR_SDK_UPSTREAM, format!("codex protocol: {m}")),
        }
    }
}

/// How to spawn a codex session.
pub struct SpawnCfg {
    pub binary: String,
    pub cwd: Option<PathBuf>,
    /// `-c key=value` config overrides passed on the command line (e.g. `sandbox_mode=...`).
    pub config_overrides: Vec<String>,
}

impl Default for SpawnCfg {
    fn default() -> Self {
        SpawnCfg { binary: "codex".into(), cwd: None, config_overrides: Vec::new() }
    }
}

/// The protocol machinery shared between the request path and the reader pump.
struct Inner {
    session_id: String,
    out: mpsc::UnboundedSender<String>,
    next_id: AtomicI64,
    pending: Mutex<HashMap<i64, oneshot::Sender<Result<Value, Value>>>>,
    ide_tx: mpsc::UnboundedSender<String>,
    /// codex thread id, set after `thread/start`.
    thread_id: Mutex<Option<String>>,
    /// Sticky per-turn model override (§5a). Applied to the next `turn/start`. `None` ⇒ codex default.
    model: Mutex<Option<String>>,
    /// Sticky reasoning effort override, applied alongside the model.
    effort: Mutex<Option<String>>,
    /// Pending server→client approval requests: our `request_id` → (raw JSON-RPC id, codex method),
    /// so `agent.approval` can answer the exact request with the right decision vocabulary (§5b).
    approvals: Mutex<HashMap<String, (Value, String)>>,
}

impl Inner {
    /// Serialize + enqueue one outbound frame; `Err` iff the writer task is gone (socket dead).
    fn write(&self, frame: Value) -> Result<(), DriverError> {
        crate::debuglog::record("sdk-codex", "rpc_out", &frame);
        self.out.send(frame.to_string()).map_err(|_| DriverError::Closed)
    }

    /// Send a JSON-RPC request and await its correlated reply.
    async fn request(&self, method: &str, params: Value) -> Result<Value, DriverError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        self.write(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))?;
        match tokio::time::timeout(REQUEST_TIMEOUT, rx).await {
            Ok(Ok(Ok(v))) => Ok(v),
            Ok(Ok(Err(e))) => Err(DriverError::Rpc(e)),
            Ok(Err(_)) => Err(DriverError::Closed),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                Err(DriverError::Timeout)
            }
        }
    }

    /// Send a client notification (no id, no reply expected).
    fn notify(&self, method: &str, params: Value) -> Result<(), DriverError> {
        self.write(json!({ "jsonrpc": "2.0", "method": method, "params": params }))
    }

    /// Push a normalized session event to the IDE, stamped SDK / provider-asserted.
    fn emit(&self, body: Value) {
        let frame = json!({
            "jsonrpc": "2.0",
            "method": "on_agent_event",
            "params": { "session_id": self.session_id, "event": pe::stamp(body) },
        });
        let _ = self.ide_tx.send(frame.to_string());
    }
}

/// A driven codex session. Cheaply cloneable via the inner `Arc`.
pub struct CodexDriver {
    inner: Arc<Inner>,
    child: Mutex<Option<Child>>,
    /// Fires to close the child's stdin (writer task drops it) so codex shuts down GRACEFULLY —
    /// on stdin EOF it exits in ~tens of ms and reaps its own MCP children, so nothing orphans.
    /// SIGKILL (`kill_on_drop` / `start_kill`) is only the backstop.
    shutdown: Mutex<Option<oneshot::Sender<()>>>,
}

impl CodexDriver {
    /// Spawn `codex app-server` and wire its stdio into the protocol core.
    pub async fn spawn(
        session_id: String,
        cfg: SpawnCfg,
        ide_tx: mpsc::UnboundedSender<String>,
    ) -> Result<Arc<CodexDriver>, DriverError> {
        let mut cmd = Command::new(&cfg.binary);
        cmd.arg("app-server");
        for kv in &cfg.config_overrides {
            cmd.arg("-c").arg(kv);
        }
        if let Some(cwd) = &cfg.cwd {
            cmd.current_dir(cwd);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            // Backstop against orphans: if the driver (and thus this Child handle) is dropped
            // without an explicit terminate, tokio SIGKILLs the codex process (§ live-proof:
            // "no orphan codex processes"). Explicit terminate is the graceful path.
            .kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| DriverError::Spawn(e.to_string()))?;
        let stdin = child.stdin.take().ok_or(DriverError::Closed)?;
        let stdout = child.stdout.take().ok_or(DriverError::Closed)?;
        let driver = CodexDriver::from_io(session_id, stdin, BufReader::new(stdout), ide_tx);
        *driver.child.lock().await = Some(child);
        Ok(driver)
    }

    /// Build a driver over arbitrary async IO. The spawn path passes child stdin/stdout; tests
    /// pass in-memory duplex halves so the protocol runs with no subprocess at all.
    pub fn from_io<W, R>(
        session_id: String,
        writer: W,
        reader: R,
        ide_tx: mpsc::UnboundedSender<String>,
    ) -> Arc<CodexDriver>
    where
        W: AsyncWrite + Unpin + Send + 'static,
        R: AsyncBufRead + Unpin + Send + 'static,
    {
        let (out_tx, out_rx) = mpsc::unbounded_channel::<String>();
        let inner = Arc::new(Inner {
            session_id,
            out: out_tx,
            next_id: AtomicI64::new(1),
            pending: Mutex::new(HashMap::new()),
            ide_tx,
            thread_id: Mutex::new(None),
            model: Mutex::new(None),
            effort: Mutex::new(None),
            approvals: Mutex::new(HashMap::new()),
        });
        let (shut_tx, shut_rx) = oneshot::channel();
        spawn_writer(writer, out_rx, shut_rx);
        spawn_reader(inner.clone(), reader);
        Arc::new(CodexDriver {
            inner,
            child: Mutex::new(None),
            shutdown: Mutex::new(Some(shut_tx)),
        })
    }

    /// The `initialize` → `initialized` → `thread/start` handshake. Stores the codex thread id and
    /// the sticky model/effort. Returns the created thread object.
    pub async fn handshake(
        &self,
        model: Option<String>,
        effort: Option<String>,
        approval_policy: Option<String>,
        sandbox: Option<Value>,
        cwd: Option<String>,
    ) -> Result<Value, DriverError> {
        self.inner
            .request(
                "initialize",
                json!({ "clientInfo": {
                    "name": "autocode",
                    "title": "autocode",
                    "version": env!("CARGO_PKG_VERSION"),
                }}),
            )
            .await?;
        self.inner.notify("initialized", json!({}))?;

        let mut params = json!({});
        if let Some(c) = cwd {
            params["cwd"] = json!(c);
        }
        if let Some(m) = &model {
            params["model"] = json!(m);
        }
        if let Some(ap) = approval_policy {
            params["approvalPolicy"] = json!(ap);
        }
        if let Some(sb) = sandbox {
            params["sandbox"] = sb;
        }
        let resp = self.inner.request("thread/start", params).await?;
        let tid = resp
            .get("thread")
            .and_then(|t| t.get("id"))
            .and_then(Value::as_str)
            .ok_or_else(|| DriverError::Protocol("thread/start missing thread.id".into()))?
            .to_string();
        *self.inner.thread_id.lock().await = Some(tid);
        *self.inner.model.lock().await = model;
        *self.inner.effort.lock().await = effort;
        Ok(resp.get("thread").cloned().unwrap_or(resp))
    }

    /// Start a turn for `text`, carrying the sticky model/effort overrides. The reply is the
    /// created `Turn`; the turn's activity streams as notifications until `turn/completed`.
    pub async fn send_turn(&self, text: &str) -> Result<Value, DriverError> {
        let thread_id = self
            .inner
            .thread_id
            .lock()
            .await
            .clone()
            .ok_or_else(|| DriverError::Protocol("no thread (handshake not run)".into()))?;
        let mut params = json!({
            "threadId": thread_id,
            "input": [{ "type": "text", "text": text }],
        });
        if let Some(m) = self.inner.model.lock().await.clone() {
            params["model"] = json!(m);
        }
        if let Some(e) = self.inner.effort.lock().await.clone() {
            params["effort"] = json!(e);
        }
        self.inner.request("turn/start", params).await
    }

    /// Set the sticky model (and optional effort) override, applied from the next `turn/start`
    /// (§5a — codex has no immediate live switch; the override is per-turn). Returns
    /// `(previous_model, new_model)`.
    pub async fn set_model(
        &self,
        model: String,
        effort: Option<String>,
    ) -> (Option<String>, String) {
        let mut guard = self.inner.model.lock().await;
        let prev = guard.clone();
        *guard = Some(model.clone());
        drop(guard);
        if let Some(e) = effort {
            *self.inner.effort.lock().await = Some(e);
        }
        (prev, model)
    }

    /// The live model catalog from `model/list` (§5a — the SDK transport's honest, authoritative
    /// model source, unlike PTY's static per-profile catalog).
    pub async fn model_list(&self) -> Result<Value, DriverError> {
        self.inner.request("model/list", json!({})).await
    }

    /// Answer a pending approval request the human decided on. Looks up the raw JSON-RPC id +
    /// method by `request_id`, maps the human decision to codex's per-kind decision vocabulary,
    /// and replies. The human's binary intent passes through untouched (VC-AC-7).
    pub async fn reply_approval(
        &self,
        request_id: &str,
        approved: bool,
    ) -> Result<(), DriverError> {
        let (raw_id, method) = self
            .inner
            .approvals
            .lock()
            .await
            .remove(request_id)
            .ok_or_else(|| DriverError::Protocol(format!("no pending approval {request_id}")))?;
        let result = pe::approval_reply(&method, approved);
        self.inner
            .write(json!({ "jsonrpc": "2.0", "id": raw_id, "result": result }))
    }

    /// Interrupt the running turn (best-effort — a no-thread session is a no-op).
    pub async fn interrupt(&self) -> Result<(), DriverError> {
        let Some(thread_id) = self.inner.thread_id.lock().await.clone() else {
            return Ok(());
        };
        self.inner
            .request("turn/interrupt", json!({ "threadId": thread_id }))
            .await
            .map(|_| ())
    }

    /// Terminate the session cleanly: interrupt any running turn, close stdin so codex exits
    /// gracefully (reaping its own children), and reap it. SIGKILL only if it does not exit
    /// promptly. Idempotent.
    pub async fn terminate(&self) {
        let _ = self.interrupt().await;
        // Close stdin → codex sees EOF → graceful exit (verified ~0.06s, MCP children reaped).
        if let Some(tx) = self.shutdown.lock().await.take() {
            let _ = tx.send(());
        }
        if let Some(mut child) = self.child.lock().await.take() {
            match tokio::time::timeout(Duration::from_secs(3), child.wait()).await {
                Ok(_) => {}
                // Did not exit on EOF in time — SIGKILL backstop.
                Err(_) => {
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                }
            }
        }
    }
}

/// Writer task: drains serialized frames to the server, newline-delimited. Exits (dropping the
/// writer, i.e. closing the child's stdin) on `shutdown` or when the send side closes.
fn spawn_writer<W>(
    mut writer: W,
    mut out_rx: mpsc::UnboundedReceiver<String>,
    mut shutdown: oneshot::Receiver<()>,
) where
    W: AsyncWrite + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        loop {
            let line = tokio::select! {
                _ = &mut shutdown => break,
                msg = out_rx.recv() => match msg {
                    Some(l) => l,
                    None => break,
                },
            };
            if writer.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            if writer.write_all(b"\n").await.is_err() {
                break;
            }
            if writer.flush().await.is_err() {
                break;
            }
        }
        // Dropping `writer` here closes the child's stdin → codex sees EOF → graceful exit.
    });
}

/// Reader task: one JSON object per line. Correlates responses by id, forwards notifications and
/// approval requests to the IDE as normalized `on_agent_event` frames.
fn spawn_reader<R>(inner: Arc<Inner>, reader: R)
where
    R: AsyncBufRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = reader.lines();
        while let Ok(Some(line)) = lines.next_line().await {
            // Logged BEFORE the parse: a frame we cannot parse is exactly the integration bug
            // worth having on disk, and the `continue` below would otherwise discard it silently.
            crate::debuglog::record("sdk-codex", "rpc_in", &json!(line));
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let has_method = v.get("method").and_then(Value::as_str).is_some();
            let has_id = v.get("id").map(|i| !i.is_null()).unwrap_or(false);
            match (has_method, has_id) {
                // Server→client REQUEST (approval / user-input): method + id, expects our reply.
                (true, true) => {
                    let method = v.get("method").and_then(Value::as_str).unwrap_or("");
                    let raw_id = v.get("id").cloned().unwrap_or(Value::Null);
                    let params = v.get("params").cloned().unwrap_or(json!({}));
                    let request_id = id_key(&raw_id);
                    inner
                        .approvals
                        .lock()
                        .await
                        .insert(request_id.clone(), (raw_id, method.to_string()));
                    inner.emit(pe::normalize_request(method, &request_id, &params));
                }
                // NOTIFICATION: method, no id.
                (true, false) => {
                    let method = v.get("method").and_then(Value::as_str).unwrap_or("");
                    let params = v.get("params").cloned().unwrap_or(json!({}));
                    if let Some(body) = pe::normalize_notification(method, &params) {
                        inner.emit(body);
                    }
                }
                // RESPONSE to one of our requests: id, no method.
                (false, true) => {
                    if let Some(id) = v.get("id").and_then(Value::as_i64) {
                        if let Some(tx) = inner.pending.lock().await.remove(&id) {
                            let payload = if let Some(err) = v.get("error") {
                                Err(err.clone())
                            } else {
                                Ok(v.get("result").cloned().unwrap_or(Value::Null))
                            };
                            let _ = tx.send(payload);
                        }
                    }
                }
                (false, false) => {}
            }
        }
        // Stream closed: fail every in-flight request so callers unblock instead of hanging.
        inner.pending.lock().await.clear();
    });
}

/// A stable string key for a JSON-RPC id (int or string), used to correlate approval replies.
fn id_key(id: &Value) -> String {
    match id {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}
