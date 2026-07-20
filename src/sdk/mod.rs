//! `src/sdk/` — the SDK/RPC transport layer for `autocode serve` (SDK-INTEGRATION-PLAN §3).
//!
//! A **sibling to the agentd/PTY bridge**, not an extension of it: SDK-adopted harnesses (codex
//! in S1) are driven through their own non-TUI protocol but surfaced on the *same* `agent.*`
//! JSON-RPC methods and the *same* `on_agent_event` envelope the IDE already speaks. The only new
//! signals are `transport:"sdk"` on the session and `evidence:"provider-asserted"` on every event
//! (`provider_event::stamp`). fclawd/agentd stay pure (§1d) — this module has no dependency edge
//! into them, and the `agent.*` dispatch simply forks to whichever transport owns the session.
//!
//! S1 ships the codex `app-server` driver. S2 (opencode) slots in beside `codex_appserver` behind
//! the same [`SdkRegistry`] without touching the IDE contract: every session-scoped `agent.*`
//! method dispatches through the provider-agnostic [`SdkDriver`] trait, so `dispatch` below has
//! exactly one code path regardless of which provider created the session.

pub mod bindings;
pub mod codex_appserver;
pub mod opencode_server;
pub mod provider_event;

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc};
use ulid::Ulid;

use codex_appserver::{CodexDriver, SpawnCfg};
use opencode_server::OpencodeDriver;

const ERR_UNKNOWN: i64 = -32092;
const ERR_UNSUPPORTED: i64 = -32097;

/// The provider-agnostic surface [`SdkRegistry::dispatch`] drives every SDK session through,
/// regardless of transport (codex JSON-RPC vs opencode REST). Each method's error type is the
/// already-RPC-shaped `(code, message)` pair (not each driver's own richer `DriverError`) — the
/// trait's whole job is to erase that per-provider difference at exactly one seam, so nothing
/// upstream of it needs to know two provider protocols exist. `agent.create` is deliberately NOT
/// part of this trait: creation is inherently provider-specific (spawn shape, handshake, session
/// body), so [`SdkRegistry::create`] branches on `provider` directly instead of pretending
/// creation is uniform.
#[async_trait]
trait SdkDriver: Send + Sync {
    async fn send_turn(&self, text: &str) -> Result<Value, (i64, String)>;
    async fn set_model(
        &self,
        model: String,
        effort: Option<String>,
    ) -> Result<(Option<String>, String), (i64, String)>;
    async fn reply_approval(&self, request_id: &str, approved: bool) -> Result<(), (i64, String)>;
    async fn terminate(&self);
}

#[async_trait]
impl SdkDriver for CodexDriver {
    async fn send_turn(&self, text: &str) -> Result<Value, (i64, String)> {
        CodexDriver::send_turn(self, text).await.map_err(|e| e.rpc())
    }
    async fn set_model(
        &self,
        model: String,
        effort: Option<String>,
    ) -> Result<(Option<String>, String), (i64, String)> {
        // codex's own `set_model` is infallible (a sticky local override, applied at the next
        // `turn/start` — no upstream round-trip to fail); wrap for the trait's uniform Result.
        Ok(CodexDriver::set_model(self, model, effort).await)
    }
    async fn reply_approval(&self, request_id: &str, approved: bool) -> Result<(), (i64, String)> {
        CodexDriver::reply_approval(self, request_id, approved).await.map_err(|e| e.rpc())
    }
    async fn terminate(&self) {
        CodexDriver::terminate(self).await
    }
}

#[async_trait]
impl SdkDriver for OpencodeDriver {
    async fn send_turn(&self, text: &str) -> Result<Value, (i64, String)> {
        OpencodeDriver::send_turn(self, text).await.map_err(|e| e.rpc())
    }
    async fn set_model(
        &self,
        model: String,
        effort: Option<String>,
    ) -> Result<(Option<String>, String), (i64, String)> {
        OpencodeDriver::set_model(self, model, effort).await.map_err(|e| e.rpc())
    }
    async fn reply_approval(&self, request_id: &str, approved: bool) -> Result<(), (i64, String)> {
        OpencodeDriver::reply_approval(self, request_id, approved).await.map_err(|e| e.rpc())
    }
    async fn terminate(&self) {
        OpencodeDriver::terminate(self).await
    }
}

