//! agentd bridge — the `agent.*` proxy for `autocode serve`.
//!
//! The IDE keeps its single autocode WebSocket; this module proxies the `agent.*` JSON-RPC
//! methods to a separately running agentd daemon (the fclawd agent-tui-harness control plane)
//! over an OUTBOUND WebSocket client with bearer-token auth. One upstream agentd connection is
//! opened PER IDE client connection, lazily on the first `agent.*` call, and dropped when the
//! IDE socket closes (the [`AgentBridge`] holding it is per-connection).
//!
//! The wire protocol is agentd's own: one JSON object per text frame, request/response correlated
//! by a `req_id` we generate; upstream `{kind:"event", session_id, event}` frames are pushed to
//! the IDE verbatim as `on_agent_event` notifications. See `IDE/PROTOCOL.md` (External agents).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc, oneshot};
use ulid::Ulid;

/// Not-configured / upstream error codes surfaced to the IDE as JSON-RPC errors.
pub const ERR_AGENT_NOT_CONFIGURED: i64 = -32094;
pub const ERR_AGENT_UPSTREAM: i64 = -32093;

/// A single upstream request may wait this long for its correlated reply before failing.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Where the agentd daemon lives and how to authenticate. Both must be set for the bridge to be
/// "configured"; when unset every `agent.*` method returns `-32094 agentd not configured`.
#[derive(Clone, Default)]
pub struct AgentConfig {
    pub url: Option<String>,
    pub token_file: Option<PathBuf>,
}

impl AgentConfig {
    pub fn configured(&self) -> bool {
        self.url.is_some() && self.token_file.is_some()
    }
}

/// Errors from the bridge, mapped to JSON-RPC errors by [`AgentError::rpc`].
pub enum AgentError {
    NotConfigured,
    /// Could not reach / authenticate to the daemon.
    Connect(String),
    /// The upstream socket died (or died mid-request).
    Disconnected,
    /// No reply within [`REQUEST_TIMEOUT`].
    Timeout,
    /// An `{kind:"error", code, message}` frame from agentd.
    Upstream { code: String, message: String },
}

impl AgentError {
    /// (json-rpc code, message) for `respond_err`.
    pub fn rpc(&self) -> (i64, String) {
        match self {
            AgentError::NotConfigured => {
                (ERR_AGENT_NOT_CONFIGURED, "agentd not configured".into())
            }
            AgentError::Connect(m) => (ERR_AGENT_UPSTREAM, format!("agentd connect failed: {m}")),
            AgentError::Disconnected => (ERR_AGENT_UPSTREAM, "agentd disconnected".into()),
            AgentError::Timeout => (ERR_AGENT_UPSTREAM, "agentd request timed out".into()),
            AgentError::Upstream { code, message } => {
                (ERR_AGENT_UPSTREAM, format!("{code}: {message}"))
            }
        }
    }
}

/// A live upstream connection: a writer channel, the pending-reply table (keyed by our `req_id`),
/// and a liveness flag the reader clears when the socket dies.
struct Upstream {
    out: mpsc::UnboundedSender<String>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>,
    alive: Arc<AtomicBool>,
}

impl Upstream {
    /// Send one request frame (we stamp `req_id`), await the correlated reply. An `{kind:"error"}`
    /// reply becomes [`AgentError::Upstream`]; anything else is returned verbatim.
    async fn request(&self, mut frame: Value) -> Result<Value, AgentError> {
        let req_id = Ulid::new().to_string();
        frame["req_id"] = json!(req_id);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(req_id.clone(), tx);
        if self.out.send(frame.to_string()).is_err() {
            self.pending.lock().await.remove(&req_id);
            return Err(AgentError::Disconnected);
        }
        match tokio::time::timeout(REQUEST_TIMEOUT, rx).await {
            Ok(Ok(v)) => {
                if v.get("kind").and_then(Value::as_str) == Some("error") {
                    Err(AgentError::Upstream {
                        code: v
                            .get("code")
                            .and_then(Value::as_str)
                            .unwrap_or("error")
                            .to_string(),
                        message: v
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    })
                } else {
                    Ok(v)
                }
            }
            // Sender dropped ⇒ the reader cleared the pending table on socket death.
            Ok(Err(_)) => Err(AgentError::Disconnected),
            Err(_) => {
                self.pending.lock().await.remove(&req_id);
                Err(AgentError::Timeout)
            }
        }
    }
}

/// Per-IDE-connection bridge. Holds the config and (lazily) the one upstream connection; the IDE's
/// notification sink is used to push `on_agent_event` / `on_agent_state`.
pub struct AgentBridge {
    cfg: AgentConfig,
    ide_tx: mpsc::UnboundedSender<String>,
    upstream: Mutex<Option<Arc<Upstream>>>,
}

impl AgentBridge {
    pub fn new(cfg: AgentConfig, ide_tx: mpsc::UnboundedSender<String>) -> Self {
        AgentBridge {
            cfg,
            ide_tx,
            upstream: Mutex::new(None),
        }
    }

    /// `(configured, connected)` for `agent.status` — never triggers a connect.
    pub async fn status(&self) -> (bool, bool) {
        let connected = self
            .upstream
            .lock()
            .await
            .as_ref()
            .map(|u| u.alive.load(Ordering::SeqCst))
            .unwrap_or(false);
        (self.cfg.configured(), connected)
    }

    /// Proxy one request frame to agentd, connecting lazily and reconnecting if the last upstream
    /// died. The returned `Value` is the raw reply frame (kind/req_id intact).
    pub async fn request(&self, frame: Value) -> Result<Value, AgentError> {
        self.ensure().await?.request(frame).await
    }