/// Per-IDE-connection registry of live SDK sessions. Mirrors the agentd `AgentBridge` lifetime:
/// created lazily-free in `conn()`, dropped when the IDE socket closes — at which point every
/// codex/opencode child is SIGKILLed by `kill_on_drop`, so no session outlives its connection (no
/// orphans).
pub struct SdkRegistry {
    ide_tx: mpsc::UnboundedSender<String>,
    sessions: Mutex<std::collections::HashMap<String, Arc<dyn SdkDriver>>>,
}

impl SdkRegistry {
    pub fn new(ide_tx: mpsc::UnboundedSender<String>) -> Self {
        SdkRegistry { ide_tx, sessions: Mutex::new(std::collections::HashMap::new()) }
    }

    /// True iff `p` selects the SDK transport (the `agent.create` fork indicator, §3).
    pub fn is_sdk_create(p: &Value) -> bool {
        p.get("transport").and_then(Value::as_str) == Some("sdk")
    }

    /// True iff this registry owns `session_id` (routes session-scoped `agent.*` to the SDK path).
    pub async fn owns(&self, session_id: &str) -> bool {
        !session_id.is_empty() && self.sessions.lock().await.contains_key(session_id)
    }

    /// The codex binary to spawn: `AUTOCODE_CODEX_BIN` override, else `codex` on `PATH`.
    fn codex_binary() -> String {
        std::env::var("AUTOCODE_CODEX_BIN").unwrap_or_else(|_| "codex".to_string())
    }

    /// The opencode binary to spawn: `AUTOCODE_OPENCODE_BIN` override, else `opencode` on `PATH`.
    fn opencode_binary() -> String {
        std::env::var("AUTOCODE_OPENCODE_BIN").unwrap_or_else(|_| "opencode".to_string())
    }

    /// `cwd`: an explicit absolute existing dir, else the serve workspace (open-folder trust
    /// category — the human is acting on their own machine, same as agentd multi-repo). Shared by
    /// both provider create paths.
    fn resolve_cwd(p: &Value, workspace: &Path) -> String {
        p.get("cwd")
            .or_else(|| p.get("repo"))
            .and_then(Value::as_str)
            .filter(|r| {
                let path = Path::new(r);
                path.is_absolute() && path.is_dir()
            })
            .map(str::to_string)
            .unwrap_or_else(|| workspace.display().to_string())
    }

    /// `agent.create` for an SDK session. S2 supports `provider:"codex"` and `provider:"opencode"`
    /// — creation is inherently provider-specific (spawn shape, handshake, session body), so this
    /// dispatches to one of two create paths rather than pretending it's uniform; everything after
    /// creation (`dispatch`, below) IS uniform via [`SdkDriver`].
    pub async fn create(
        &self,
        tx: &mpsc::UnboundedSender<String>,
        id: Option<Value>,
        p: &Value,
        workspace: &Path,
    ) {
        let provider = p.get("provider").and_then(Value::as_str).unwrap_or("codex");
        match provider {
            "codex" => self.create_codex(tx, id, p, workspace).await,
            "opencode" => self.create_opencode(tx, id, p, workspace).await,
            other => respond_err(
                tx,
                id,
                ERR_UNSUPPORTED,
                &format!("sdk provider not supported: {other} (codex, opencode)"),
            ),
        }
    }

    /// Spawns `codex app-server`, runs the handshake, registers the driver, and returns a session
    /// object shaped like the agentd sessions the IDE already renders — plus `transport:"sdk"`.
    async fn create_codex(
        &self,
        tx: &mpsc::UnboundedSender<String>,
        id: Option<Value>,
        p: &Value,
        workspace: &Path,
    ) {
        let cwd = Self::resolve_cwd(p, workspace);
        let model = p.get("model").and_then(Value::as_str).map(str::to_string);
        let effort = p.get("effort").and_then(Value::as_str).map(str::to_string);
        let approval_policy =
            p.get("approval_policy").and_then(Value::as_str).map(str::to_string);
        let sandbox = p.get("sandbox").cloned().filter(|v| !v.is_null());
        let config_overrides: Vec<String> = p
            .get("config")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default();

        let session_id = Ulid::new().to_string();
        let cfg = SpawnCfg {
            binary: Self::codex_binary(),
            cwd: Some(std::path::PathBuf::from(&cwd)),
            config_overrides,
        };

        let driver = match CodexDriver::spawn(session_id.clone(), cfg, self.ide_tx.clone()).await {
            Ok(d) => d,
            Err(e) => {
                let (code, msg) = e.rpc();
                return respond_err(tx, id, code, &msg);
            }
        };
        let thread = match driver
            .handshake(model.clone(), effort, approval_policy, sandbox, Some(cwd.clone()))
            .await
        {
            Ok(t) => t,
            Err(e) => {
                driver.terminate().await;
                let (code, msg) = e.rpc();
                return respond_err(tx, id, code, &msg);
            }
        };
        let thread_id = thread.get("id").cloned().unwrap_or(Value::Null);
        // Prefer codex's resolved model (thread echoes the effective one) over the requested id.
        let resolved_model = thread
            .get("model")
            .cloned()
            .or_else(|| model.clone().map(Value::from))
            .unwrap_or(Value::Null);

        self.sessions.lock().await.insert(session_id.clone(), driver);

        let session = json!({
            "session_id": session_id,
            "transport": "sdk",
            "provider": "codex",
            "profile": "sdk-codex",
            "model": resolved_model,
            "thread_id": thread_id,
            "cwd": cwd,
            "alive": true,
            "state": "idle",
            "last_sequence": 0,
        });
        respond(tx, id, json!({ "session": session }));
    }

    /// Spawns `opencode serve`, creates one `POST /api/session`, registers the driver, and returns
    /// a session object shaped identically to the codex path (same envelope, `provider:"opencode"`
    /// / `profile:"sdk-opencode"` instead). `model`, when given, must be `"providerID/modelID"`
    /// (SDK-INTEGRATION-PLAN §5a — e.g. `"zai-coding-plan/glm-5.2"`) — a malformed ref is refused
    /// before any process is spawned, not silently dropped to opencode's default model.
    async fn create_opencode(
        &self,
        tx: &mpsc::UnboundedSender<String>,
        id: Option<Value>,
        p: &Value,
        workspace: &Path,
    ) {
        let cwd = Self::resolve_cwd(p, workspace);
        let model = match p.get("model").and_then(Value::as_str) {
            None => None,
            Some(s) => match opencode_server::parse_model_ref(s) {
                Some(m) => Some(m),
                None => {
                    return respond_err(
                        tx,
                        id,
                        ERR_UNKNOWN,
                        "opencode model must be \"providerID/modelID\" (e.g. zai-coding-plan/glm-5.2)",
                    );
                }
            },
        };

        let session_id = Ulid::new().to_string();
        let cfg = opencode_server::SpawnCfg {
            binary: Self::opencode_binary(),
            cwd: Some(std::path::PathBuf::from(&cwd)),
        };

        let driver = match OpencodeDriver::spawn(session_id.clone(), cfg, self.ide_tx.clone()).await {
            Ok(d) => d,
            Err(e) => {
                let (code, msg) = e.rpc();
                return respond_err(tx, id, code, &msg);
            }
        };
        let created = match driver.create_session(cwd.clone(), model.clone()).await {
            Ok(v) => v,
            Err(e) => {
                driver.terminate().await;
                let (code, msg) = e.rpc();
                return respond_err(tx, id, code, &msg);
            }
        };
        let data = created.get("data").cloned().unwrap_or(Value::Null);
        let oc_session_id = data.get("id").cloned().unwrap_or(Value::Null);
        // Prefer opencode's resolved model (the create response echoes the effective one) over the
        // requested ref — same "trust the provider's own echo" stance as the codex path.
        let resolved_model = data
            .get("model")
            .and_then(provider_event::model_ref_to_string)
            .or_else(|| model.as_ref().map(|(pid, mid)| format!("{pid}/{mid}")));

        self.sessions.lock().await.insert(session_id.clone(), driver);

        let session = json!({
            "session_id": session_id,
            "transport": "sdk",
            "provider": "opencode",
            "profile": "sdk-opencode",
            "model": resolved_model,
            "oc_session_id": oc_session_id,
            "cwd": cwd,
            "alive": true,
            "state": "idle",
            "last_sequence": 0,
        });
        respond(tx, id, json!({ "session": session }));
    }