    /// A live upstream, reusing the existing one when it is still alive.
    async fn ensure(&self) -> Result<Arc<Upstream>, AgentError> {
        if !self.cfg.configured() {
            return Err(AgentError::NotConfigured);
        }
        let mut guard = self.upstream.lock().await;
        if let Some(u) = guard.as_ref() {
            if u.alive.load(Ordering::SeqCst) {
                return Ok(u.clone());
            }
        }
        let u = connect(&self.cfg, self.ide_tx.clone()).await?;
        *guard = Some(u.clone());
        Ok(u)
    }
}

/// Open the outbound WS, read the 0600 token file at connect time (trimmed), and spawn the reader
/// and writer tasks. Loopback `ws://` only — no TLS.
async fn connect(
    cfg: &AgentConfig,
    ide_tx: mpsc::UnboundedSender<String>,
) -> Result<Arc<Upstream>, AgentError> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    let url = cfg.url.as_ref().ok_or(AgentError::NotConfigured)?;
    let token_file = cfg.token_file.as_ref().ok_or(AgentError::NotConfigured)?;
    let token = std::fs::read_to_string(token_file)
        .map_err(|e| AgentError::Connect(format!("token file: {e}")))?
        .trim()
        .to_string();

    let mut req = url
        .as_str()
        .into_client_request()
        .map_err(|e| AgentError::Connect(e.to_string()))?;
    let bearer = format!("Bearer {token}")
        .parse()
        .map_err(|_| AgentError::Connect("bad token (not a valid header value)".into()))?;
    req.headers_mut().insert("Authorization", bearer);

    let (ws, _resp) = tokio_tungstenite::connect_async(req)
        .await
        .map_err(|e| AgentError::Connect(e.to_string()))?;

    // Loopback proxy hop: Nagle + delayed-ACK on this socket adds a flat ~30ms to every
    // request/event frame (measured in bench/agent-bridge); disable coalescing.
    if let tokio_tungstenite::MaybeTlsStream::Plain(tcp) = ws.get_ref() {
        let _ = tcp.set_nodelay(true);
    }

    use futures::StreamExt;
    let (mut sink, mut stream) = ws.split();

    let pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let alive = Arc::new(AtomicBool::new(true));

    // Writer: drains our outbound frames to the upstream sink.
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        use futures::SinkExt;
        use tokio_tungstenite::tungstenite::Message;
        while let Some(s) = out_rx.recv().await {
            if sink.send(Message::Text(s.into())).await.is_err() {
                break;
            }
        }
    });

    // Reader: correlates replies by req_id, forwards `event` frames to the IDE, and on socket death
    // clears the pending table (failing in-flight requests) and notifies the IDE `connected:false`.
    let r_pending = pending.clone();
    let r_alive = alive.clone();
    tokio::spawn(async move {
        use tokio_tungstenite::tungstenite::Message;
        while let Some(Ok(msg)) = stream.next().await {
            let Message::Text(text) = msg else { continue };
            let Ok(v) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            match v.get("kind").and_then(Value::as_str) {
                // All sessions on this connection are forwarded; the IDE filters by session_id.
                Some("event") => notify(
                    &ide_tx,
                    "on_agent_event",
                    json!({
                        "session_id": v.get("session_id").cloned().unwrap_or(Value::Null),
                        "event": v.get("event").cloned().unwrap_or(Value::Null),
                    }),
                ),
                // Unsolicited registry lifecycle broadcasts: a session created/removed ANYWHERE (by
                // another client or the CLI). Surfaced to the IDE as `on_agent_session` so a running
                // UI reconciles live without polling. No req_id — never a correlated reply.
                Some("session.created") => notify(
                    &ide_tx,
                    "on_agent_session",
                    json!({
                        "action": "created",
                        "session": v.get("session").cloned().unwrap_or(Value::Null),
                    }),
                ),
                Some("session.removed") => notify(
                    &ide_tx,
                    "on_agent_session",
                    json!({
                        "action": "removed",
                        "session_id": v.get("session_id").cloned().unwrap_or(Value::Null),
                    }),
                ),
                // hello / pong / detached and any other correlated reply.
                _ => {
                    if let Some(req_id) = v.get("req_id").and_then(Value::as_str) {
                        if let Some(w) = r_pending.lock().await.remove(req_id) {
                            let _ = w.send(v);
                        }
                    }
                    // No req_id (e.g. the `hello` greeting) ⇒ nothing to correlate; ignore.
                }
            }
        }
        // Socket died: mark dead, fail in-flight requests, tell the IDE. The next agent.* call
        // reconnects lazily via ensure().
        r_alive.store(false, Ordering::SeqCst);
        r_pending.lock().await.clear();
        notify(&ide_tx, "on_agent_state", json!({ "connected": false }));
    });

    Ok(Arc::new(Upstream {
        out: out_tx,
        pending,
        alive,
    }))
}

/// A JSON-RPC notification onto the IDE sink (same envelope as `server::notify`).
fn notify(tx: &mpsc::UnboundedSender<String>, method: &str, params: Value) {
    let _ = tx.send(json!({ "jsonrpc": "2.0", "method": method, "params": params }).to_string());
}

/// Compose an agentd `command` frame: the fixed identity fields (fresh ULID ids, `origin:"human"`)
/// merged with the per-command `extra` object.
pub fn command_frame(cmd_type: &str, session_id: &str, extra: Value) -> Value {
    let mut command = json!({
        "type": cmd_type,
        "command_id": Ulid::new().to_string(),
        "idempotency_id": Ulid::new().to_string(),
        "session_id": session_id,
        "origin": "human",
    });
    if let (Some(cobj), Some(eobj)) = (command.as_object_mut(), extra.as_object()) {
        for (k, v) in eobj {
            cobj.insert(k.clone(), v.clone());
        }
    }
    json!({ "kind": "command", "command": command })
}