    /// Route a session-scoped `agent.*` method to the owning driver. Only reached when
    /// [`owns`](Self::owns) is true for `p.session_id`.
    pub async fn dispatch(
        &self,
        tx: &mpsc::UnboundedSender<String>,
        id: Option<Value>,
        method: &str,
        p: &Value,
    ) {
        let session_id = p.get("session_id").and_then(Value::as_str).unwrap_or("").to_string();
        let Some(driver) = self.sessions.lock().await.get(&session_id).cloned() else {
            return respond_err(tx, id, ERR_UNKNOWN, "unknown sdk session");
        };
        match method {
            "agent.input" => {
                let text = p.get("text").and_then(Value::as_str).unwrap_or("");
                match driver.send_turn(text).await {
                    Ok(turn) => {
                        let turn_id = turn
                            .get("turn")
                            .and_then(|t| t.get("id"))
                            .or_else(|| turn.get("id"))
                            .cloned()
                            .unwrap_or(Value::Null);
                        respond(tx, id, json!({ "accepted": true, "turn_id": turn_id }));
                    }
                    Err((code, msg)) => respond_err(tx, id, code, &msg),
                }
            }
            "agent.model.change" => {
                let Some(model) = p.get("model").and_then(Value::as_str) else {
                    return respond_err(tx, id, ERR_UNKNOWN, "agent.model.change needs model");
                };
                let effort = p.get("effort").and_then(Value::as_str).map(str::to_string);
                match driver.set_model(model.to_string(), effort).await {
                    Ok((previous, model)) => {
                        // Emit the same `session.model.changed` the IDE consumes for native/PTY
                        // sessions, marked SDK / provider-asserted like every other SDK event.
                        let ev = provider_event::stamp(json!({
                            "type": "session.model.changed",
                            "model": model,
                            "previous_model": previous,
                        }));
                        notify(
                            &self.ide_tx,
                            "on_agent_event",
                            json!({ "session_id": session_id, "event": ev }),
                        );
                        respond(tx, id, json!({ "model": model, "previous_model": previous }));
                    }
                    Err((code, msg)) => respond_err(tx, id, code, &msg),
                }
            }
            "agent.approval" => {
                let Some(request_id) = p.get("request_id").and_then(Value::as_str) else {
                    return respond_err(tx, id, ERR_UNKNOWN, "agent.approval needs request_id");
                };
                let approved = p.get("decision").and_then(Value::as_str) == Some("approved");
                match driver.reply_approval(request_id, approved).await {
                    Ok(()) => respond(tx, id, json!({ "accepted": true })),
                    Err((code, msg)) => respond_err(tx, id, code, &msg),
                }
            }
            "agent.terminate" => {
                let driver = self.sessions.lock().await.remove(&session_id);
                if let Some(d) = driver {
                    d.terminate().await;
                }
                respond(tx, id, json!({ "accepted": true }));
            }
            // PTY-only affordances (keystroke injection, resize, TUI diff pull) have no meaning on
            // the structured SDK transport — refuse honestly rather than pretend.
            other => respond_err(
                tx,
                id,
                ERR_UNSUPPORTED,
                &format!("{other} not supported on sdk transport"),
            ),
        }
    }
}

fn respond(tx: &mpsc::UnboundedSender<String>, id: Option<Value>, result: Value) {
    let Some(id) = id else { return };
    let _ = tx.send(json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string());
}

fn respond_err(tx: &mpsc::UnboundedSender<String>, id: Option<Value>, code: i64, msg: &str) {
    let Some(id) = id else { return };
    let _ = tx.send(
        json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": msg } })
            .to_string(),
    );
}

fn notify(tx: &mpsc::UnboundedSender<String>, method: &str, params: Value) {
    let _ = tx.send(json!({ "jsonrpc": "2.0", "method": method, "params": params }).to_string());
}
