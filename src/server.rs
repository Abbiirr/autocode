//! `autocode serve` — the IDE bridge: JSON-RPC 2.0 over WebSocket at `/ws`, static IDE
//! bundle at `/`. The contract is `IDE/PROTOCOL.md`. The UI is a projection of the kernel
//! event stream (each session's `broadcast` tap forwarded as `on_event`); approvals route
//! through `review::resolve`, so maker/checker (VC-AC-7) holds on the live path too.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use auto_events::event::{EffectId, ToolCallId};
use axum::Router;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::IntoResponse;
use axum::routing::any;
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc};
use ulid::Ulid;

use crate::agent::{Agent, Profile, RunReport};
use crate::agentd::{AgentBridge, AgentConfig, ERR_AGENT_UPSTREAM, command_frame};
use crate::config::Config;
use crate::exec::walk_dir;
use crate::gateway::{Gateway, Msg};
use crate::review;
use crate::sdk::SdkRegistry;

const ERR_SELF_APPROVAL: i64 = -32090;
const ERR_PATH: i64 = -32091;
const ERR_UNKNOWN: i64 = -32092;
/// `git.pr_create` when the `gh` CLI is not installed — a *structured* refusal the IDE renders as
/// a disabled affordance with an honest reason, never a fabricated PR (VC-AC-18 "0 = omit, don't
/// fake"). A distinct code (not `-32092`) so the client can special-case the disabled state.
const ERR_GH_ABSENT: i64 = -32095;
/// A model-switch request (`chat {model}` / `session.model.set`) naming a model the gateway does
/// not offer — a *structured* refusal, never a silent fallback to the default. Distinct code so the
/// IDE can surface "unknown model" inline on the picker instead of guessing a run failed.
// Retained as the wire contract for a model-rejection error even though no path currently emits
// one: model validation became advisory (decide_model), so the gateway now reports genuinely
// missing models via the chat call's own structured error.
#[allow(dead_code)]
const ERR_BAD_MODEL: i64 = -32096;

/// How long a `model.catalog` result is cached in-process before the gateway is re-probed.
const CATALOG_TTL: Duration = Duration::from_secs(600);

pub struct ServerState {
    workspace: PathBuf,
    runs: Mutex<HashMap<u64, tokio::task::JoinHandle<()>>>,
    next_run: AtomicU64,
    port: u16,
    /// agentd bridge config (external TUI agents). Empty ⇒ `agent.*` returns `-32094`.
    agent: AgentConfig,
    /// Memoized `model.catalog` result (~10 min TTL) — mirrors the `agent.health` memoize stance,
    /// so the gateway model-info endpoint is probed at most once per TTL, not per keystroke.
    catalog: Mutex<Option<(Instant, Value)>>,
    /// The sticky mid-session model override (half-1: "cannot change models mid-session"). Set by
    /// `session.model.set` or by any `chat {model}` turn; holds the *resolved* concrete model id.
    /// `chat` turns with no explicit `model` inherit it, so a switch persists across turns until
    /// changed. One serve == one workspace == one composer, so a single override matches the
    /// composer's single-picker semantics. `None` ⇒ turns fall back to the config default.
    model_override: Mutex<Option<String>>,
}

/// Serve the IDE bridge. `ide_dist` is the static bundle directory (may not exist yet —
/// the WS API works regardless). `agent` configures the optional agentd proxy.
pub async fn serve(
    workspace: PathBuf,
    port: u16,
    ide_dist: PathBuf,
    agent: AgentConfig,
) -> anyhow::Result<()> {
    let state = Arc::new(ServerState {
        workspace,
        runs: Mutex::new(HashMap::new()),
        next_run: AtomicU64::new(1),
        port,
        agent,
        catalog: Mutex::new(None),
        model_override: Mutex::new(None),
    });
    let app = Router::new()
        .route("/ws", any(ws_upgrade))
        .fallback_service(
            tower_http::services::ServeDir::new(&ide_dist).append_index_html_on_directories(true),
        )
        .with_state(state);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    eprintln!("autocode IDE bridge: http://127.0.0.1:{port}/  (ws at /ws)");
    axum::serve(NoDelayListener(listener), app).await?;
    Ok(())
}

/// Accepted sockets get TCP_NODELAY: Nagle + delayed-ACK on the loopback WS legs adds a flat
/// ~30ms to every proxied frame (measured in bench/agent-bridge; same fix on the agentd hop).
struct NoDelayListener(tokio::net::TcpListener);

impl axum::serve::Listener for NoDelayListener {
    type Io = tokio::net::TcpStream;
    type Addr = std::net::SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            if let Ok((io, addr)) = self.0.accept().await {
                let _ = io.set_nodelay(true);
                return (io, addr);
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.0.local_addr()
    }
}

async fn ws_upgrade(
    ws: WebSocketUpgrade,
    headers: axum::http::HeaderMap,
    State(st): State<Arc<ServerState>>,
) -> axum::response::Response {
    // Same-origin guard: browsers attach an Origin on cross-site WebSocket connects (and CORS
    // does NOT apply to WS), so without this any page the user visits could drive the local
    // API. A missing Origin means a non-browser client (our own tooling / tests) — allowed.
    if let Some(origin) = headers.get(axum::http::header::ORIGIN) {
        let ok = origin
            .to_str()
            .ok()
            .map(|o| is_local_origin(o, st.port))
            .unwrap_or(false);
        if !ok {
            return (
                axum::http::StatusCode::FORBIDDEN,
                "cross-origin WebSocket refused",
            )
                .into_response();
        }
    }
    ws.on_upgrade(move |sock| conn(sock, st))
}

/// True iff `origin` is this server's own loopback origin (any scheme, 127.0.0.1/localhost,
/// this port).
fn is_local_origin(origin: &str, port: u16) -> bool {
    let host = origin.split("://").nth(1).unwrap_or(origin);
    matches!(
        host,
        _ if host == format!("127.0.0.1:{port}")
            || host == format!("localhost:{port}")
            || host == format!("[::1]:{port}")
    )
}

/// One writer task owns the sink; every handler sends rendered JSON strings through `tx`.
async fn conn(sock: WebSocket, st: Arc<ServerState>) {
    let (mut sink, mut stream) = {
        use futures::StreamExt;
        let (a, b) = sock.split();
        (a, b)
    };
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        use futures::SinkExt;
        while let Some(s) = rx.recv().await {
            if sink.send(Message::Text(s.into())).await.is_err() {
                break;
            }
        }
    });

    // One agentd upstream per IDE connection, opened lazily on the first agent.* call and dropped
    // when this task ends (the IDE socket closed).
    let agent = AgentBridge::new(st.agent.clone(), tx.clone());
    // SDK-transport sessions (codex app-server, …) live here — a sibling to the agentd bridge on
    // the same `agent.*` surface. Per-connection like `agent`; on drop every codex child is killed
    // (kill_on_drop), so no SDK session outlives its IDE socket.
    let sdk = SdkRegistry::new(tx.clone());

    {
        use futures::StreamExt;
        while let Some(Ok(msg)) = stream.next().await {
            let Message::Text(text) = msg else { continue };
            let Ok(req) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            let id = req.get("id").cloned();
            let method = req.get("method").and_then(Value::as_str).unwrap_or("");
            let params = req.get("params").cloned().unwrap_or(json!({}));
            dispatch(&st, &agent, &sdk, &tx, id, method, params).await;
        }
    }
    writer.abort();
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

async fn dispatch(
    st: &Arc<ServerState>,
    agent: &AgentBridge,
    sdk: &SdkRegistry,
    tx: &mpsc::UnboundedSender<String>,
    id: Option<Value>,
    method: &str,
    p: Value,
) {
    match method {
        "chat" => chat(st, tx, id, p).await,
        "title.generate" => title_generate(st, tx, id, p).await,
        "commitmsg.generate" => commitmsg_generate(st, tx, id, p).await,
        "cancel" => {
            let run = p.get("run_id").and_then(Value::as_u64).unwrap_or(0);
            let cancelled = if let Some(h) = st.runs.lock().await.remove(&run) {
                h.abort();
                // The aborted task cannot emit its own terminal state, so send it here — the
                // client's documented `cancelled` run-state (PROTOCOL.md) actually arrives.
                notify(
                    tx,
                    "on_run_state",
                    json!({ "run_id": run, "state": "cancelled" }),
                );
                true
            } else {
                false
            };
            respond(tx, id, json!({ "cancelled": cancelled }));
        }
        "session.list" => {
            let root = store_root(&st.workspace);
            match crate::sessions::list(&root) {
                Ok(list) => respond(
                    tx,
                    id,
                    json!({
                        "sessions": list.iter().map(|s| json!({
                            "id": s.id.to_string(),
                            "events": s.events,
                            "chain_ok": s.chain_ok,
                            "label": s.label,
                        })).collect::<Vec<_>>()
                    }),
                ),
                Err(e) => respond_err(tx, id, ERR_UNKNOWN, &e.to_string()),
            }
        }
        "session.events" => {
            let Some(sid) = p
                .get("session_id")
                .and_then(Value::as_str)
                .and_then(|s| Ulid::from_string(s).ok())
            else {
                return respond_err(tx, id, ERR_UNKNOWN, "bad session_id");
            };
            let from = p.get("from_seq").and_then(Value::as_u64).unwrap_or(0);
            match open_session(&st.workspace, sid).and_then(|s| Ok(s.read_all()?)) {
                Ok(evs) => {
                    let evs: Vec<Value> = evs
                        .iter()
                        .filter(|e| e.seq >= from)
                        .filter_map(|e| serde_json::to_value(e).ok())
                        .collect();
                    respond(tx, id, json!({ "events": evs }));
                }
                Err(e) => respond_err(tx, id, ERR_UNKNOWN, &e.to_string()),
            }
        }
        "model.list" => {
            let listed = match auto_provider::LiteLlmProvider::from_env() {
                Ok(p) => p.list_models().await.map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            match listed {
                Ok(models) => respond(tx, id, json!({ "models": models })),
                Err(e) => respond_err(tx, id, ERR_UNKNOWN, &e),
            }
        }
        "config.get" => {
            let cfg = Config::load(&st.workspace);
            respond(
                tx,
                id,
                json!({
                    "summary": cfg.summary(),
                    "model": cfg.model,
                    "planner": cfg.planner,
                    "editor": cfg.editor,
                    "sandbox": cfg.sandbox,
                    "approval": cfg.approval,
                    "rounds": cfg.rounds,
                    "workspace": {
                        "path": st.workspace.display().to_string(),
                        "dir_name": st.workspace.file_name().map(|n| n.to_string_lossy().into_owned()),
                        "branch": git_branch(&st.workspace),
                    },
                }),
            );
        }
        "fs.tree" => {
            let files = walk_dir(&st.workspace, &st.workspace, 4000);
            respond(tx, id, json!({ "files": files }));
        }
        "fs.read" => match ws_path(&st.workspace, &p) {
            Ok(path) => match std::fs::read_to_string(&path) {
                Ok(content) => respond(tx, id, json!({ "content": content })),
                Err(e) => respond_err(tx, id, ERR_UNKNOWN, &e.to_string()),
            },
            Err(e) => respond_err(tx, id, ERR_PATH, e),
        },
        "fs.write" => match ws_path(&st.workspace, &p) {
            Ok(path) => {
                let content = p.get("content").and_then(Value::as_str).unwrap_or("");
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                match std::fs::write(&path, content) {
                    Ok(()) => respond(
                        tx,
                        id,
                        json!({ "written": path.display().to_string(), "bytes": content.len() }),
                    ),
                    Err(e) => respond_err(tx, id, ERR_UNKNOWN, &e.to_string()),
                }
            }
            Err(e) => respond_err(tx, id, ERR_PATH, e),
        },
        "ide.symbols" => {
            let prefix = p.get("prefix").and_then(Value::as_str).unwrap_or("");
            let limit = p.get("limit").and_then(Value::as_u64).unwrap_or(2000) as usize;
            // ponytail: full rescan per call — deterministic and instant at repo-map scale
            // (≤800 files); add an mtime cache if a huge repo makes this measurable.
            let syms = symbols(&st.workspace, prefix, limit);
            respond(tx, id, json!({ "symbols": syms }));
        }
        "ide.diagnostics" => match ws_path(&st.workspace, &p) {
            Ok(path) => respond(
                tx,
                id,
                json!({ "diagnostics": diagnostics(&st.workspace, &path) }),
            ),
            Err(e) => respond_err(tx, id, ERR_PATH, e),
        },
        "git.status" => respond(tx, id, git_status(&st.workspace)),
        "git.diff" => {
            // A path scopes the diff; validate it stays inside the workspace before shelling out.
            // `:`-prefixed strings are git pathspec magic (`:/`, `:(top)`, ...) that can escape
            // the workspace subtree — reject them outright, they are never literal repo paths.
            let path = p.get("path").and_then(Value::as_str);
            if let Some(raw) = path {
                if raw.starts_with(':') {
                    respond_err(tx, id, ERR_PATH, "path must be a literal workspace path");
                    return;
                }
                if let Err(e) = ws_path(&st.workspace, &p) {
                    respond_err(tx, id, ERR_PATH, e);
                    return;
                }
            }
            let ignore_ws = p.get("ignore_ws").and_then(Value::as_bool).unwrap_or(false);
            // `range` diffs a committed revision-range instead of working-tree-vs-HEAD. Validate
            // strictly (`^[A-Za-z0-9._/-]+(\.\.\.?[A-Za-z0-9._/-]+)?$`, plus no leading `-`) so it
            // can never smuggle a git flag or pathspec magic into the argv ahead of the `--`.
            let range = p.get("range").and_then(Value::as_str);
            if let Some(r) = range {
                if !valid_diff_range(r) {
                    respond_err(tx, id, ERR_PATH, "range must be a plain git revision range");
                    return;
                }
            }
            let (diff, truncated) = git_diff(&st.workspace, path, ignore_ws, range);
            respond(tx, id, json!({ "diff": diff, "truncated": truncated }));
        }
        "model.catalog" => model_catalog(st, tx, id).await,
        // Mid-session model switch WITHOUT sending a message (half-1). Validates against the live
        // gateway list, stores the resolved model as the sticky override, and returns it. If a run
        // is active it is NOT yanked mid-turn — the change applies from the next `chat` turn.
        "session.model.set" => session_model_set(st, tx, id, p).await,
        // Human-only repo actions (design wave-e/03, option a). These are the product acting on
        // an explicit human click — same trust category as `fs.write` — NOT a Tool/agent effect.
        // They live only on this human RPC dispatch; the `agent.*` proxy below never routes here,
        // and no agent-loop module references them (VC-AC-16 boundary, tests/conformance.rs).
        "attachment.save" => attachment_save(&st.workspace, tx, id, p),
        "git.commit" => git_commit(&st.workspace, tx, id, p),
        "git.pr_create" => git_pr_create(&st.workspace, tx, id, p),
        // PR reviewer loop (design wave-e/03 §reviewer-loop). pr.status/pr.comments are read-only
        // gh projections; pr.comment_reply is a human-only write (audited pr_reply). All three are
        // human-only — the agent.* proxy never routes here, VC-AC-16.
        "pr.status" => pr_status(&st.workspace, tx, id, p),
        "pr.comments" => pr_comments(&st.workspace, tx, id, p),
        "pr.comment_reply" => pr_comment_reply(&st.workspace, tx, id, p),
        "approval.resolve" => approval_resolve(st, tx, id, p),
        m if m.starts_with("agent.") => {
            agent_dispatch(agent, sdk, &st.workspace, tx, id, m, p).await
        }
        _ => respond_err(tx, id, -32601, &format!("unknown method: {method}")),
    }
}

/// Upstream `session.create` params from `agent.create` IDE params. `isolation:"worktree"`
/// asks agentd for a git-worktree lane — by default in this server's workspace repo, or in an
/// explicit `repo` (absolute path to an existing directory) when the human names one
/// (multi-repo design 04 §option-c: agentd already validates repo-ness; this is the IDE user
/// acting on their own machine, the open-folder trust category).
fn create_params(p: &Value, workspace: &Path) -> Value {
    let mut params = json!({ "profile": p.get("profile").cloned().unwrap_or(Value::Null) });
    if let Some(model) = p.get("model") {
        params["model"] = model.clone();
    }
    if let Some(mode) = p.get("mode").and_then(Value::as_str) {
        params["mode"] = json!(mode);
    }
    if p.get("isolation").and_then(Value::as_str) == Some("worktree") {
        let repo = p
            .get("repo")
            .and_then(Value::as_str)
            .filter(|r| {
                let path = Path::new(r);
                path.is_absolute() && path.is_dir()
            })
            .map(str::to_string)
            .unwrap_or_else(|| workspace.display().to_string());
        params["workspace"] = json!({ "repo": repo, "isolation": "worktree" });
    }
    params
}

/// The `agent.*` bridge: proxy JSON-RPC methods to a running agentd daemon. Each arm composes the
/// agentd wire frame, awaits the correlated reply, and reshapes it into the IDE result. Upstream
/// errors surface as `-32093` (code+message); an unconfigured bridge as `-32094`.
async fn agent_dispatch(
    agent: &AgentBridge,
    sdk: &SdkRegistry,
    workspace: &Path,
    tx: &mpsc::UnboundedSender<String>,
    id: Option<Value>,
    method: &str,
    p: Value,
) {
    // Transport fork (SDK-INTEGRATION-PLAN §3): the `agent.*` surface is shared, the transport is a
    // property of the session. `agent.create {transport:"sdk"}` opens an SDK session; every later
    // session-scoped method routes to whichever transport owns `session_id` — the SDK registry if
    // it created the session, the agentd/PTY bridge otherwise. The IDE sees one uniform surface.
    if method == "agent.create" && SdkRegistry::is_sdk_create(&p) {
        return sdk.create(tx, id, &p, workspace).await;
    }
    if method != "agent.create" {
        let session_id = p.get("session_id").and_then(Value::as_str).unwrap_or("");
        if sdk.owns(session_id).await {
            return sdk.dispatch(tx, id, method, &p).await;
        }
    }

    // Shorthand: run one upstream request, map its error, and hand the reply to `shape`.
    async fn proxy(
        agent: &AgentBridge,
        tx: &mpsc::UnboundedSender<String>,
        id: Option<Value>,
        frame: Value,
        shape: impl Fn(Value) -> Value,
    ) {
        match agent.request(frame).await {
            Ok(v) => respond(tx, id, shape(v)),
            Err(e) => {
                let (code, msg) = e.rpc();
                respond_err(tx, id, code, &msg);
            }
        }
    }
    let sid = |p: &Value| {
        p.get("session_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    match method {
        "agent.status" => {
            let (configured, connected) = agent.status().await;
            respond(
                tx,
                id,
                json!({ "configured": configured, "connected": connected }),
            );
        }
        "agent.profiles" => {
            proxy(
                agent,
                tx,
                id,
                json!({ "kind": "profiles" }),
                |v| json!({ "profiles": v.get("profiles").cloned().unwrap_or(json!([])) }),
            )
            .await
        }
        "agent.health" => {
            // Agent health + version advisories: proxy the upstream `profiles.health` query verbatim.
            // A read-only QUERY op (like `profiles`), not a receipt-bearing command.
            proxy(
                agent,
                tx,
                id,
                json!({ "kind": "profiles.health" }),
                |v| json!({ "profiles": v.get("profiles").cloned().unwrap_or(json!([])) }),
            )
            .await
        }
        "agent.list" => {
            proxy(
                agent,
                tx,
                id,
                json!({ "kind": "list" }),
                |v| json!({ "sessions": v.get("sessions").cloned().unwrap_or(json!([])) }),
            )
            .await
        }
        "agent.diff" => {
            // Per-lane diff for the Best-of-N compare view. A read-only QUERY op upstream (like
            // `profiles`/`list`), not a receipt-bearing command — a non-worktree/unknown session
            // comes back as an upstream error (-32093).
            let frame = json!({ "kind": "session.diff", "session_id": sid(&p) });
            proxy(agent, tx, id, frame, |v| {
                json!({
                    "diff": v.get("diff").cloned().unwrap_or(json!("")),
                    "truncated": v.get("truncated").cloned().unwrap_or(json!(false)),
                    "insertions": v.get("insertions").cloned().unwrap_or(json!(0)),
                    "deletions": v.get("deletions").cloned().unwrap_or(json!(0)),
                    "files": v.get("files").cloned().unwrap_or(json!([])),
                })
            })
            .await
        }
        "agent.checkpoints" => {
            // Checkpoint list for a worktree session; a read-only QUERY op upstream, like `agent.diff`.
            let frame = json!({ "kind": "session.checkpoints", "session_id": sid(&p) });
            proxy(
                agent,
                tx,
                id,
                frame,
                |v| json!({ "checkpoints": v.get("checkpoints").cloned().unwrap_or(json!([])) }),
            )
            .await
        }
        "agent.checkpoint_diff" => {
            // `from`/`to` are checkpoint numbers (0 = base_ref); omitted ⇒ upstream default
            // (latest-1 → latest). Anything present but not a non-negative integer is refused
            // before it ever reaches agentd.
            let mut frame = json!({ "kind": "session.checkpoint_diff", "session_id": sid(&p) });
            for key in ["from", "to"] {
                match p.get(key) {
                    None => {}
                    Some(v) => match v.as_u64() {
                        Some(n) => frame[key] = json!(n),
                        None => {
                            return respond_err(
                                tx,
                                id,
                                ERR_UNKNOWN,
                                &format!("{key} must be a non-negative integer"),
                            );
                        }
                    },
                }
            }
            proxy(agent, tx, id, frame, |v| {
                json!({
                    "diff": v.get("diff").cloned().unwrap_or(json!("")),
                    "truncated": v.get("truncated").cloned().unwrap_or(json!(false)),
                    "insertions": v.get("insertions").cloned().unwrap_or(json!(0)),
                    "deletions": v.get("deletions").cloned().unwrap_or(json!(0)),
                    "files": v.get("files").cloned().unwrap_or(json!([])),
                })
            })
            .await
        }
        "agent.journal" => {
            // Ordered journal page for session replay; read-only QUERY op upstream.
            // `after_sequence` is exclusive (default 0); `limit` defaults/caps upstream (500/2000).
            let mut frame = json!({ "kind": "session.journal", "session_id": sid(&p) });
            for key in ["after_sequence", "limit"] {
                match p.get(key) {
                    None => {}
                    Some(v) => match v.as_u64() {
                        Some(n) => frame[key] = json!(n),
                        None => {
                            return respond_err(
                                tx,
                                id,
                                ERR_UNKNOWN,
                                &format!("{key} must be a non-negative integer"),
                            );
                        }
                    },
                }
            }
            proxy(agent, tx, id, frame, |v| {
                json!({
                    "events": v.get("events").cloned().unwrap_or(json!([])),
                    "done": v.get("done").cloned().unwrap_or(json!(true)),
                    "last_sequence": v.get("last_sequence").cloned().unwrap_or(json!(0)),
                })
            })
            .await
        }
        "agent.model.change" => {
            // Mid-session model switch on an agentd-hosted session (the external-agent analogue of
            // `session.model.set`). A direct-kind frame like `session.diff`/`session.journal`, not a
            // `command_frame` — the daemon answers on the SAME kind with `ok:true|false` rather than
            // acking then narrating a receipt, so it needs its own reply-shaping instead of `proxy`.
            let Some(model) = p.get("model").and_then(Value::as_str) else {
                return respond_err(tx, id, ERR_UNKNOWN, "agent.model.change needs model");
            };
            let frame =
                json!({ "kind": "session.model.change", "session_id": sid(&p), "model": model });
            match agent.request(frame).await {
                Ok(v) if v.get("ok").and_then(Value::as_bool) == Some(true) => {
                    respond(
                        tx,
                        id,
                        json!({
                            "model": v.get("model").cloned().unwrap_or(Value::Null),
                            "previous_model": v.get("previous_model").cloned().unwrap_or(Value::Null),
                        }),
                    );
                }
                // ok:false — a business-level refusal (unknown_session, invalid_model, session_busy,
                // ...) on the same `session.model.change` kind, not the generic `{kind:"error"}`
                // envelope `agent.request` already maps to `AgentError::Upstream` below. Reuse that
                // exact convention (`-32093 "{code}: {message}"`) so both paths look identical to the IDE.
                Ok(v) => {
                    let code = v.get("code").and_then(Value::as_str).unwrap_or("error");
                    let message = v.get("message").and_then(Value::as_str).unwrap_or("");
                    respond_err(tx, id, ERR_AGENT_UPSTREAM, &format!("{code}: {message}"));
                }
                Err(e) => {
                    let (code, msg) = e.rpc();
                    respond_err(tx, id, code, &msg);
                }
            }
        }
        "agent.create" => {
            let params = create_params(&p, workspace);
            proxy(
                agent,
                tx,
                id,
                json!({ "kind": "create", "params": params }),
                |v| json!({ "session": v.get("session").cloned().unwrap_or(Value::Null) }),
            )
            .await
        }
        "agent.attach" => {
            let frame = json!({ "kind": "attach", "session_id": sid(&p) });
            // Passthrough of the attached payload minus the transport envelope (kind/req_id).
            proxy(agent, tx, id, frame, |v| {
                let mut out = v;
                if let Some(o) = out.as_object_mut() {
                    o.remove("kind");
                    o.remove("req_id");
                }
                out
            })
            .await
        }
        "agent.input" => {
            let text = p.get("text").and_then(Value::as_str).unwrap_or("");
            let submit = p.get("submit").and_then(Value::as_str).unwrap_or("enter");
            let frame = command_frame(
                "session.input.text",
                &sid(&p),
                json!({ "text": text, "submit": submit }),
            );
            proxy(agent, tx, id, frame, |_| json!({ "accepted": true })).await
        }
        "agent.keys" => {
            let keys = p.get("keys").cloned().unwrap_or(json!([]));
            let frame = command_frame("session.input.keys", &sid(&p), json!({ "keys": keys }));
            proxy(agent, tx, id, frame, |_| json!({ "accepted": true })).await
        }
        "agent.approval" => {
            // The IDE user is the human checker (VC-AC-7 stance): every approval carries human:true.
            let decision = match p.get("decision").and_then(Value::as_str) {
                Some("approved") => "approve",
                _ => "deny",
            };
            let frame = command_frame(
                "session.approval.respond",
                &sid(&p),
                json!({ "decision": decision, "human": true }),
            );
            proxy(agent, tx, id, frame, |_| json!({ "accepted": true })).await
        }
        "agent.terminate" => {
            let frame = command_frame("session.terminate", &sid(&p), json!({}));
            proxy(agent, tx, id, frame, |_| json!({ "accepted": true })).await
        }
        "agent.resize" => {
            let dims = match (
                p.get("cols").and_then(Value::as_u64),
                p.get("rows").and_then(Value::as_u64),
            ) {
                (Some(c), Some(r)) if (1..=1000).contains(&c) && (1..=1000).contains(&r) => (c, r),
                _ => {
                    return respond_err(
                        tx,
                        id,
                        ERR_UNKNOWN,
                        "cols/rows must be integers in 1..=1000",
                    );
                }
            };
            let frame = command_frame(
                "session.resize",
                &sid(&p),
                json!({ "cols": dims.0, "rows": dims.1 }),
            );
            proxy(agent, tx, id, frame, |_| json!({ "accepted": true })).await
        }
        _ => respond_err(tx, id, -32601, &format!("unknown method: {method}")),
    }
}

/// Spawn an agent run; stream its session events as `on_event`, finish with `on_run_state`.
async fn chat(
    st: &Arc<ServerState>,
    tx: &mpsc::UnboundedSender<String>,
    id: Option<Value>,
    p: Value,
) {
    let Some(task) = p.get("text").and_then(Value::as_str).map(String::from) else {
        return respond_err(tx, id, ERR_UNKNOWN, "chat needs text");
    };
    let cfg = Config::load(&st.workspace);
    // Model selection with mid-session switching (half-1). Precedence, per turn:
    //   1. explicit `model` param → checked against the live gateway list; it is THIS turn's model
    //      AND becomes the sticky override so later turns inherit it. The check is ADVISORY (see
    //      decide_model): an id the gateway does not enumerate, or a list we could not fetch, is
    //      logged and attempted, never refused. The half-1 guarantee it upholds is "no silent
    //      fall-through to a DIFFERENT model" — the request is always passed through unchanged.
    //   2. else the sticky override left by an earlier `session.model.set` / `chat {model}`.
    //   3. else the config default (unvalidated — preserves prior behaviour; only *switches* are
    //      validated, so a configured-but-dangling default still runs and fails honestly downstream).
    let explicit_valid = match p.get("model").and_then(Value::as_str) {
        Some(req) => {
            // Advisory, not fatal — see decide_model. A transport blip or an id the gateway routes
            // without enumerating must not cost the turn.
            let fetched = gateway_model_ids().await;
            let choice = decide_model(
                &cfg,
                req,
                fetched
                    .as_ref()
                    .map(|v| v.as_slice())
                    .map_err(|e| e.as_str()),
            );
            if let Some(w) = &choice.warning {
                eprintln!("[serve] model validation: {w}");
                crate::debuglog::record(
                    // "serve", not "gateway": the gateway source can be pinned to a per-task
                    // wire-capture file (AUTOCODE_WIRE_LOG), and this record is serve-side
                    // control flow, not model traffic — it must not pollute those captures.
                    "serve",
                    "model_validation_skipped",
                    &json!({"requested": req, "using": choice.model, "reason": w}),
                );
            }
            // A non-enumerated id gets one live routability probe BEFORE it becomes the
            // session's sticky model — without this a typo'd id returns success here and
            // poisons every later turn with no recovery path. The probe only refuses on a
            // definitive gateway 4xx; blips and timeouts still pass (advisory stance).
            if choice.unenumerated {
                if let Ok(gw) = Gateway::from_env().map(|g| g.with_endpoints(&cfg)) {
                    if let Err(msg) = gw.probe_model(&choice.model).await {
                        return respond_err(
                            tx,
                            id,
                            ERR_BAD_MODEL,
                            &format!("gateway refused model '{req}': {msg}"),
                        );
                    }
                }
            }
            {
                let resolved = choice.model;
                {
                    *st.model_override.lock().await = Some(resolved.clone());
                    Some(resolved)
                }
            }
        }
        None => None,
    };
    let sticky = st.model_override.lock().await.clone();
    let (model, route) = pick_turn_model(explicit_valid, sticky, cfg.resolve(&cfg.model));
    let profile = p
        .get("profile")
        .and_then(Value::as_str)
        .and_then(Profile::parse)
        .unwrap_or(Profile::Autocode);
    let rounds = p
        .get("rounds")
        .and_then(Value::as_u64)
        .map(|r| r as u32)
        .unwrap_or(cfg.rounds);

    let gateway = match Gateway::from_env() {
        Ok(g) => g.with_endpoints(&cfg),
        Err(e) => return respond_err(tx, id, ERR_UNKNOWN, &e.to_string()),
    };
    let store = match crate::open_store(&st.workspace) {
        Ok(s) => s,
        Err(e) => return respond_err(tx, id, ERR_UNKNOWN, &e.to_string()),
    };
    let session = match crate::new_session_cfg(&store, &cfg) {
        Ok(s) => s,
        Err(e) => return respond_err(tx, id, ERR_UNKNOWN, &e.to_string()),
    };
    let session_id = session.id();
    let run_id = st.next_run.fetch_add(1, Ordering::Relaxed);
    respond(
        tx,
        id,
        json!({ "run_id": run_id, "session_id": session_id.to_string() }),
    );

    // Subscribe BEFORE the session moves into the agent; the receiver survives the move and
    // buffers events emitted once the run starts.
    let mut events = session.subscribe();

    // Record the routing choice on this turn's session chain so the mid-session switch is auditable
    // and the model id is visible in PLAINTEXT per turn — the agent's own `ModelRequest` only folds
    // the model into a hashed `req_digest`, so without this the IDE cannot tell which model a turn
    // used. `chose` carries the resolved concrete model id (autocode convention; no kernel change).
    // Emitted after `subscribe()` so it also reaches the IDE live via the `on_event` tap.
    {
        use auto_events::event::{Event as KEvent, ProviderId, Role as KRole};
        let _ = session.append(
            KEvent::RoutingDecision {
                role: KRole::Planner,
                chose: ProviderId(model.clone()),
                reason: route,
            },
            &auto_events::EmitCtx::default(),
        );
    }

    let policy = cfg.policy(&st.workspace);
    let mut agent = Agent::build(
        profile,
        model,
        &st.workspace,
        gateway,
        session,
        policy,
        crate::sandbox(),
        rounds,
    );
    agent.set_verify_commands(cfg.verify.clone());
    // The kernel `tool_result` event carries only a digest, so the agent publishes honest per-tool
    // stats (bytes / lines / exit_code / diff-stat, computed from real output) in this side-map
    // keyed by call_id. The tap merges them into the forwarded envelope so the IDE's per-tool cards
    // render real numbers — additive only, absent when not knowable, never fabricated.
    let tool_stats = agent.tool_stats();

    // Live event tap → on_event.
    let etx = tx.clone();
    let sid = session_id.to_string();
    tokio::spawn(async move {
        use auto_events::event::Event;
        use tokio::sync::broadcast::error::RecvError;
        loop {
            match events.recv().await {
                Ok(env) => {
                    if let Ok(mut v) = serde_json::to_value(&env) {
                        // Enrich a `tool_result` envelope with the honest stats the agent recorded
                        // for this call_id, merged as additive top-level fields on `kind` (where
                        // the IDE's tolerant `parse_tool_result_stats` reads `bytes` /
                        // `insertions` / `deletions`). Backward-compatible: absent stats change
                        // nothing.
                        if let Event::ToolResult { call_id, .. } = &env.kind {
                            // Poison-proof: a panic elsewhere while the stats lock was held
                            // must not silently kill event forwarding for the whole run.
                            let stats = tool_stats
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .get(call_id)
                                .cloned();
                            if let Some(stats) = stats {
                                merge_into_kind(&mut v, &stats);
                            }
                        }
                        notify(
                            &etx,
                            "on_event",
                            json!({ "session_id": sid, "seq": env.seq, "envelope": v }),
                        );
                    }
                }
                // A slow client that overran the ring buffer must NOT lose the stream — the UI
                // catches the gap up via session.events(from_seq). Keep tailing.
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            }
        }
    });
    // The IDE renders tokens live: stream planner turns so `model_chunk` text deltas flow to
    // the client via `on_event` as they arrive, ahead of the terminal `on_run_state`.
    agent.set_stream(true);
    let rtx = tx.clone();
    let sid = session_id.to_string();
    let runs = Arc::clone(st);
    notify(
        tx,
        "on_run_state",
        json!({ "run_id": run_id, "session_id": sid, "state": "running" }),
    );
    let handle = tokio::spawn(async move {
        // catch_unwind so a panic inside the loop still terminates the client's spinner with
        // an honest error state and still removes the run entry — otherwise the IDE shows
        // "running" forever and the handle leaks.
        use futures::FutureExt;
        let report = match std::panic::AssertUnwindSafe(agent.run(&task))
            .catch_unwind()
            .await
        {
            Ok(r) => r,
            Err(_) => crate::agent::RunReport {
                error: Some("internal error: agent run panicked".into()),
                ..Default::default()
            },
        };
        notify(
            &rtx,
            "on_run_state",
            json!({
                "run_id": run_id,
                "session_id": sid,
                "state": if report.error.is_some() { "error" } else { "done" },
                "report": report_json(&report),
            }),
        );
        runs.runs.lock().await.remove(&run_id);
    });
    // Guard the insert-after-completion race: a fast run may finish (and self-remove) before
    // we insert, which would leak a finished handle. Only register a still-live run.
    if !handle.is_finished() {
        st.runs.lock().await.insert(run_id, handle);
    }
}

/// Merge additive stat fields into a serialized envelope's `kind` object (the tagged event
/// payload). Used to fold honest per-tool-result stats onto a `tool_result` payload so the IDE can
/// render real numbers. A no-op if the shapes are unexpected — enrichment never fails a forward.
fn merge_into_kind(envelope: &mut Value, stats: &Value) {
    if let (Some(kind), Some(fields)) = (
        envelope.get_mut("kind").and_then(Value::as_object_mut),
        stats.as_object(),
    ) {
        for (k, val) in fields {
            kind.insert(k.clone(), val.clone());
        }
    }
}

/// The live gateway model ids (`GET /v1/models` → `data[].id`) — the exact names accepted as a
/// `--model` / routing target. The single source of truth for model-switch validation, shared by
/// `chat {model}` and `session.model.set`. An error (no gateway configured / unreachable) is
/// surfaced structurally by callers, never swallowed into a silent default.
async fn gateway_model_ids() -> Result<Vec<String>, String> {
    let p = match auto_provider::LiteLlmProvider::from_env() {
        Ok(p) => p,
        Err(e) => return Err(e.to_string()),
    };
    // Retry transient failures briefly: this preflight was measurably LESS robust than the
    // chat call it guards (which retries 5×) — one blip on a healthy gateway killed tasks
    // in 0.3 s, and cold-restarting local backends make such blips routine.
    let mut last = String::new();
    for attempt in 0..3u32 {
        if attempt > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(300 * attempt as u64)).await;
        }
        match p.list_models().await {
            Ok(v) => return Ok(v),
            Err(e) => last = e.to_string(),
        }
    }
    Err(last)
}

/// The model a turn will actually use, plus why validation could not confirm it (if so).
///
/// `model` is ALWAYS the caller's own request, resolved through config aliases — never a
/// substitute. That is what preserves the half-1 guarantee (no silent fallback to a different
/// model); refusing to run was never part of it.
pub struct ModelChoice {
    pub model: String,
    pub warning: Option<String>,
    /// True when the gateway's list was fetched fine but does not enumerate this id — the one
    /// warning case worth a live routability probe before the id becomes session-sticky.
    pub unenumerated: bool,
}

/// Decide the turn's model from the request and whatever the gateway's `/v1/models` said.
///
/// Validation here is ADVISORY, because the check was demonstrably more brittle than the thing it
/// was checking. Two failures, both observed live:
///
/// 1. **The list is incomplete by construction.** `/v1/models` advertises the gateway's 8 *aliases*,
///    but the gateway happily routes concrete deployment ids. Pinning
///    `openrouter/poolside/laguna-m.1:free` returns a normal completion over curl, yet a rejection
///    here killed three benchmark lanes at one task each (2026-07-26) — the model worked; only our
///    allowlist said otherwise.
/// 2. **A transport blip was fatal.** `gateway_model_ids()` fetches once with no retry, while the
///    chat call it guards retries 5× with backoff. One failed request on a healthy gateway killed a
///    task in 0.3 s and, three in a row, parked a whole lane for 30 minutes.
///
/// So: when the gateway confirms the model, use the resolved id. When it does not — because the
/// list could not be fetched, or is empty, or simply does not enumerate that id — attempt the
/// request anyway and let the gateway be the arbiter. It returns a precise structured error for a
/// genuinely absent model, and that path already retries properly.
pub fn decide_model(
    cfg: &Config,
    requested: &str,
    available: Result<&[String], &str>,
) -> ModelChoice {
    match available {
        Ok(list) if !list.is_empty() => match resolve_valid_model(cfg, requested, list) {
            Ok(model) => ModelChoice {
                model,
                warning: None,
                unenumerated: false,
            },
            Err(msg) => ModelChoice {
                model: cfg.resolve(requested),
                warning: Some(format!(
                    "{msg} — attempting anyway (the gateway routes ids it does not enumerate)"
                )),
                unenumerated: true,
            },
        },
        Ok(_) => ModelChoice {
            model: cfg.resolve(requested),
            warning: Some(
                "gateway advertised no models; skipping validation and attempting the request"
                    .to_string(),
            ),
            unenumerated: false,
        },
        Err(e) => ModelChoice {
            model: cfg.resolve(requested),
            warning: Some(format!(
                "could not reach the gateway model list ({e}); skipping validation — the chat call \
                 retries and will report a genuinely missing model"
            )),
            unenumerated: false,
        },
    }
}

/// Resolve `requested` (an alias like `fast`/`local` or a concrete id) through config, then confirm
/// the gateway actually offers it. Returns the concrete model to route to, or a human-readable
/// error when neither the resolved id nor the raw request is on offer. Callers go through
/// [`decide_model`], which treats that error as advisory rather than fatal.
fn resolve_valid_model(
    cfg: &Config,
    requested: &str,
    available: &[String],
) -> Result<String, String> {
    let resolved = cfg.resolve(requested);
    if available.iter().any(|m| m == &resolved) {
        Ok(resolved)
    } else if available.iter().any(|m| m == requested) {
        // Some deployments register the alias name itself as a gateway model id.
        Ok(requested.to_string())
    } else {
        Err(format!(
            "model '{requested}' is not available (resolved to '{resolved}'): not in the gateway model list"
        ))
    }
}

/// The effective model + the `RouteReason` recorded on the chain for one chat turn. An explicit
/// (already-validated) choice wins; failing that the sticky mid-session override; failing that the
/// resolved config default. Both an explicit choice and a sticky override read as `Override` (the
/// user steered the model); only the bare config default reads as `Primary`.
fn pick_turn_model(
    explicit_valid: Option<String>,
    sticky_override: Option<String>,
    default_resolved: String,
) -> (String, auto_events::event::RouteReason) {
    use auto_events::event::RouteReason::{Override, Primary};
    if let Some(m) = explicit_valid {
        (m, Override)
    } else if let Some(m) = sticky_override {
        (m, Override)
    } else {
        (default_resolved, Primary)
    }
}

/// `session.model.set { model }` → validate against the live gateway list and, on success, store
/// the resolved model as the sticky override and return `{ model, requested }`. This is the
/// switch-without-a-message path the composer's model picker calls. It never yanks an in-flight run
/// (the running turn already built its Agent) — the change applies from the next `chat` turn.
async fn session_model_set(
    st: &Arc<ServerState>,
    tx: &mpsc::UnboundedSender<String>,
    id: Option<Value>,
    p: Value,
) {
    let Some(requested) = p.get("model").and_then(Value::as_str).map(str::to_string) else {
        return respond_err(tx, id, ERR_UNKNOWN, "session.model.set needs model");
    };
    let fetched = gateway_model_ids().await;
    let cfg = Config::load(&st.workspace);
    let choice = decide_model(
        &cfg,
        &requested,
        fetched
            .as_ref()
            .map(|v| v.as_slice())
            .map_err(|e| e.as_str()),
    );
    if let Some(w) = &choice.warning {
        eprintln!("[serve] model validation: {w}");
        crate::debuglog::record(
            // "serve", not "gateway" — see the matching note in `chat`.
            "serve",
            "model_validation_skipped",
            &json!({"requested": requested, "using": choice.model, "reason": w}),
        );
    }
    // Same probe as `chat`'s explicit-model path: a typo'd id must not become session-sticky.
    // Only a definitive gateway 4xx refuses; blips/timeouts pass (advisory stance).
    if choice.unenumerated {
        if let Ok(gw) = Gateway::from_env().map(|g| g.with_endpoints(&cfg)) {
            if let Err(msg) = gw.probe_model(&choice.model).await {
                return respond_err(
                    tx,
                    id,
                    ERR_BAD_MODEL,
                    &format!("gateway refused model '{requested}': {msg}"),
                );
            }
        }
    }
    let resolved = choice.model;
    *st.model_override.lock().await = Some(resolved.clone());
    respond(
        tx,
        id,
        json!({ "model": resolved, "requested": requested, "unvalidated": choice.warning }),
    );
}

/// Fixed instruction for `title.generate`. The cheap model produces a short label only.
const TITLE_SYSTEM: &str = "Produce a 3 to 8 word imperative title summarizing this coding task. \
Output only the title: no quotes, no trailing punctuation, no preamble.";

/// `title.generate` — a stateless cheap-model titling helper for the IDE session list (t3
/// parity). Like `ide.symbols` it is a UI nicety, NOT part of the agent event chain: it writes
/// no kernel events. A gateway error/timeout surfaces as `-32092` so the IDE falls back to its
/// own first-message-prefix titling.
async fn title_generate(
    st: &Arc<ServerState>,
    tx: &mpsc::UnboundedSender<String>,
    id: Option<Value>,
    p: Value,
) {
    let Some(text) = p.get("text").and_then(Value::as_str).map(str::trim) else {
        return respond_err(tx, id, ERR_UNKNOWN, "title.generate needs text");
    };
    if text.is_empty() {
        return respond_err(tx, id, ERR_UNKNOWN, "text must be non-empty");
    }
    // Cap the input at 4 KiB (truncate, don't error) — a title only needs the gist.
    let capped = cap_bytes(text, 4096);
    let cfg = Config::load(&st.workspace);
    let model = cfg.resolve(p.get("model").and_then(Value::as_str).unwrap_or("fast"));
    let gateway = match Gateway::from_env() {
        Ok(g) => g,
        Err(e) => return respond_err(tx, id, ERR_UNKNOWN, &e.to_string()),
    };
    let gateway = gateway.with_endpoints(&cfg);
    let messages = [
        Msg::System(TITLE_SYSTEM.into()),
        Msg::User(capped.to_string()),
    ];
    // Spawn the gateway call (mirrors `chat`): awaiting it inline would stall the connection's
    // dispatch loop — every queued RPC on the socket, including approval.resolve — for the
    // duration of a model call.
    let tx = tx.clone();
    tokio::spawn(async move {
        match gateway.chat(&model, &messages, &[], 32).await {
            Ok(r) => respond(&tx, id, json!({ "title": sanitize_title(&r.text) })),
            Err(e) => respond_err(&tx, id, ERR_UNKNOWN, &e.to_string()),
        }
    });
}

/// Fixed instruction for `commitmsg.generate`. The cheap model turns a diff into a message.
const COMMITMSG_SYSTEM: &str = "Write a git commit message for this diff in conventional-commit \
style. One summary line of at most 72 characters, optionally a short body of up to 3 bullet \
lines. Output only the commit message: no preamble, no code fences.";

/// `commitmsg.generate` — a stateless cheap-model commit-message helper for the review rail (t3
/// #5). Like `title.generate` it is a UI nicety that writes **no** kernel events: the server
/// collects the workspace-confined working-tree diff (honoring `ignore_ws`), caps it, and asks
/// the `fast` model for a message. An empty diff or a gateway error/timeout surfaces as `-32092`
/// so the IDE simply shows no suggestion.
async fn commitmsg_generate(
    st: &Arc<ServerState>,
    tx: &mpsc::UnboundedSender<String>,
    id: Option<Value>,
    p: Value,
) {
    let ignore_ws = p.get("ignore_ws").and_then(Value::as_bool).unwrap_or(false);
    let (diff, _) = git_diff(&st.workspace, None, ignore_ws, None);
    if diff.trim().is_empty() {
        return respond_err(tx, id, ERR_UNKNOWN, "no changes to describe");
    }
    // Cap the diff at 16 KiB (truncate, don't error) — a message only needs the gist.
    let capped = cap_bytes(&diff, 16 * 1024).to_string();
    let cfg = Config::load(&st.workspace);
    let model = cfg.resolve(p.get("model").and_then(Value::as_str).unwrap_or("fast"));
    let gateway = match Gateway::from_env() {
        Ok(g) => g,
        Err(e) => return respond_err(tx, id, ERR_UNKNOWN, &e.to_string()),
    };
    let gateway = gateway.with_endpoints(&cfg);
    let messages = [Msg::System(COMMITMSG_SYSTEM.into()), Msg::User(capped)];
    // Spawn the gateway call (mirrors `title.generate`): awaiting it inline would stall the
    // connection's dispatch loop for the duration of a model call.
    let tx = tx.clone();
    tokio::spawn(async move {
        match gateway.chat(&model, &messages, &[], 256).await {
            Ok(r) => respond(
                &tx,
                id,
                json!({ "message": sanitize_commit_message(&r.text) }),
            ),
            Err(e) => respond_err(&tx, id, ERR_UNKNOWN, &e.to_string()),
        }
    });
}

// ---------------------------------------------------------------------------
// model.catalog — per-model metadata (design wave-e/02)
// ---------------------------------------------------------------------------

/// Bundled fallback table: id-substring → best-known context window, for gateways that don't
/// expose a model-info endpoint. Prices are intentionally omitted here (they drift; the live
/// gateway probe supplies real per-token cost) — an id absent from both sources gets no metadata
/// fields at all (honest omission, VC-AC-17), never a guessed number.
const STATIC_CATALOG_JSON: &str = include_str!("model-catalog.json");

/// One model's metadata, any field `None` when unknown. Serialized with absent fields omitted.
#[derive(Clone, Default)]
struct ModelMeta {
    context_window: Option<u64>,
    input_price: Option<f64>,
    output_price: Option<f64>,
}

/// `model.catalog {}` → `{ models: [ { id, context_window?, input_price?, output_price?, source } ] }`.
/// Spawned (mirrors `title.generate`): the gateway probe is a network call that must not stall the
/// connection's dispatch loop. Result memoized ~10 min on `ServerState.catalog`.
async fn model_catalog(
    st: &Arc<ServerState>,
    tx: &mpsc::UnboundedSender<String>,
    id: Option<Value>,
) {
    {
        let guard = st.catalog.lock().await;
        if let Some((at, v)) = &*guard {
            if at.elapsed() < CATALOG_TTL {
                return respond(tx, id, v.clone());
            }
        }
    }
    let st = st.clone();
    let tx = tx.clone();
    tokio::spawn(async move {
        let v = build_catalog().await;
        {
            let mut guard = st.catalog.lock().await;
            *guard = Some((Instant::now(), v.clone()));
        }
        respond(&tx, id, v);
    });
}

/// Assemble the catalog: ids from the gateway's `/v1/models`, metadata enriched (in priority
/// order) from the gateway's `/model/info` probe (source `"gateway"`), else the bundled static
/// table (source `"static"`), else omitted. Never fabricates a field.
async fn build_catalog() -> Value {
    let static_table = parse_static_table(STATIC_CATALOG_JSON);
    let (base, key) = match (
        std::env::var("LITELLM_BASE_URL"),
        std::env::var("LITELLM_MASTER_KEY"),
    ) {
        (_, Err(_)) => {
            // No gateway configured: return the bundled table's own entries, honestly marked
            // `static`, so the IDE still has context windows for well-known ids offline.
            let models: Vec<Value> = static_table
                .iter()
                .map(|(m, cw)| json!({ "id": m, "context_window": cw, "source": "static" }))
                .collect();
            return json!({ "models": models });
        }
        (base, Ok(key)) => (base.unwrap_or_else(|_| "http://localhost:4000".into()), key),
    };
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .build()
        .unwrap_or_default();
    let gw_meta = probe_model_info(&client, &base, &key).await;
    let ids = probe_model_ids(&client, &base, &key).await;
    // If the gateway listed no ids (unreachable / empty), fall back to whatever `/model/info`
    // returned, then to the static table's ids — always show something honest.
    let ids: Vec<String> = if !ids.is_empty() {
        ids
    } else if !gw_meta.is_empty() {
        let mut k: Vec<String> = gw_meta.keys().cloned().collect();
        k.sort();
        k
    } else {
        static_table.iter().map(|(m, _)| m.clone()).collect()
    };
    let models: Vec<Value> = ids
        .iter()
        .map(|id| catalog_entry(id, gw_meta.get(id), &static_table))
        .collect();
    json!({ "models": models })
}

/// Build one catalog row for `id`, honest-omitting unknown fields. Gateway metadata wins; else the
/// static table supplies `context_window`; else no metadata fields (just `id` + `source`).
fn catalog_entry(id: &str, gw: Option<&ModelMeta>, static_table: &[(String, u64)]) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("id".into(), json!(id));
    match gw {
        Some(m)
            if m.context_window.is_some()
                || m.input_price.is_some()
                || m.output_price.is_some() =>
        {
            if let Some(cw) = m.context_window {
                obj.insert("context_window".into(), json!(cw));
            }
            if let Some(ip) = m.input_price {
                obj.insert("input_price".into(), json!(ip));
            }
            if let Some(op) = m.output_price {
                obj.insert("output_price".into(), json!(op));
            }
            obj.insert("source".into(), json!("gateway"));
        }
        _ => {
            // No live metadata — try the bundled table, else omit every field (never guess).
            if let Some(cw) = static_lookup(static_table, id) {
                obj.insert("context_window".into(), json!(cw));
            }
            obj.insert("source".into(), json!("static"));
        }
    }
    Value::Object(obj)
}

/// Parse the bundled `model-catalog.json` into `(match_substring, context_window)` rows, in file
/// order (first match wins, so specific patterns precede general ones).
fn parse_static_table(raw: &str) -> Vec<(String, u64)> {
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| v.get("models").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|m| {
            let pat = m.get("match").and_then(Value::as_str)?.to_string();
            let cw = m.get("context_window").and_then(Value::as_u64)?;
            Some((pat, cw))
        })
        .collect()
}

/// First static-table row whose `match` is a case-insensitive substring of `id`. `None` ⇒ unknown
/// id (the caller omits `context_window` rather than defaulting a placeholder).
fn static_lookup(table: &[(String, u64)], id: &str) -> Option<u64> {
    let lid = id.to_ascii_lowercase();
    table
        .iter()
        .find(|(pat, _)| lid.contains(&pat.to_ascii_lowercase()))
        .map(|(_, cw)| *cw)
}

/// Probe a LiteLLM-style `/model/info` endpoint → `id → ModelMeta`. Defensive: any failure (no such
/// endpoint, timeout, unexpected shape) yields an empty map, and the caller falls back to static.
async fn probe_model_info(
    client: &reqwest::Client,
    base: &str,
    key: &str,
) -> HashMap<String, ModelMeta> {
    let url = format!("{}/model/info", base.trim_end_matches('/'));
    let resp = match client.get(&url).bearer_auth(key).send().await {
        Ok(r) if r.status().is_success() => r,
        _ => return HashMap::new(),
    };
    let v: Value = match resp.json().await {
        Ok(v) => v,
        Err(_) => return HashMap::new(),
    };
    let mut out = HashMap::new();
    let rows = v
        .get("data")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for row in &rows {
        let Some(name) = row.get("model_name").and_then(Value::as_str) else {
            continue;
        };
        let info = row.get("model_info").cloned().unwrap_or(Value::Null);
        let num = |k: &str| info.get(k).and_then(Value::as_u64);
        let flt = |k: &str| info.get(k).and_then(Value::as_f64);
        let meta = ModelMeta {
            // Prefer the input window (what the usage ring measures against); fall back to max_tokens.
            context_window: num("max_input_tokens").or_else(|| num("max_tokens")),
            input_price: flt("input_cost_per_token"),
            output_price: flt("output_cost_per_token"),
        };
        out.insert(name.to_string(), meta);
    }
    out
}

/// Probe the gateway's `/v1/models` for the id list. Defensive: any failure yields an empty vec.
async fn probe_model_ids(client: &reqwest::Client, base: &str, key: &str) -> Vec<String> {
    let url = format!("{}/v1/models", base.trim_end_matches('/'));
    let resp = match client.get(&url).bearer_auth(key).send().await {
        Ok(r) if r.status().is_success() => r,
        _ => return vec![],
    };
    let v: Value = match resp.json().await {
        Ok(v) => v,
        Err(_) => return vec![],
    };
    let mut ids: Vec<String> = v
        .get("data")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|m| m.get("id").and_then(Value::as_str).map(String::from))
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids
}

/// Truncate `s` to at most `max` bytes on a char boundary (no allocation).
fn cap_bytes(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Clean a model reply into a session title: first non-empty line, surrounding quotes and
/// trailing punctuation flourishes stripped, single line, trimmed, capped at 60 chars. Pure —
/// unit-tested offline.
fn sanitize_title(raw: &str) -> String {
    let line = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let line = line
        .trim_matches(|c| c == '"' || c == '\'' || c == '`')
        .trim()
        .trim_end_matches(['.', '!', '?', ',', ';', ':'])
        .trim();
    line.chars().take(60).collect::<String>().trim().to_string()
}

/// Clean a model reply into a commit message: strip a wrapping ```fence``` if the whole reply is
/// one, drop surrounding blank lines and matching wrapping quotes, and cap at 500 chars. Unlike
/// `sanitize_title` this keeps multiple lines (summary + body). Pure — unit-tested offline.
fn sanitize_commit_message(raw: &str) -> String {
    let mut lines: Vec<&str> = raw.lines().collect();
    // Strip a wrapping code fence (```lang … ```) if the reply is fenced.
    if lines
        .first()
        .map(|l| l.trim_start().starts_with("```"))
        .unwrap_or(false)
    {
        lines.remove(0);
        if lines
            .last()
            .map(|l| l.trim().starts_with("```"))
            .unwrap_or(false)
        {
            lines.pop();
        }
    }
    let body = lines.join("\n");
    let body = body.trim();
    // Strip a single pair of matching wrapping quotes/backticks around the whole message.
    let body = body
        .strip_prefix('"')
        .and_then(|b| b.strip_suffix('"'))
        .or_else(|| body.strip_prefix('\'').and_then(|b| b.strip_suffix('\'')))
        .or_else(|| body.strip_prefix('`').and_then(|b| b.strip_suffix('`')))
        .unwrap_or(body)
        .trim();
    body.chars().take(500).collect()
}

fn approval_resolve(
    st: &Arc<ServerState>,
    tx: &mpsc::UnboundedSender<String>,
    id: Option<Value>,
    p: Value,
) {
    use auto_events::event::{ApproverId, Decision};
    let Some(sid) = p
        .get("session_id")
        .and_then(Value::as_str)
        .and_then(|s| Ulid::from_string(s).ok())
    else {
        return respond_err(tx, id, ERR_UNKNOWN, "bad session_id");
    };
    let session = match open_session(&st.workspace, sid) {
        Ok(s) => s,
        Err(e) => return respond_err(tx, id, ERR_UNKNOWN, &e.to_string()),
    };
    let ulid = |k: &str| {
        p.get(k)
            .and_then(Value::as_str)
            .and_then(|s| Ulid::from_string(s).ok())
            .unwrap_or(Ulid::nil())
    };
    // EVERYTHING that matters is derived from the hash-chained log keyed by call_id — the
    // client supplies ONLY the call_id and the decision. This closes three things at once:
    // a client cannot (a) mislabel a `git push` as a harmless `echo`, (b) approve a review
    // that was never staged (poisoning the audit log), or (c) pair a destructive review_id
    // with a benign call_id — because the review_id and command both come from the effect
    // that call_id actually staged.
    let call_id = ToolCallId(ulid("call_id"));
    let Some(staged) = staged_review(&session, call_id) else {
        return respond_err(tx, id, ERR_UNKNOWN, "no staged review for call_id");
    };
    // The proposer is always the agent in autocode; the checker is fixed server-side to the
    // IDE user. Client cannot weaken either identity (a client-supplied maker could only make
    // the guard stricter, so it is ignored).
    let maker = ApproverId("agent".to_string());
    let decision = match p.get("decision").and_then(Value::as_str) {
        Some("approved") => Decision::Approved,
        Some("rejected") => Decision::Rejected,
        _ => Decision::Deferred,
    };
    match review::resolve(
        &session,
        staged.review_id,
        staged.effect_id,
        &staged.program,
        &staged.args,
        &maker,
        &ApproverId("user:ide".into()),
        decision,
    ) {
        Ok(d) => respond(
            tx,
            id,
            json!({ "decision": match d {
                Decision::Approved => "approved",
                Decision::Rejected => "rejected",
                Decision::Deferred => "deferred",
            }}),
        ),
        Err(review::ResolveError::SelfApproval) => {
            respond_err(tx, id, ERR_SELF_APPROVAL, "self_approval_refused")
        }
    }
}

fn report_json(r: &RunReport) -> Value {
    json!({
        "finished": r.finished,
        // The model this run actually used — lets the IDE confirm the mid-session switch took
        // effect on the very turn it reports on (per-turn model id, alongside RoutingDecision).
        "model": r.model,
        "rounds": r.rounds,
        "tool_calls": r.tool_calls,
        "edits": r.edits,
        "commands": r.commands,
        "input_tokens": r.input_tokens,
        "output_tokens": r.output_tokens,
        "wall_ms": r.wall_ms,
        "final_text": r.final_text,
        "events": r.events,
        "chain_ok": r.chain_ok,
        "error": r.error,
        "verified": r.verified,
    })
}

fn store_root(workspace: &Path) -> PathBuf {
    std::env::var("AUTO_STATE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| workspace.join(".auto").join("sessions"))
}

/// Read-only current-branch name from `.git/HEAD` (`ref: refs/heads/X` → `X`); `None` when
/// detached, unborn, or there's no `.git`. Dependency-free; never shells out to git.
fn git_branch(workspace: &Path) -> Option<String> {
    let head = std::fs::read_to_string(workspace.join(".git").join("HEAD")).ok()?;
    let name = head.trim().strip_prefix("ref: refs/heads/")?;
    Some(name.to_string())
}

/// Run a read-only `git -C <workspace> <args>` with no inherited stdin. `None` when git is
/// missing or the command failed (e.g. not a repo) — callers treat that as "no git info".
fn git_output(workspace: &Path, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(workspace)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Parse `git status --porcelain=v1` into `(path, short_status)` pairs. Each line is
/// `XY PATH` (renames as `orig -> new`; we keep the destination). Short status is `??` for
/// untracked, else the first meaningful XY char ("M", "A", "D", "R", …).
fn parse_porcelain(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|line| {
            if line.len() < 4 {
                return None;
            }
            let xy = &line[..2];
            let rest = &line[3..];
            let path = rest.rsplit(" -> ").next().unwrap_or(rest).to_string();
            let status = if xy == "??" {
                "??".to_string()
            } else {
                xy.chars()
                    .find(|c| !c.is_whitespace())
                    .unwrap_or('?')
                    .to_string()
            };
            Some((path, status))
        })
        .collect()
}

/// Sum `git diff --numstat` output into `(insertions, deletions)`. Lines are
/// `<ins>\t<del>\t<path>`; binary files report `-` and count as 0.
fn parse_numstat(out: &str) -> (u64, u64) {
    let (mut ins, mut del) = (0u64, 0u64);
    for line in out.lines() {
        let mut f = line.split('\t');
        ins += f.next().unwrap_or("").parse::<u64>().unwrap_or(0);
        del += f.next().unwrap_or("").parse::<u64>().unwrap_or(0);
    }
    (ins, del)
}

/// Read-only workspace git summary for the fleet view: branch (from `.git/HEAD`), changed
/// files, and staged+unstaged line churn. Not a repo / git missing → empty shape, never error.
fn git_status(workspace: &Path) -> Value {
    // `-- .` confines every query to the workspace subtree even when the workspace sits
    // inside a larger enclosing repo.
    let files: Vec<Value> = match git_output(workspace, &["status", "--porcelain=v1", "--", "."]) {
        Some(out) => parse_porcelain(&out)
            .into_iter()
            .map(|(path, status)| json!({ "path": path, "status": status }))
            .collect(),
        None => vec![],
    };
    // Unstaged + staged churn, summed.
    let (mut ins, mut del) = (0u64, 0u64);
    for args in [
        &["diff", "--numstat", "--", "."][..],
        &["diff", "--cached", "--numstat", "--", "."][..],
    ] {
        if let Some(out) = git_output(workspace, args) {
            let (i, d) = parse_numstat(&out);
            ins += i;
            del += d;
        }
    }
    json!({
        "branch": git_branch(workspace),
        "files": files,
        "insertions": ins,
        "deletions": del,
    })
}

/// Cap for `git.diff` output: 512 KiB, `truncated:true` when the diff exceeds it.
const DIFF_CAP: usize = 512 * 1024;

/// Accept only a plain git revision range: a run of `[A-Za-z0-9._/-]`, not starting with `-`
/// (so it can never be read as a flag) and with no `:` (pathspec magic). Since `.` is inside the
/// char class, the optional `..`/`...` separator is already covered by the base run — the check
/// reduces to "non-empty, no leading dash, allowed chars only".
fn valid_diff_range(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'))
}

/// Read-only `git diff`, optionally scoped to one already-validated path. With `ignore_ws` the
/// argv gains `-w` (whitespace-only changes vanish); with `range` (already validated) the diff is
/// of that committed revision range instead of working-tree-vs-HEAD. Output is capped at
/// [`DIFF_CAP`]; `None` from git (e.g. a nonexistent ref) yields an empty diff.
fn git_diff(
    workspace: &Path,
    path: Option<&str>,
    ignore_ws: bool,
    range: Option<&str>,
) -> (String, bool) {
    let mut args: Vec<&str> = vec!["diff"];
    if ignore_ws {
        args.push("-w");
    }
    if let Some(r) = range {
        args.push(r);
    }
    args.push("--");
    args.push(path.unwrap_or("."));
    let out = git_output(workspace, &args).unwrap_or_default();
    if out.len() > DIFF_CAP {
        let mut end = DIFF_CAP;
        while !out.is_char_boundary(end) {
            end -= 1;
        }
        (out[..end].to_string(), true)
    } else {
        (out, false)
    }
}

// ---------------------------------------------------------------------------
// Human-gated repo actions: git.commit / git.pr_create (design wave-e/03, option a)
//
// These are NOT agent effects. A human clicked a button in the IDE; the product acts on their
// behalf in the workspace, the same trust category as `fs.write` — no maker/checker, no
// EffectBroker (the caller is not a Tool). Every call still writes an append-only audit entry
// (P3, "everything is an event"), so no git mutation escapes the trace. They are reachable ONLY
// from the human RPC dispatch: no agent-loop module names them (VC-AC-16, tests/conformance.rs).
// ---------------------------------------------------------------------------

/// True iff `workspace` is inside a git work tree (`git rev-parse --is-inside-work-tree`). Both
/// human repo actions refuse otherwise, rather than shelling out into a non-repo.
fn is_git_repo(workspace: &Path) -> bool {
    git_output(workspace, &["rev-parse", "--is-inside-work-tree"])
        .map(|s| s.trim() == "true")
        .unwrap_or(false)
}

/// Append one human repo-action audit record to `<workspace>/.auto/repo-ops.jsonl` (append-only,
/// one JSON object per line). This is the minimal audit file the design (§4) calls for: actor is
/// always `human:ide`, and only *successful* mutations are recorded, so the file is a faithful
/// trace of what the product did to the repo on the human's behalf.
fn audit_repo_op(workspace: &Path, entry: Value) {
    use std::io::Write;
    let dir = workspace.join(".auto");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let mut rec = json!({ "ts": ts, "actor": "human:ide" });
    if let (Some(o), Some(e)) = (rec.as_object_mut(), entry.as_object()) {
        for (k, v) in e {
            o.insert(k.clone(), v.clone());
        }
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("repo-ops.jsonl"))
    {
        let _ = writeln!(f, "{rec}");
    }
}

/// Run a mutating `git -C <workspace> <args>` (no inherited stdin). `Ok(stdout)` on success,
/// `Err(stderr-or-reason)` otherwise — unlike `git_output`, callers here need the failure text.
fn git_run(workspace: &Path, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(workspace)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("git unavailable: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(if err.trim().is_empty() {
            "git command failed".into()
        } else {
            err.trim().to_string()
        })
    }
}

/// Extra `-c user.name=… -c user.email=…` args to prepend to `git commit`, or empty. The repo's
/// own EFFECTIVE identity wins when set — `git config user.{name,email}` (no `--local`) resolves the
/// full local → global → system precedence chain, i.e. exactly what `git commit` would use — so a
/// developer's global identity is honored rather than being masked by the neutral fallback. Only
/// when neither name nor email resolves does it fall back to the neutral, non-AI identity
/// `autocode-ide <ide@local>` (design §3: "repo config if set, else a neutral").
/// Returned owned so the caller can borrow `&str`s into the argv.
fn commit_identity_args(workspace: &Path) -> Vec<String> {
    let effective = |k: &str| {
        git_output(workspace, &["config", k])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    match (effective("user.name"), effective("user.email")) {
        (Some(_), Some(_)) => vec![],
        _ => vec![
            "-c".into(),
            "user.name=autocode-ide".into(),
            "-c".into(),
            "user.email=ide@local".into(),
        ],
    }
}

/// `git.commit {message, paths?}` → `{sha}`. Stages the named `paths` (or all working-tree changes
/// when omitted) and commits with `message` in the workspace. Human-only surface; audited.
fn git_commit(workspace: &Path, tx: &mpsc::UnboundedSender<String>, id: Option<Value>, p: Value) {
    let message = p
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if message.is_empty() {
        return respond_err(tx, id, ERR_UNKNOWN, "commit message must be non-empty");
    }
    if !is_git_repo(workspace) {
        return respond_err(tx, id, ERR_UNKNOWN, "not a git repository");
    }
    // Optional path subset. Absent ⇒ all working-tree changes. `--` is always used so a path can
    // never be read as a flag/pathspec-magic; a `:`-prefixed entry (pathspec magic) is refused.
    let paths: Vec<String> = p
        .get("paths")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    if paths.iter().any(|f| f.starts_with(':')) {
        return respond_err(tx, id, ERR_PATH, "paths must be literal workspace paths");
    }
    // Stage: named paths (`git add -- <paths>`) or everything (`git add -A`).
    let stage_res = if paths.is_empty() {
        git_run(workspace, &["add", "-A"])
    } else {
        let mut args = vec!["add", "--"];
        args.extend(paths.iter().map(String::as_str));
        git_run(workspace, &args)
    };
    if let Err(e) = stage_res {
        return respond_err(tx, id, ERR_UNKNOWN, &e);
    }
    // Commit. Identity prepended only when the repo has none. When paths were given, the commit is
    // pathspec-scoped so only those paths land (other staged changes are left for a later commit).
    let ident = commit_identity_args(workspace);
    let mut args: Vec<&str> = ident.iter().map(String::as_str).collect();
    args.extend(["-c", "commit.gpgsign=false", "commit", "-m", message]);
    if !paths.is_empty() {
        args.push("--");
        args.extend(paths.iter().map(String::as_str));
    }
    if let Err(e) = git_run(workspace, &args) {
        return respond_err(tx, id, ERR_UNKNOWN, &e);
    }
    let sha = git_output(workspace, &["rev-parse", "HEAD"])
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    audit_repo_op(workspace, json!({ "op": "commit", "sha": sha }));
    respond(tx, id, json!({ "sha": sha }));
}

/// The `gh` binary name, overridable via `AUTOCODE_GH_BIN` (tests point it at a nonexistent binary
/// to exercise the gh-absent branch without touching the network).
fn gh_bin() -> String {
    std::env::var("AUTOCODE_GH_BIN")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "gh".into())
}

/// True iff `<gh_bin> --version` runs successfully (presence detection, no network).
fn gh_available(bin: &str) -> bool {
    std::process::Command::new(bin)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Pre-flight gate for `git.pr_create`, shared with tests: empty title (`-32092`), non-repo
/// (`-32092`), and gh-absent (`-32095`, the structured disabled state) all refuse before any
/// network call. `Ok(())` ⇒ proceed to `gh pr create`.
fn pr_preflight(workspace: &Path, title: &str, gh_bin: &str) -> Result<(), (i64, &'static str)> {
    if title.trim().is_empty() {
        return Err((ERR_UNKNOWN, "pr title must be non-empty"));
    }
    if !is_git_repo(workspace) {
        return Err((ERR_UNKNOWN, "not a git repository"));
    }
    if !gh_available(gh_bin) {
        // Structured, distinct code: the IDE renders "Open PR" disabled with an honest reason
        // rather than a silently-failing call or a fabricated URL (VC-AC-18).
        return Err((ERR_GH_ABSENT, "gh CLI not installed"));
    }
    Ok(())
}

/// `git.pr_create {title, body, branch?}` → `{url, number}` or, when `gh` is absent, the structured
/// `-32095` disabled state. Human-only surface; audited. Spawned (mirrors `title.generate`) because
/// `gh pr create` is a network call that must not stall the dispatch loop.
fn git_pr_create(
    workspace: &Path,
    tx: &mpsc::UnboundedSender<String>,
    id: Option<Value>,
    p: Value,
) {
    let title = p
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let bin = gh_bin();
    if let Err((code, msg)) = pr_preflight(workspace, &title, &bin) {
        return respond_err(tx, id, code, msg);
    }
    let body = p
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let branch = p.get("branch").and_then(Value::as_str).map(String::from);
    let workspace = workspace.to_path_buf();
    let tx = tx.clone();
    tokio::spawn(async move {
        let out = tokio::task::spawn_blocking(move || {
            let mut args: Vec<String> = vec![
                "pr".into(),
                "create".into(),
                "--title".into(),
                title,
                "--body".into(),
                body,
            ];
            if let Some(b) = &branch {
                args.push("--head".into());
                args.push(b.clone());
            }
            let argv: Vec<&str> = args.iter().map(String::as_str).collect();
            // gh has no global `-C` flag (unlike git) — point it at the repo via cwd.
            let res = std::process::Command::new(&bin)
                .current_dir(&workspace)
                .args(&argv)
                .stdin(std::process::Stdio::null())
                .output();
            (workspace, res)
        })
        .await;
        let (workspace, res) = match out {
            Ok(v) => v,
            Err(e) => return respond_err(&tx, id, ERR_UNKNOWN, &format!("gh spawn failed: {e}")),
        };
        match res {
            Ok(o) if o.status.success() => {
                let url = String::from_utf8_lossy(&o.stdout)
                    .trim()
                    .lines()
                    .last()
                    .unwrap_or("")
                    .to_string();
                let number = url.rsplit('/').next().and_then(|s| s.parse::<u64>().ok());
                audit_repo_op(
                    &workspace,
                    json!({ "op": "pr_create", "url": url, "pr_number": number }),
                );
                respond(&tx, id, json!({ "url": url, "number": number }));
            }
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr);
                respond_err(
                    &tx,
                    id,
                    ERR_UNKNOWN,
                    if err.trim().is_empty() {
                        "gh pr create failed"
                    } else {
                        err.trim()
                    },
                );
            }
            Err(e) => respond_err(&tx, id, ERR_UNKNOWN, &format!("gh unavailable: {e}")),
        }
    });
}

// ---------------------------------------------------------------------------
// PR reviewer loop: pr.status / pr.comments / pr.comment_reply (design wave-e/03
// §reviewer-loop, the DESIGN-DELTA-1635 prState lifecycle null→creating→open).
//
// `pr.status`/`pr.comments` are read-only projections of `gh`; `pr.comment_reply` is a
// human-only *write* (same trust + audit category as `git.commit`: it appends a `pr_reply`
// line to `repo-ops.jsonl`, actor `human:ide`, no maker/checker — the human is the terminal
// authority). All three are reachable ONLY from the human RPC dispatch; no agent/Tool path
// names them (VC-AC-16 boundary, tests/conformance.rs). `gh` absent → the same structured
// `-32095` disabled state as `git.pr_create` (never a fabricated PR — VC-AC-18). gh is
// invoked with `current_dir(workspace)` so it resolves the repo (and the `{owner}/{repo}`
// api placeholders) from the working tree.
// ---------------------------------------------------------------------------

/// Map a `gh pr view --json …` result to the `pr.status` shape. Pure (canned-JSON testable).
/// No PR for the branch is the **success** `{state:"none"}` case, *not* an error — gh exits
/// non-zero with "no pull requests found", which we detect here; any other failure propagates.
/// gh's UPPERCASE `state`/`reviewDecision` are lowercased; every optional field is omitted when
/// gh doesn't provide it (0 = omit, don't fake).
fn pr_status_from_gh(success: bool, stdout: &str, stderr: &str) -> Result<Value, String> {
    if !success {
        if stderr
            .to_ascii_lowercase()
            .contains("no pull requests found")
        {
            return Ok(json!({ "state": "none" }));
        }
        return Err(if stderr.trim().is_empty() {
            "gh pr view failed".into()
        } else {
            stderr.trim().to_string()
        });
    }
    let v: Value =
        serde_json::from_str(stdout).map_err(|e| format!("gh pr view: bad json: {e}"))?;
    let mut out = serde_json::Map::new();
    let state = v
        .get("state")
        .and_then(Value::as_str)
        .map(|s| s.to_ascii_lowercase());
    out.insert("state".into(), json!(state.as_deref().unwrap_or("none")));
    if let Some(n) = v.get("number").and_then(Value::as_u64) {
        out.insert("number".into(), json!(n));
    }
    if let Some(u) = v
        .get("url")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        out.insert("url".into(), json!(u));
    }
    if let Some(t) = v
        .get("title")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        out.insert("title".into(), json!(t));
    }
    if let Some(d) = v
        .get("reviewDecision")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        out.insert("review_decision".into(), json!(d.to_ascii_lowercase()));
    }
    if let Some(c) = v.get("comments").and_then(Value::as_array) {
        out.insert("comments_count".into(), json!(c.len()));
    }
    Ok(Value::Object(out))
}

/// Merge GitHub REST review-comments + issue-comments JSON arrays into the `pr.comments` shape:
/// newest-first, capped at 100. Pure (canned-JSON testable). Fields gh doesn't provide are
/// omitted, never faked — issue comments carry no `path`/`line`, and REST carries no `resolved`
/// (resolution lives only in GraphQL), so `resolved` is omitted throughout.
fn parse_pr_comments(review_json: &str, issue_json: &str) -> Value {
    fn collect(json: &str, with_loc: bool, out: &mut Vec<Value>) {
        let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(json) else {
            return;
        };
        for c in arr {
            let mut m = serde_json::Map::new();
            if let Some(cid) = c.get("id").and_then(Value::as_i64) {
                m.insert("id".into(), json!(cid));
            }
            if let Some(a) = c
                .get("user")
                .and_then(|u| u.get("login"))
                .and_then(Value::as_str)
            {
                m.insert("author".into(), json!(a));
            }
            if let Some(b) = c.get("body").and_then(Value::as_str) {
                m.insert("body".into(), json!(b));
            }
            if with_loc {
                if let Some(pth) = c.get("path").and_then(Value::as_str) {
                    m.insert("path".into(), json!(pth));
                }
                if let Some(l) = c.get("line").and_then(Value::as_u64) {
                    m.insert("line".into(), json!(l));
                }
            }
            if let Some(t) = c.get("created_at").and_then(Value::as_str) {
                m.insert("created_at".into(), json!(t));
            }
            out.push(Value::Object(m));
        }
    }
    let mut all = Vec::new();
    collect(review_json, true, &mut all);
    collect(issue_json, false, &mut all);
    // Newest-first by created_at (ISO-8601 sorts lexicographically == chronologically; a
    // missing timestamp sorts last). Then cap at the 100 newest.
    all.sort_by(|a, b| {
        let ta = a.get("created_at").and_then(Value::as_str).unwrap_or("");
        let tb = b.get("created_at").and_then(Value::as_str).unwrap_or("");
        tb.cmp(ta)
    });
    all.truncate(100);
    json!({ "comments": all })
}

/// Pull the `html_url` a `gh api` comment-create response returns (the `{url}` of `pr.comment_reply`).
/// Pure/testable. `None` when the response has no `html_url` string.
fn extract_html_url(json: &str) -> Option<String> {
    serde_json::from_str::<Value>(json)
        .ok()
        .and_then(|v| v.get("html_url").and_then(Value::as_str).map(String::from))
}

/// `pr.status {branch?}` → `{state, number?, url?, title?, review_decision?, comments_count?}`.
/// Read-only; `gh` absent → `-32095`; no PR → `{state:"none"}` (not an error). Spawned (network).
fn pr_status(workspace: &Path, tx: &mpsc::UnboundedSender<String>, id: Option<Value>, p: Value) {
    let bin = gh_bin();
    if !gh_available(&bin) {
        return respond_err(tx, id, ERR_GH_ABSENT, "gh CLI not installed");
    }
    let branch = p
        .get("branch")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let workspace = workspace.to_path_buf();
    let tx = tx.clone();
    tokio::spawn(async move {
        let out = tokio::task::spawn_blocking(move || {
            let mut args: Vec<String> = vec!["pr".into(), "view".into()];
            if let Some(b) = &branch {
                args.push(b.clone());
            }
            args.push("--json".into());
            args.push("state,number,url,title,reviewDecision,comments".into());
            let argv: Vec<&str> = args.iter().map(String::as_str).collect();
            std::process::Command::new(&bin)
                .current_dir(&workspace)
                .args(&argv)
                .stdin(std::process::Stdio::null())
                .output()
        })
        .await;
        match out {
            Ok(Ok(o)) => {
                let stdout = String::from_utf8_lossy(&o.stdout);
                let stderr = String::from_utf8_lossy(&o.stderr);
                match pr_status_from_gh(o.status.success(), &stdout, &stderr) {
                    Ok(v) => respond(&tx, id, v),
                    Err(e) => respond_err(&tx, id, ERR_UNKNOWN, &e),
                }
            }
            Ok(Err(e)) => respond_err(&tx, id, ERR_UNKNOWN, &format!("gh unavailable: {e}")),
            Err(e) => respond_err(&tx, id, ERR_UNKNOWN, &format!("gh spawn failed: {e}")),
        }
    });
}

/// `pr.comments {number}` → `{comments: [{id, author, body, path?, line?, created_at, resolved?}]}`.
/// Merges REST review-comments + issue-comments, newest 100. `gh` absent → `-32095`. Spawned.
fn pr_comments(workspace: &Path, tx: &mpsc::UnboundedSender<String>, id: Option<Value>, p: Value) {
    let Some(number) = p.get("number").and_then(Value::as_u64).filter(|n| *n > 0) else {
        return respond_err(tx, id, ERR_UNKNOWN, "number must be a positive integer");
    };
    let bin = gh_bin();
    if !gh_available(&bin) {
        return respond_err(tx, id, ERR_GH_ABSENT, "gh CLI not installed");
    }
    let workspace = workspace.to_path_buf();
    let tx = tx.clone();
    tokio::spawn(async move {
        let res = tokio::task::spawn_blocking(move || {
            let get = |endpoint: String| -> Option<String> {
                let out = std::process::Command::new(&bin)
                    .current_dir(&workspace)
                    .args(["api", &endpoint, "-f", "per_page=100"])
                    .stdin(std::process::Stdio::null())
                    .output()
                    .ok()?;
                out.status
                    .success()
                    .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
            };
            let review = get(format!("repos/{{owner}}/{{repo}}/pulls/{number}/comments"));
            let issue = get(format!("repos/{{owner}}/{{repo}}/issues/{number}/comments"));
            (review, issue)
        })
        .await;
        match res {
            Ok((review, issue)) => {
                if review.is_none() && issue.is_none() {
                    return respond_err(
                        &tx,
                        id,
                        ERR_UNKNOWN,
                        "gh api: could not fetch PR comments",
                    );
                }
                respond(
                    &tx,
                    id,
                    parse_pr_comments(
                        review.as_deref().unwrap_or("[]"),
                        issue.as_deref().unwrap_or("[]"),
                    ),
                );
            }
            Err(e) => respond_err(&tx, id, ERR_UNKNOWN, &format!("gh spawn failed: {e}")),
        }
    });
}

/// `pr.comment_reply {number, comment_id?, body}` → `{url}`. Human-only write (audited `pr_reply`).
/// `comment_id` present ⇒ reply to that review comment; else post an issue comment. `gh` absent →
/// `-32095`. Spawned (network).
fn pr_comment_reply(
    workspace: &Path,
    tx: &mpsc::UnboundedSender<String>,
    id: Option<Value>,
    p: Value,
) {
    let Some(number) = p.get("number").and_then(Value::as_u64).filter(|n| *n > 0) else {
        return respond_err(tx, id, ERR_UNKNOWN, "number must be a positive integer");
    };
    let body = p
        .get("body")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if body.is_empty() {
        return respond_err(tx, id, ERR_UNKNOWN, "reply body must be non-empty");
    }
    let body = body.to_string();
    let comment_id = p
        .get("comment_id")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0);
    let bin = gh_bin();
    if !gh_available(&bin) {
        return respond_err(tx, id, ERR_GH_ABSENT, "gh CLI not installed");
    }
    let workspace = workspace.to_path_buf();
    let tx = tx.clone();
    tokio::spawn(async move {
        let out = tokio::task::spawn_blocking(move || {
            let endpoint = match comment_id {
                Some(cid) => {
                    format!("repos/{{owner}}/{{repo}}/pulls/{number}/comments/{cid}/replies")
                }
                None => format!("repos/{{owner}}/{{repo}}/issues/{number}/comments"),
            };
            let res = std::process::Command::new(&bin)
                .current_dir(&workspace)
                .args([
                    "api",
                    "--method",
                    "POST",
                    &endpoint,
                    "-f",
                    &format!("body={body}"),
                ])
                .stdin(std::process::Stdio::null())
                .output();
            (workspace, res)
        })
        .await;
        let (workspace, res) = match out {
            Ok(v) => v,
            Err(e) => return respond_err(&tx, id, ERR_UNKNOWN, &format!("gh spawn failed: {e}")),
        };
        match res {
            Ok(o) if o.status.success() => {
                let url = extract_html_url(&String::from_utf8_lossy(&o.stdout)).unwrap_or_default();
                audit_repo_op(
                    &workspace,
                    json!({ "op": "pr_reply", "url": url, "pr_number": number }),
                );
                respond(&tx, id, json!({ "url": url }));
            }
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr);
                respond_err(
                    &tx,
                    id,
                    ERR_UNKNOWN,
                    if err.trim().is_empty() {
                        "gh api reply failed"
                    } else {
                        err.trim()
                    },
                );
            }
            Err(e) => respond_err(&tx, id, ERR_UNKNOWN, &format!("gh unavailable: {e}")),
        }
    });
}

fn open_session(workspace: &Path, id: Ulid) -> anyhow::Result<auto_session::Session> {
    let store = auto_session::SessionStore::new(store_root(workspace))?;
    Ok(store.open(id)?)
}

/// A staged review reconstructed from the session log: the review_id, and the command that was
/// actually staged. Everything the approval endpoint trusts.
struct StagedReview {
    review_id: Ulid,
    /// The effect the review gates — the subject the `ApprovalDecision` attaches to.
    effect_id: EffectId,
    program: String,
    args: Vec<String>,
}

/// Reconstruct the staged review for `call_id` from the hash-chained log. Requires that the
/// effect was genuinely `StagedForReview` (a direct-safe or denied effect has no pending
/// approval), and pairs it with the `ReviewProposed` naming that same `effect_id` — so the
/// review_id and effect_id are derived, not client-supplied. `None` ⇒ not a real pending review.
fn staged_review(session: &auto_session::Session, call_id: ToolCallId) -> Option<StagedReview> {
    use auto_effect::Band;
    use auto_events::event::Event;
    let events = session.read_all().ok()?;
    let mut found: Option<(EffectId, String, Vec<String>)> = None;
    for env in &events {
        match &env.kind {
            Event::EffectClassified {
                effect_id,
                tool_call_id,
                request,
                band,
            } if *tool_call_id == call_id && matches!(band, Band::StagedForReview { .. }) => {
                let program = request
                    .params
                    .get("program")
                    .and_then(Value::as_str)?
                    .to_string();
                let args = request
                    .params
                    .get("args")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                found = Some((*effect_id, program, args));
            }
            // `ReviewProposed` names the effect it gates, so the review is joined to the
            // staging `EffectClassified` by effect_id rather than by emission adjacency.
            Event::ReviewProposed {
                review_id,
                effect_id,
                ..
            } if found.as_ref().is_some_and(|(eid, _, _)| eid == effect_id) => {
                let (effect_id, program, args) = found?;
                return Some(StagedReview {
                    review_id: *review_id,
                    effect_id,
                    program,
                    args,
                });
            }
            _ => {}
        }
    }
    None
}

// ---------------------------------------------------------------------------
// attachment.save — composer paste (PATTERNS.md #26, human fs.write action)
//
// Ported from t3code's `attachmentStore.ts`/`attachmentPaths.ts` (per-thread path scoping,
// safe-extension allowlist, traversal-safe name handling), adapted to our shape: t3code always
// writes under a server-minted UUID id and only uses the caller's filename to *infer an
// extension* (`imageMime.ts`'s `inferImageExtension`); we're asked to keep the human-supplied
// name (for the `@path` composer reference), so the sanitizer below is a name-only rewrite of
// their traversal logic rather than a copy of `resolveAttachmentPathById`. Because the sanitized
// name is always joined as a single, separator-free path component, t3code's "still-escaping
// after normalize ⇒ refuse" branch collapses into a no-op here: reducing straight to the last
// path segment is exactly as safe (join() can't escape on a component with no separators) while
// also matching the one case the spec calls out — `a/../b.png` sanitizes to `b.png`, it isn't
// refused, same choice t3code's `normalizeAttachmentRelativePath` makes for that input.
// ---------------------------------------------------------------------------

/// Size cap for a saved attachment (decoded bytes). Beyond this, `attachment.save` refuses.
const ATTACHMENT_MAX_BYTES: usize = 8 * 1024 * 1024;

/// Extensions `attachment.save` accepts (mirrors t3code's `SAFE_IMAGE_FILE_EXTENSIONS`, trimmed
/// to what our agents can actually consume: images + a couple of plain-text doc formats).
const ATTACHMENT_ALLOWED_EXTENSIONS: &[&str] =
    &["png", "jpg", "jpeg", "gif", "webp", "pdf", "txt", "md"];

/// `attachment.save {session_id?, name, data_base64}` → `{path, bytes}` — a human composer-paste
/// action (`fs.write` trust category: no maker/checker, no kernel events, same stance as
/// `git.commit`/`git.pr_create`). Writes workspace-confined to
/// `.auto/attachments/<session_id|"shared">/<sanitized-name>`, deduping on collision, and returns
/// the workspace-relative path so a composer can inject `@{path}` into a prompt.
fn attachment_save(
    workspace: &Path,
    tx: &mpsc::UnboundedSender<String>,
    id: Option<Value>,
    p: Value,
) {
    let Some(raw_name) = p.get("name").and_then(Value::as_str) else {
        return respond_err(tx, id, ERR_UNKNOWN, "name required");
    };
    let Some(data_b64) = p.get("data_base64").and_then(Value::as_str) else {
        return respond_err(tx, id, ERR_UNKNOWN, "data_base64 required");
    };
    let scope = match p.get("session_id").and_then(Value::as_str) {
        Some(s) if !s.trim().is_empty() => match sanitize_attachment_segment(s) {
            Some(seg) => seg,
            None => return respond_err(tx, id, ERR_UNKNOWN, "invalid session_id"),
        },
        _ => "shared".to_string(),
    };
    let Some(name) = sanitize_attachment_segment(raw_name) else {
        return respond_err(tx, id, ERR_UNKNOWN, "invalid name");
    };
    if !has_allowed_attachment_extension(&name) {
        return respond_err(tx, id, ERR_UNKNOWN, "extension not allowed");
    }
    let bytes = match decode_attachment_base64(data_b64) {
        Ok(b) => b,
        Err(e) => return respond_err(tx, id, ERR_UNKNOWN, e),
    };

    let dir_rel = format!(".auto/attachments/{scope}");
    let dir = workspace.join(&dir_rel);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return respond_err(tx, id, ERR_UNKNOWN, &format!("workspace not writable: {e}"));
    }
    let Some(final_name) = dedupe_attachment_name(&dir, &name) else {
        return respond_err(tx, id, ERR_UNKNOWN, "too many name collisions");
    };
    let target = dir.join(&final_name);
    match std::fs::write(&target, &bytes) {
        Ok(()) => respond(
            tx,
            id,
            json!({ "path": format!("{dir_rel}/{final_name}"), "bytes": bytes.len() }),
        ),
        Err(e) => respond_err(tx, id, ERR_UNKNOWN, &format!("workspace not writable: {e}")),
    }
}

/// Reduce a raw client-supplied name/id to one safe path segment: split on either separator
/// (t3code's `attachmentPaths.ts` normalizes `\\` alongside `/`), keep only the last piece, strip
/// a leading run of dots (hidden-file / relative-marker prefix), refuse NUL bytes or an
/// empty result. Used for both the attachment file name and the `session_id` scope directory.
fn sanitize_attachment_segment(raw: &str) -> Option<String> {
    if raw.contains('\0') {
        return None;
    }
    let last = raw.split(['/', '\\']).next_back().unwrap_or("");
    let cleaned = last.trim().trim_start_matches('.');
    if cleaned.is_empty() {
        return None;
    }
    Some(cleaned.to_string())
}

/// Case-insensitive extension check against `ATTACHMENT_ALLOWED_EXTENSIONS`. No extension at all
/// (e.g. a name reduced to just dots) never matches.
fn has_allowed_attachment_extension(name: &str) -> bool {
    name.rsplit_once('.')
        .map(|(_, ext)| ATTACHMENT_ALLOWED_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Decode a base64 attachment payload, whitespace stripped first (t3code's `imageMime.ts` does
/// the same before decoding a pasted data URL). Refuses oversized input before decoding (so a
/// garbage multi-hundred-MB string is rejected on length, not after allocating) and refuses a
/// decoded payload over `ATTACHMENT_MAX_BYTES`.
fn decode_attachment_base64(raw: &str) -> Result<Vec<u8>, &'static str> {
    use base64::Engine as _;
    let compact: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.is_empty() {
        return Err("data_base64 required");
    }
    // base64 expands ~4/3; refuse anything whose *encoded* length alone already implies it would
    // decode past the cap.
    let max_encoded = (ATTACHMENT_MAX_BYTES / 3 + 1) * 4 + 8;
    if compact.len() > max_encoded {
        return Err("attachment exceeds 8 MiB limit");
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(compact.as_bytes())
        .map_err(|_| "invalid base64 data")?;
    if bytes.len() > ATTACHMENT_MAX_BYTES {
        return Err("attachment exceeds 8 MiB limit");
    }
    Ok(bytes)
}

/// t3code-style collision handling: `name` if free, else `-1`/`-2`/… inserted before the
/// extension until a free slot is found. `None` only if thousands of collisions already exist.
fn dedupe_attachment_name(dir: &Path, name: &str) -> Option<String> {
    if !dir.join(name).exists() {
        return Some(name.to_string());
    }
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    for n in 1..10_000u32 {
        let candidate = if ext.is_empty() {
            format!("{stem}-{n}")
        } else {
            format!("{stem}-{n}.{ext}")
        };
        if !dir.join(&candidate).exists() {
            return Some(candidate);
        }
    }
    None
}

/// Resolve a workspace-relative path, refusing absolutes and `..`, THEN confirming the real
/// (symlink-resolved) location is still inside the workspace — a symlink in the tree cannot
/// be used to read/write outside it. For a not-yet-existing file (fs.write) the parent must
/// exist and resolve inside; the leaf name is appended after the check.
fn ws_path(workspace: &Path, p: &Value) -> Result<PathBuf, &'static str> {
    let rel = p
        .get("path")
        .and_then(Value::as_str)
        .ok_or("path required")?;
    let rp = Path::new(rel);
    if rp.is_absolute()
        || rp
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
    {
        return Err("path escapes workspace");
    }
    let ws_real = workspace
        .canonicalize()
        .map_err(|_| "workspace unavailable")?;
    let joined = ws_real.join(rp);
    // Canonicalize the deepest existing ancestor; anything below it is a new leaf.
    let mut probe = joined.clone();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let real = loop {
        match probe.canonicalize() {
            Ok(c) => break c,
            Err(_) => match probe.file_name() {
                Some(name) => {
                    tail.push(name.to_os_string());
                    probe = probe
                        .parent()
                        .map(Path::to_path_buf)
                        .ok_or("path escapes workspace")?;
                }
                None => return Err("path escapes workspace"),
            },
        }
    };
    if !real.starts_with(&ws_real) {
        return Err("path escapes workspace");
    }
    let mut out = real;
    for name in tail.into_iter().rev() {
        out.push(name);
    }
    Ok(out)
}

/// Deterministic workspace symbol index (the intellisense backend): the same def-line
/// heuristic that builds the agent's repo map, structured as (name, kind, path, line).
fn symbols(workspace: &Path, prefix: &str, limit: usize) -> Vec<Value> {
    let mut out = Vec::new();
    for f in walk_dir(workspace, workspace, 800) {
        if out.len() >= limit {
            break;
        }
        let ext = Path::new(&f)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");
        if !matches!(
            ext,
            "py" | "rs" | "js" | "ts" | "tsx" | "go" | "java" | "rb" | "c" | "h" | "cpp" | "sh"
        ) {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(workspace.join(&f)) else {
            continue;
        };
        for (i, line) in content.lines().enumerate() {
            if let Some((kind, name)) = def_symbol(line.trim_start()) {
                if prefix.is_empty() || name.starts_with(prefix) {
                    out.push(json!({ "name": name, "kind": kind, "path": f, "line": i + 1 }));
                    if out.len() >= limit {
                        break;
                    }
                }
            }
        }
    }
    out
}

/// Parse a definition line into (kind, name). Heuristic, deterministic, 0 tokens.
fn def_symbol(t: &str) -> Option<(&'static str, String)> {
    let t = t
        .trim_start_matches("pub ")
        .trim_start_matches("export ")
        .trim_start_matches("async ")
        .trim_start_matches("default ");
    let (kind, rest) = if let Some(r) = t.strip_prefix("fn ") {
        ("fn", r)
    } else if let Some(r) = t.strip_prefix("def ") {
        ("fn", r)
    } else if let Some(r) = t.strip_prefix("function ") {
        ("fn", r)
    } else if let Some(r) = t.strip_prefix("func ") {
        ("fn", r)
    } else if let Some(r) = t.strip_prefix("class ") {
        ("class", r)
    } else if let Some(r) = t.strip_prefix("struct ") {
        ("struct", r)
    } else if let Some(r) = t.strip_prefix("enum ") {
        ("enum", r)
    } else if let Some(r) = t.strip_prefix("trait ") {
        ("trait", r)
    } else if let Some(r) = t.strip_prefix("type ") {
        ("type", r)
    } else {
        ("const", t.strip_prefix("const ")?)
    };
    let name: String = rest
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    if name.is_empty() {
        None
    } else {
        Some((kind, name))
    }
}

/// Deterministic diagnostics: pyflakes for Python if installed; empty otherwise. Never a
/// model guess (the PEV loop's real verify is `run_command` — this is just editor hints).
fn diagnostics(workspace: &Path, path: &Path) -> Vec<Value> {
    if path.extension().and_then(|e| e.to_str()) != Some("py") {
        return vec![];
    }
    let Ok(out) = std::process::Command::new("python3")
        .args(["-m", "pyflakes"])
        .arg(path)
        .current_dir(workspace)
        .output()
    else {
        return vec![];
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            // pyflakes: "<file>:<line>:<col>: message" (col optional in older versions)
            let mut parts = l.splitn(4, ':');
            let _file = parts.next()?;
            let line: u64 = parts.next()?.trim().parse().ok()?;
            let rest: Vec<&str> = parts.collect();
            let message = rest.last()?.trim().to_string();
            Some(json!({ "line": line, "severity": "warning", "message": message }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ws_path_confinement() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::write(ws.join("src/main.rs"), "x").unwrap();
        assert!(ws_path(ws, &json!({ "path": "src/main.rs" })).is_ok());
        assert!(
            ws_path(ws, &json!({ "path": "src/new.rs" })).is_ok(),
            "new leaf under real dir"
        );
        assert!(ws_path(ws, &json!({ "path": "../etc/passwd" })).is_err());
        assert!(ws_path(ws, &json!({ "path": "/etc/passwd" })).is_err());
        assert!(ws_path(ws, &json!({ "path": "a/../../etc" })).is_err());
        assert!(ws_path(ws, &json!({})).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn ws_path_refuses_symlink_escape() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        // A symlink inside the workspace pointing at / must not become a read/write escape.
        std::os::unix::fs::symlink("/", ws.join("escape")).unwrap();
        assert!(ws_path(ws, &json!({ "path": "escape/etc/passwd" })).is_err());
    }

    #[test]
    fn git_branch_reads_head_ref() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        // No .git → None.
        assert_eq!(git_branch(ws), None);
        // ref HEAD → branch name.
        std::fs::create_dir_all(ws.join(".git")).unwrap();
        std::fs::write(ws.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        assert_eq!(git_branch(ws).as_deref(), Some("main"));
        // Detached HEAD (bare SHA) → None.
        std::fs::write(
            ws.join(".git/HEAD"),
            "0123456789abcdef0123456789abcdef01234567\n",
        )
        .unwrap();
        assert_eq!(git_branch(ws), None);
    }

    #[test]
    fn parse_porcelain_and_numstat() {
        let porc = " M src/server.rs\nA  new.rs\n?? untracked.txt\nR  old.rs -> renamed.rs\n";
        let files = parse_porcelain(porc);
        assert_eq!(files[0], ("src/server.rs".into(), "M".into()));
        assert_eq!(files[1], ("new.rs".into(), "A".into()));
        assert_eq!(files[2], ("untracked.txt".into(), "??".into()));
        assert_eq!(files[3], ("renamed.rs".into(), "R".into()));

        // <ins>\t<del>\t<path>; binary rows ("-") count as 0.
        let numstat = "3\t1\tsrc/a.rs\n10\t0\tsrc/b.rs\n-\t-\timg.png\n";
        assert_eq!(parse_numstat(numstat), (13, 1));
    }

    #[test]
    fn create_params_worktree_isolation_passthrough() {
        let ws = Path::new("/tmp/ws");
        // Plain create: profile + model only, no workspace injected.
        let p = create_params(&json!({ "profile": "codex", "model": "gpt-5.4" }), ws);
        assert_eq!(p["profile"], "codex");
        assert_eq!(p["model"], "gpt-5.4");
        assert!(p.get("workspace").is_none());
        assert!(p.get("mode").is_none());
        // Runtime mode passes through as an opaque string (agentd validates it).
        let p = create_params(
            &json!({ "profile": "codex", "mode": "auto_accept_edits" }),
            ws,
        );
        assert_eq!(p["mode"], "auto_accept_edits");
        // Worktree isolation: serve names its own workspace as the repo.
        let p = create_params(&json!({ "profile": "codex", "isolation": "worktree" }), ws);
        assert_eq!(p["workspace"]["repo"], "/tmp/ws");
        assert_eq!(p["workspace"]["isolation"], "worktree");
        // Unknown isolation values are ignored, not forwarded.
        let p = create_params(&json!({ "profile": "codex", "isolation": "vm" }), ws);
        assert!(p.get("workspace").is_none());
        // Multi-repo unpin (design 04 option-c): an explicit absolute existing dir overrides
        // the workspace as the lane repo; relative or nonexistent paths fall back.
        let real = tempfile::tempdir().unwrap();
        let real_path = real.path().display().to_string();
        let p = create_params(
            &json!({ "profile": "codex", "isolation": "worktree", "repo": real_path }),
            ws,
        );
        assert_eq!(p["workspace"]["repo"], real_path);
        let p = create_params(
            &json!({ "profile": "codex", "isolation": "worktree", "repo": "relative/path" }),
            ws,
        );
        assert_eq!(p["workspace"]["repo"], "/tmp/ws");
        let p = create_params(
            &json!({ "profile": "codex", "isolation": "worktree", "repo": "/nonexistent-xyz" }),
            ws,
        );
        assert_eq!(p["workspace"]["repo"], "/tmp/ws");
        // Without worktree isolation, `repo` means nothing and is dropped.
        let p = create_params(&json!({ "profile": "codex", "repo": real_path }), ws);
        assert!(p.get("workspace").is_none());
    }

    #[test]
    fn git_status_empty_shape_on_non_git_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let v = git_status(dir.path());
        assert!(v["branch"].is_null());
        assert_eq!(v["files"].as_array().unwrap().len(), 0);
        assert_eq!(v["insertions"], 0);
        assert_eq!(v["deletions"], 0);
    }

    // Real tempdir repo: a modified tracked file must appear with status "M" and its churn
    // must be summed into insertions/deletions. Skips cleanly if git is unavailable here.
    #[test]
    fn git_status_reports_modified_file() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .arg("-C")
                .arg(ws)
                .args(args)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@t")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@t")
                .stdin(std::process::Stdio::null())
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
        };
        if !git(&["init", "-q"]) {
            return; // git not available in this environment
        }
        std::fs::write(ws.join("a.txt"), "one\ntwo\n").unwrap();
        if !git(&["add", "a.txt"]) || !git(&["-c", "commit.gpgsign=false", "commit", "-qm", "init"])
        {
            return;
        }
        // Change one line and add one line: 2 insertions, 1 deletion.
        std::fs::write(ws.join("a.txt"), "one\nTWO\nthree\n").unwrap();

        let v = git_status(ws);
        let files = v["files"].as_array().unwrap();
        assert!(
            files
                .iter()
                .any(|f| f["path"] == "a.txt" && f["status"] == "M"),
            "modified file present as M: {files:?}"
        );
        assert!(v["insertions"].as_u64().unwrap() >= 1);
        assert!(v["deletions"].as_u64().unwrap() >= 1);

        // Scoped diff for the file is non-empty and untruncated.
        let (diff, truncated) = git_diff(ws, Some("a.txt"), false, None);
        assert!(diff.contains("TWO"));
        assert!(!truncated);

        // Subtree confinement: with the workspace nested inside this repo, changes in the
        // enclosing repo must not leak into git.status / git.diff for the sub-workspace.
        let sub = ws.join("sub");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("inner.txt"), "inner\n").unwrap();
        let v = git_status(&sub);
        let files = v["files"].as_array().unwrap();
        assert!(
            files
                .iter()
                .all(|f| !f["path"].as_str().unwrap().contains("a.txt")),
            "outer repo change leaked into sub-workspace status: {files:?}"
        );
        let (diff, _) = git_diff(&sub, None, false, None);
        assert!(
            !diff.contains("TWO"),
            "outer repo diff leaked into sub-workspace"
        );

        // `range`: commit the pending change, then diff the committed range HEAD~1..HEAD by SHA
        // (SHAs pass the validator). The committed line change must show.
        assert!(git(&["add", "a.txt"]));
        assert!(git(&[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "second"
        ]));
        let base = git_output(ws, &["rev-parse", "HEAD~1"]).unwrap();
        let head = git_output(ws, &["rev-parse", "HEAD"]).unwrap();
        let range = format!("{}..{}", base.trim(), head.trim());
        assert!(valid_diff_range(&range));
        let (rdiff, _) = git_diff(ws, None, false, Some(&range));
        assert!(
            rdiff.contains("TWO"),
            "committed range diff shows the change: {rdiff:?}"
        );
        // Nonexistent ref → git non-success → empty diff, never an error.
        let (empty, _) = git_diff(ws, None, false, Some("deadbeef..cafef00d"));
        assert!(empty.is_empty(), "nonexistent range yields empty diff");

        // `ignore_ws`: a whitespace-only change is visible by default but hidden with `-w`.
        std::fs::write(ws.join("a.txt"), "one \nTWO\nthree\n").unwrap();
        let (d_plain, _) = git_diff(ws, Some("a.txt"), false, None);
        assert!(
            !d_plain.is_empty(),
            "whitespace-only change visible without -w"
        );
        let (d_w, _) = git_diff(ws, Some("a.txt"), true, None);
        assert!(d_w.is_empty(), "-w hides a whitespace-only change: {d_w:?}");
    }

    #[test]
    fn valid_diff_range_rejects_hostile_input() {
        // Plain ranges and single revisions are accepted.
        assert!(valid_diff_range("main"));
        assert!(valid_diff_range("v1.2.3"));
        assert!(valid_diff_range("origin/main..feature/x"));
        assert!(valid_diff_range("a1b2c3...d4e5f6"));
        // Hostile inputs rejected: flag-injection, argv splitting, pathspec magic, empty.
        assert!(!valid_diff_range("-R"));
        assert!(!valid_diff_range("a..b --exec=x"));
        assert!(!valid_diff_range(":(top)"));
        assert!(!valid_diff_range(":/etc"));
        assert!(!valid_diff_range(""));
        assert!(!valid_diff_range("HEAD~1")); // `~` is not an allowed char
    }

    #[test]
    fn sanitize_title_cleans_reply() {
        // Quotes and trailing punctuation stripped; single-line; trimmed.
        assert_eq!(
            sanitize_title("  \"Add retry logic to gateway.\"  "),
            "Add retry logic to gateway"
        );
        // Preamble line ignored — first non-empty line wins (models sometimes prepend blanks).
        assert_eq!(
            sanitize_title("\n\nFix the login redirect bug!"),
            "Fix the login redirect bug"
        );
        // Backtick/smart wrap and multi-line: only the first line is kept.
        assert_eq!(
            sanitize_title("`Refactor parser`\nextra chatter"),
            "Refactor parser"
        );
        // Empty / whitespace-only reply → empty (IDE falls back).
        assert_eq!(sanitize_title("   \n  "), "");
        // Over-long reply clipped to 60 chars, then trimmed.
        let long = "word ".repeat(40);
        let title = sanitize_title(&long);
        assert!(title.chars().count() <= 60, "capped at 60 chars: {title:?}");
    }

    #[test]
    fn sanitize_commit_message_cleans_reply() {
        // Surrounding blank lines trimmed; multi-line summary + body preserved.
        assert_eq!(
            sanitize_commit_message("\nfeat: add retry logic\n\n- backoff on 5xx\n"),
            "feat: add retry logic\n\n- backoff on 5xx"
        );
        // A wrapping code fence (```lang … ```) is stripped, inner message kept.
        assert_eq!(
            sanitize_commit_message("```\nfix: correct off-by-one\n```"),
            "fix: correct off-by-one"
        );
        // A single pair of wrapping quotes around the whole message is stripped.
        assert_eq!(
            sanitize_commit_message("\"chore: bump deps\""),
            "chore: bump deps"
        );
        // Empty / whitespace-only reply → empty (IDE shows no suggestion).
        assert_eq!(sanitize_commit_message("  \n  "), "");
        // Over-long reply clipped to 500 chars.
        let long = "x".repeat(800);
        assert_eq!(sanitize_commit_message(&long).chars().count(), 500);
    }

    #[test]
    fn cap_bytes_truncates_on_char_boundary() {
        assert_eq!(cap_bytes("hello", 4096), "hello");
        assert_eq!(cap_bytes("hello", 3), "hel");
        // A 2-byte char straddling the cap is dropped whole, never split.
        assert_eq!(cap_bytes("aé", 2), "a");
    }

    #[test]
    fn def_symbol_parses() {
        assert_eq!(
            def_symbol("pub fn serve(x: u8)"),
            Some(("fn", "serve".into()))
        );
        assert_eq!(def_symbol("def foo(a):"), Some(("fn", "foo".into())));
        assert_eq!(def_symbol("class Bar:"), Some(("class", "Bar".into())));
        assert_eq!(def_symbol("struct Baz {"), Some(("struct", "Baz".into())));
        assert_eq!(def_symbol("let x = 1;"), None);
    }

    // A staged `git push` reconstructed from the session log is the ONLY thing approval.resolve
    // trusts. This locks the derivation (codex follow-up): the command + review_id come from the
    // log keyed by call_id, a direct-safe effect yields nothing, and a bogus call_id yields
    // nothing (so the endpoint refuses rather than writing a spurious approval).
    #[test]
    fn staged_review_derives_from_log_not_client() {
        use auto_effect::{Band, EffectClass, EffectRequest, EffectTarget, ReviewKind, RiskTier};
        use auto_events::EmitCtx;
        use auto_events::event::{ConfigVersionId, EffectId, Event, ReviewKind as EvReviewKind};

        let dir = tempfile::tempdir().unwrap();
        let store = auto_session::SessionStore::new(dir.path().join("s")).unwrap();
        let session = store
            .create(None, ConfigVersionId(auto_events::Hash::ZERO))
            .unwrap();

        let push_call = ToolCallId(Ulid::from_string("01ARZ3NDEKTSV4RRFFQ69G5FAV").unwrap());
        let review = Ulid::from_string("01BX5ZZKBKACTAV9WEVGEMMVRZ").unwrap();
        let effect = EffectId(Ulid::from_string("01BX5ZZKBKACTAV9WEVGEMMVRY").unwrap());
        let req = EffectRequest {
            class: EffectClass::ProcessSpawn,
            tier: RiskTier::SystemMutate,
            target: EffectTarget::None,
            params: json!({ "program": "git", "args": ["push", "origin", "main"] }),
            provenance: Ulid::nil(),
        };
        // Stage it exactly as the broker would: EffectClassified(StagedForReview) then ReviewProposed.
        session
            .append(
                Event::EffectClassified {
                    effect_id: effect,
                    tool_call_id: push_call,
                    request: req,
                    band: Band::StagedForReview {
                        review_kind: ReviewKind::CommandCard,
                    },
                },
                &EmitCtx::default(),
            )
            .unwrap();
        session
            .append(
                Event::ReviewProposed {
                    review_id: review,
                    effect_id: effect,
                    kind: EvReviewKind::GenericEffectCard,
                },
                &EmitCtx::default(),
            )
            .unwrap();

        let sr = staged_review(&session, push_call).expect("staged review found");
        assert_eq!(
            sr.review_id, review,
            "review_id derived from the log, not the client"
        );
        assert_eq!(sr.program, "git");
        assert_eq!(sr.args, vec!["push", "origin", "main"]);
        // The derived command IS destructive, so maker==checker would be refused (VC-AC-7).
        assert!(crate::review::is_destructive(&sr.program, &sr.args));

        // A call_id that was never staged yields nothing — endpoint refuses (-32092).
        assert!(staged_review(&session, ToolCallId(Ulid::nil())).is_none());
    }

    // ---- attachment.save (PATTERNS.md #26, t3code attachmentStore.ts/attachmentPaths.ts port) ----

    fn b64(bytes: &[u8]) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    #[test]
    fn attachment_save_writes_workspace_relative_scoped_path() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        let (tx, mut rx) = mpsc::unbounded_channel();
        attachment_save(
            ws,
            &tx,
            Some(json!(1)),
            json!({ "session_id": "01ARZ3NDEKTSV4RRFFQ69G5FAV", "name": "shot.png", "data_base64": b64(b"pngbytes") }),
        );
        let resp = recv_json(&mut rx);
        let path = resp["result"]["path"].as_str().unwrap();
        assert_eq!(
            path,
            ".auto/attachments/01ARZ3NDEKTSV4RRFFQ69G5FAV/shot.png"
        );
        assert_eq!(resp["result"]["bytes"], 8);
        let on_disk = std::fs::read(ws.join(path)).unwrap();
        assert_eq!(on_disk, b"pngbytes");
    }

    // No session_id ⇒ the "shared" bucket, not an error.
    #[test]
    fn attachment_save_defaults_to_shared_scope() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        let (tx, mut rx) = mpsc::unbounded_channel();
        attachment_save(
            ws,
            &tx,
            Some(json!(1)),
            json!({ "name": "a.txt", "data_base64": b64(b"hi") }),
        );
        let resp = recv_json(&mut rx);
        assert_eq!(resp["result"]["path"], ".auto/attachments/shared/a.txt");
    }

    // Disallowed extensions (e.g. a shell script) are refused outright — the allowlist mirrors
    // t3code's SAFE_IMAGE_FILE_EXTENSIONS, trimmed/extended to what our agents can consume.
    #[test]
    fn attachment_save_rejects_disallowed_extension() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        let (tx, mut rx) = mpsc::unbounded_channel();
        attachment_save(
            ws,
            &tx,
            Some(json!(1)),
            json!({ "name": "evil.sh", "data_base64": b64(b"#!/bin/sh") }),
        );
        let resp = recv_json(&mut rx);
        assert_eq!(resp["error"]["code"], ERR_UNKNOWN);
        assert!(!ws.join(".auto/attachments/shared/evil.sh").exists());
    }

    // A traversal-shaped name is sanitized down to its basename rather than escaping — the same
    // choice t3code's normalizeAttachmentRelativePath makes for a pair that cancels out
    // (`path.normalize("a/../b.png")` → `"b.png"`, which doesn't start with `..` so it's kept).
    #[test]
    fn attachment_save_sanitizes_traversal_name_to_basename() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        let (tx, mut rx) = mpsc::unbounded_channel();
        attachment_save(
            ws,
            &tx,
            Some(json!(1)),
            json!({ "name": "a/../b.png", "data_base64": b64(b"x") }),
        );
        let resp = recv_json(&mut rx);
        assert_eq!(resp["result"]["path"], ".auto/attachments/shared/b.png");

        // A pure escape attempt reduces to its basename too (still safe: joined as a single
        // separator-free component, it can never land outside `dir` regardless of the prefix).
        let (tx2, mut rx2) = mpsc::unbounded_channel();
        attachment_save(
            ws,
            &tx2,
            Some(json!(1)),
            json!({ "name": "../../../etc/evil.png", "data_base64": b64(b"y") }),
        );
        let resp2 = recv_json(&mut rx2);
        assert_eq!(resp2["result"]["path"], ".auto/attachments/shared/evil.png");
        assert!(ws.join(".auto/attachments/shared/evil.png").exists());
        assert!(
            !ws.join("etc").exists(),
            "no directory escaped the attachments scope"
        );
    }

    // Collisions get t3code-style -1/-2 suffixes rather than clobbering the existing file.
    #[test]
    fn attachment_save_dedupes_on_collision() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        let mk = |data: &[u8]| json!({ "name": "dup.png", "data_base64": b64(data) });

        let (tx, mut rx) = mpsc::unbounded_channel();
        attachment_save(ws, &tx, Some(json!(1)), mk(b"one"));
        assert_eq!(
            recv_json(&mut rx)["result"]["path"],
            ".auto/attachments/shared/dup.png"
        );

        let (tx, mut rx) = mpsc::unbounded_channel();
        attachment_save(ws, &tx, Some(json!(1)), mk(b"two"));
        assert_eq!(
            recv_json(&mut rx)["result"]["path"],
            ".auto/attachments/shared/dup-1.png"
        );

        let (tx, mut rx) = mpsc::unbounded_channel();
        attachment_save(ws, &tx, Some(json!(1)), mk(b"three"));
        assert_eq!(
            recv_json(&mut rx)["result"]["path"],
            ".auto/attachments/shared/dup-2.png"
        );

        // All three files exist with their own distinct bytes — no clobber.
        assert_eq!(
            std::fs::read(ws.join(".auto/attachments/shared/dup.png")).unwrap(),
            b"one"
        );
        assert_eq!(
            std::fs::read(ws.join(".auto/attachments/shared/dup-1.png")).unwrap(),
            b"two"
        );
        assert_eq!(
            std::fs::read(ws.join(".auto/attachments/shared/dup-2.png")).unwrap(),
            b"three"
        );
    }

    // Beyond the 8 MiB cap, the decoded payload is refused (checked after decode, and also
    // short-circuited before decoding when the encoded length alone already implies overflow).
    #[test]
    fn attachment_save_rejects_over_size_cap() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        let too_big = vec![0u8; ATTACHMENT_MAX_BYTES + 1];
        let (tx, mut rx) = mpsc::unbounded_channel();
        attachment_save(
            ws,
            &tx,
            Some(json!(1)),
            json!({ "name": "big.png", "data_base64": b64(&too_big) }),
        );
        let resp = recv_json(&mut rx);
        assert_eq!(resp["error"]["code"], ERR_UNKNOWN);
        assert!(resp["error"]["message"].as_str().unwrap().contains("8 MiB"));
        assert!(!ws.join(".auto/attachments/shared/big.png").exists());

        // At exactly the cap, it's accepted.
        let at_cap = vec![1u8; ATTACHMENT_MAX_BYTES];
        let (tx, mut rx) = mpsc::unbounded_channel();
        attachment_save(
            ws,
            &tx,
            Some(json!(1)),
            json!({ "name": "ok.png", "data_base64": b64(&at_cap) }),
        );
        let resp = recv_json(&mut rx);
        assert_eq!(resp["result"]["bytes"], ATTACHMENT_MAX_BYTES);
    }

    // Garbage (non-base64) input is refused, not silently truncated/mangled.
    #[test]
    fn attachment_save_rejects_garbage_base64() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        let (tx, mut rx) = mpsc::unbounded_channel();
        attachment_save(
            ws,
            &tx,
            Some(json!(1)),
            json!({ "name": "a.png", "data_base64": "!!!not base64 at all!!!" }),
        );
        let resp = recv_json(&mut rx);
        assert_eq!(resp["error"]["code"], ERR_UNKNOWN);
        assert!(!ws.join(".auto/attachments/shared/a.png").exists());
    }

    #[test]
    fn sanitize_attachment_segment_strips_separators_and_dot_prefix() {
        assert_eq!(
            sanitize_attachment_segment("b.png").as_deref(),
            Some("b.png")
        );
        assert_eq!(
            sanitize_attachment_segment("a/../b.png").as_deref(),
            Some("b.png")
        );
        assert_eq!(
            sanitize_attachment_segment("a\\b.png").as_deref(),
            Some("b.png")
        );
        assert_eq!(
            sanitize_attachment_segment(".bashrc").as_deref(),
            Some("bashrc")
        );
        assert_eq!(sanitize_attachment_segment("..").as_deref(), None);
        assert_eq!(sanitize_attachment_segment("").as_deref(), None);
        assert_eq!(sanitize_attachment_segment("a/b/\0evil").as_deref(), None);
    }

    #[cfg(unix)]
    #[test]
    fn attachment_save_refuses_when_workspace_not_writable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        std::fs::create_dir_all(ws.join(".auto")).unwrap();
        std::fs::set_permissions(ws.join(".auto"), std::fs::Permissions::from_mode(0o500)).unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        attachment_save(
            ws,
            &tx,
            Some(json!(1)),
            json!({ "name": "a.png", "data_base64": b64(b"x") }),
        );
        let resp = recv_json(&mut rx);
        // Restore write perms so tempdir cleanup can remove the tree.
        std::fs::set_permissions(ws.join(".auto"), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(resp["error"]["code"], ERR_UNKNOWN);
        assert!(
            resp["error"]["message"]
                .as_str()
                .unwrap()
                .contains("not writable")
        );
    }

    // ---- model.catalog (design wave-e/02) ----

    // VC-AC-17 honesty: an id in neither the gateway probe nor the static table gets NO
    // context_window — the field is omitted, never guessed. Known ids are enriched from the
    // static table; live gateway metadata (when present) wins and is marked source "gateway".
    #[test]
    fn catalog_entry_omits_unknown_and_prefers_gateway() {
        let table = parse_static_table(STATIC_CATALOG_JSON);
        assert!(!table.is_empty(), "bundled table parses");

        // Unknown id: no metadata field at all, honest source "static".
        let e = catalog_entry("totally-made-up-model-9000", None, &table);
        assert_eq!(e["id"], "totally-made-up-model-9000");
        assert!(
            e.get("context_window").is_none(),
            "no guessed window for unknown id"
        );
        assert!(e.get("input_price").is_none());
        assert_eq!(e["source"], "static");

        // Known id via static table: context_window present, source "static".
        let e = catalog_entry("claude-3-5-sonnet-latest", None, &table);
        assert_eq!(e["context_window"], 200000);
        assert_eq!(e["source"], "static");

        // Live gateway metadata wins and is marked "gateway"; absent fields still omitted.
        let gw = ModelMeta {
            context_window: Some(64000),
            input_price: Some(0.000003),
            output_price: None,
        };
        let e = catalog_entry("gpt-4o", Some(&gw), &table);
        assert_eq!(
            e["context_window"], 64000,
            "gateway window overrides static"
        );
        assert_eq!(e["input_price"], 0.000003);
        assert!(
            e.get("output_price").is_none(),
            "absent gateway field omitted"
        );
        assert_eq!(e["source"], "gateway");

        // A gateway entry with no usable fields falls through to static (still honest).
        let empty = ModelMeta::default();
        let e = catalog_entry("gpt-4", Some(&empty), &table);
        assert_eq!(e["context_window"], 8192);
        assert_eq!(e["source"], "static");
    }

    // Static lookup is a case-insensitive, first-match-wins substring match; specific patterns
    // (gpt-4o) must be found before the general gpt-4 fallback.
    #[test]
    fn static_lookup_matches_patterns() {
        let table = parse_static_table(STATIC_CATALOG_JSON);
        assert_eq!(static_lookup(&table, "openai/GPT-4o-mini"), Some(128000));
        assert_eq!(static_lookup(&table, "gpt-4"), Some(8192));
        assert_eq!(static_lookup(&table, "gpt-3.5-turbo-0125"), Some(16385));
        assert_eq!(static_lookup(&table, "nonesuch"), None);
    }

    // ---- git.commit / git.pr_create (design wave-e/03, option a) ----

    // A tempdir fixture git repo with a working `git`, or None when git is unavailable here.
    fn init_repo() -> Option<tempfile::TempDir> {
        let dir = tempfile::tempdir().unwrap();
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(["init", "-q"])
            .stdin(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        ok.then_some(dir)
    }

    fn recv_json(rx: &mut mpsc::UnboundedReceiver<String>) -> Value {
        serde_json::from_str(&rx.try_recv().expect("a response was sent")).unwrap()
    }

    // git.commit stages+commits ONLY the named paths, uses the neutral identity fallback when the
    // repo has none, and writes a repo_op audit entry. Other changes stay uncommitted.
    #[test]
    fn git_commit_scopes_paths_identity_fallback_and_audits() {
        let Some(dir) = init_repo() else { return };
        let ws = dir.path();
        std::fs::write(ws.join("a.txt"), "alpha\n").unwrap();
        std::fs::write(ws.join("b.txt"), "beta\n").unwrap();

        let (tx, mut rx) = mpsc::unbounded_channel();
        git_commit(
            ws,
            &tx,
            Some(json!(1)),
            json!({ "message": "add a", "paths": ["a.txt"] }),
        );
        let resp = recv_json(&mut rx);
        let sha = resp["result"]["sha"].as_str().unwrap();
        assert!(!sha.is_empty(), "commit returns a sha: {resp}");

        // Only a.txt is committed; b.txt is still untracked.
        let tracked = git_output(ws, &["ls-files"]).unwrap();
        assert!(tracked.contains("a.txt"), "a.txt committed");
        assert!(
            !tracked.contains("b.txt"),
            "b.txt NOT committed (path scoped): {tracked:?}"
        );

        // Identity: the repo has no *local* config. Deterministic on any machine WITHOUT mutating
        // process env (this crate is `-D unsafe-code`, so `env::set_var` is out) by branching on
        // whether an ambient (global/system) effective identity resolved — exactly the W3 behavior:
        //   • none  → neutral, non-AI fallback `autocode-ide <ide@local>`;
        //   • ambient present → it is HONORED (not masked by the fallback).
        let author = git_output(ws, &["log", "-1", "--format=%an <%ae>"]).unwrap();
        if commit_identity_args(ws).is_empty() {
            assert_ne!(
                author.trim(),
                "autocode-ide <ide@local>",
                "an effective (global/system) git identity must be honored, not masked"
            );
        } else {
            assert_eq!(author.trim(), "autocode-ide <ide@local>");
        }

        // Audit trail: one repo_op line recorded with actor human:ide, op commit, the sha.
        let log = std::fs::read_to_string(ws.join(".auto/repo-ops.jsonl")).unwrap();
        let entry: Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
        assert_eq!(entry["actor"], "human:ide");
        assert_eq!(entry["op"], "commit");
        assert_eq!(entry["sha"], sha);
    }

    // When the repo has its own identity configured, git.commit uses it (not the neutral fallback).
    #[test]
    fn git_commit_uses_repo_identity_when_set() {
        let Some(dir) = init_repo() else { return };
        let ws = dir.path();
        assert!(git_run(ws, &["config", "user.name", "Dev Eloper"]).is_ok());
        assert!(git_run(ws, &["config", "user.email", "dev@example.com"]).is_ok());
        std::fs::write(ws.join("f.txt"), "x\n").unwrap();

        let (tx, mut rx) = mpsc::unbounded_channel();
        git_commit(ws, &tx, Some(json!(1)), json!({ "message": "init" }));
        assert!(recv_json(&mut rx)["result"]["sha"].as_str().is_some());
        let author = git_output(ws, &["log", "-1", "--format=%an <%ae>"]).unwrap();
        assert_eq!(author.trim(), "Dev Eloper <dev@example.com>");
    }

    // git.commit refuses a non-repo workspace and an empty message — never a silent no-op.
    #[test]
    fn git_commit_refuses_non_repo_and_empty_message() {
        let dir = tempfile::tempdir().unwrap(); // not a git repo
        let (tx, mut rx) = mpsc::unbounded_channel();
        git_commit(dir.path(), &tx, Some(json!(1)), json!({ "message": "x" }));
        assert_eq!(recv_json(&mut rx)["error"]["code"], ERR_UNKNOWN);

        if let Some(repo) = init_repo() {
            let (tx, mut rx) = mpsc::unbounded_channel();
            git_commit(
                repo.path(),
                &tx,
                Some(json!(2)),
                json!({ "message": "   " }),
            );
            let e = recv_json(&mut rx);
            assert_eq!(e["error"]["code"], ERR_UNKNOWN);
            assert!(
                e["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("non-empty")
            );
        }
    }

    // git.pr_create pre-flight: gh-absent → the STRUCTURED -32095 disabled state (never a
    // fabricated URL, VC-AC-18); empty title and non-repo refuse before any gh/network call.
    #[test]
    fn pr_preflight_reports_gh_absent_and_validates() {
        let Some(dir) = init_repo() else { return };
        let ws = dir.path();
        // gh injected as a nonexistent binary → clean disabled state, no network touched.
        assert_eq!(
            pr_preflight(ws, "Add feature", "autocode-no-such-gh-xyz"),
            Err((ERR_GH_ABSENT, "gh CLI not installed"))
        );
        // Empty title refused before the gh probe.
        assert_eq!(
            pr_preflight(ws, "   ", "autocode-no-such-gh-xyz")
                .unwrap_err()
                .0,
            ERR_UNKNOWN
        );
        // Non-repo refused.
        let non = tempfile::tempdir().unwrap();
        assert_eq!(
            pr_preflight(non.path(), "t", "gh").unwrap_err().0,
            ERR_UNKNOWN
        );
        // gh_available is honest about a missing binary.
        assert!(!gh_available("autocode-no-such-gh-xyz"));
    }

    // ---- PR reviewer loop: pr.status / pr.comments / pr.comment_reply (design wave-e/03) ----

    // pr_status_from_gh maps gh output to the pr.status shape from canned JSON, no network:
    //  • no-PR (non-zero + "no pull requests found") → the SUCCESS {state:"none"}, not an error;
    //  • success JSON → lowercased state/review_decision, comments_count, honest omission;
    //  • any other failure → Err.
    #[test]
    fn pr_status_from_gh_maps_states_and_none() {
        // No PR for the branch: not an error, the {state:"none"} success mapping.
        assert_eq!(
            pr_status_from_gh(false, "", "no pull requests found for branch \"feat\"").unwrap(),
            json!({ "state": "none" })
        );

        // Open PR: UPPERCASE gh fields lowercased; comments array folded to a count.
        let json_out = r#"{"state":"OPEN","number":131,"url":"https://github.com/o/r/pull/131",
            "title":"Add feature","reviewDecision":"CHANGES_REQUESTED",
            "comments":[{"body":"a"},{"body":"b"}]}"#;
        let got = pr_status_from_gh(true, json_out, "").unwrap();
        assert_eq!(got["state"], "open");
        assert_eq!(got["number"], 131);
        assert_eq!(got["url"], "https://github.com/o/r/pull/131");
        assert_eq!(got["title"], "Add feature");
        assert_eq!(got["review_decision"], "changes_requested");
        assert_eq!(got["comments_count"], 2);

        // Merged PR with no review decision / no comments: those fields are OMITTED, not faked.
        let got = pr_status_from_gh(
            true,
            r#"{"state":"MERGED","number":9,"reviewDecision":""}"#,
            "",
        )
        .unwrap();
        assert_eq!(got["state"], "merged");
        assert!(
            got.get("review_decision").is_none(),
            "empty review decision omitted"
        );
        assert!(
            got.get("comments_count").is_none(),
            "absent comments omitted"
        );
        assert!(got.get("url").is_none() && got.get("title").is_none());

        // A genuine gh failure (not the no-PR sentinel) propagates as an error.
        assert!(pr_status_from_gh(false, "", "gh: not authenticated").is_err());
    }

    // parse_pr_comments merges review + issue comments from canned JSON: newest-first, capped at
    // 100, with honest field omission (issue comments carry no path/line; REST carries no resolved).
    #[test]
    fn parse_pr_comments_merges_sorts_and_omits() {
        let review = r#"[{"id":1,"user":{"login":"alice"},"body":"nit","path":"src/a.rs","line":10,
            "created_at":"2026-07-10T00:00:00Z"}]"#;
        let issue = r#"[{"id":2,"user":{"login":"bob"},"body":"lgtm",
            "created_at":"2026-07-12T00:00:00Z"}]"#;
        let got = parse_pr_comments(review, issue);
        let comments = got["comments"].as_array().unwrap();
        assert_eq!(comments.len(), 2);
        // Newest first: bob's 07-12 issue comment precedes alice's 07-10 review comment.
        assert_eq!(comments[0]["id"], 2);
        assert_eq!(comments[0]["author"], "bob");
        assert!(
            comments[0].get("path").is_none(),
            "issue comment has no path"
        );
        assert!(
            comments[0].get("line").is_none(),
            "issue comment has no line"
        );
        // Review comment keeps its file location.
        assert_eq!(comments[1]["id"], 1);
        assert_eq!(comments[1]["path"], "src/a.rs");
        assert_eq!(comments[1]["line"], 10);
        // resolved is never fabricated (REST doesn't provide it).
        assert!(
            comments.iter().all(|c| c.get("resolved").is_none()),
            "resolved always omitted"
        );

        // Cap: 150 review comments collapse to the 100 newest.
        let many: Vec<String> = (0..150)
            .map(|i| format!(r#"{{"id":{i},"user":{{"login":"u"}},"body":"x","created_at":"2026-01-01T00:00:{:02}Z"}}"#, i % 60))
            .collect();
        let big = format!("[{}]", many.join(","));
        assert_eq!(
            parse_pr_comments(&big, "[]")["comments"]
                .as_array()
                .unwrap()
                .len(),
            100
        );

        // Malformed JSON yields an empty list, never a panic.
        assert_eq!(
            parse_pr_comments("not json", "[]")["comments"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
    }

    // extract_html_url pulls the reply URL from a gh api response, honest None when absent.
    #[test]
    fn extract_html_url_reads_reply_url() {
        assert_eq!(
            extract_html_url(
                r#"{"html_url":"https://github.com/o/r/pull/1#discussion_r99","id":99}"#
            )
            .as_deref(),
            Some("https://github.com/o/r/pull/1#discussion_r99")
        );
        assert!(extract_html_url(r#"{"id":99}"#).is_none());
        assert!(extract_html_url("garbage").is_none());
    }

    // pr.comment_reply appends a `pr_reply` audit line (actor human:ide) on success. gh is absent
    // on CI so the live write path can't be exercised end-to-end; assert the audit contract the
    // handler uses directly (same repo-ops.jsonl append as git.commit's `commit` op).
    #[test]
    fn pr_reply_audit_line_appends() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        audit_repo_op(
            ws,
            json!({ "op": "pr_reply", "url": "https://github.com/o/r/pull/1#c99", "pr_number": 1 }),
        );
        let log = std::fs::read_to_string(ws.join(".auto/repo-ops.jsonl")).unwrap();
        let entry: Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
        assert_eq!(entry["actor"], "human:ide");
        assert_eq!(entry["op"], "pr_reply");
        assert_eq!(entry["pr_number"], 1);
        assert_eq!(entry["url"], "https://github.com/o/r/pull/1#c99");
    }

    // Arg/shape validation happens BEFORE any gh probe: pr.comments/pr.comment_reply refuse a
    // missing/invalid number and an empty reply body with -32092, no network touched.
    #[test]
    fn pr_methods_validate_args_before_gh() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let ws = Path::new(".");

        pr_comments(ws, &tx, Some(json!(1)), json!({})); // no number
        assert_eq!(recv_json(&mut rx)["error"]["code"], ERR_UNKNOWN);

        pr_comment_reply(
            ws,
            &tx,
            Some(json!(2)),
            json!({ "number": 5, "body": "  " }),
        ); // empty body
        assert_eq!(recv_json(&mut rx)["error"]["code"], ERR_UNKNOWN);

        pr_comment_reply(ws, &tx, Some(json!(3)), json!({ "body": "hi" })); // no number
        assert_eq!(recv_json(&mut rx)["error"]["code"], ERR_UNKNOWN);
    }

    // Presence detection: with `gh` absent, every PR method reports the STRUCTURED -32095 disabled
    // state (never a fabricated PR/comment), the gh-absent branch returning before any spawn. When
    // gh IS installed on the box the live paths differ, so guard on real presence (mirrors init_repo).
    #[test]
    fn pr_methods_report_gh_absent_structured() {
        if gh_available(&gh_bin()) {
            return; // gh present here — the -32095 branch isn't taken; nothing to assert offline.
        }
        let ws = Path::new(".");
        for (tag, call) in [
            ("pr.status", 0u8),
            ("pr.comments", 1),
            ("pr.comment_reply", 2),
        ] {
            let (tx, mut rx) = mpsc::unbounded_channel();
            match call {
                0 => pr_status(ws, &tx, Some(json!(1)), json!({})),
                1 => pr_comments(ws, &tx, Some(json!(1)), json!({ "number": 7 })),
                _ => pr_comment_reply(
                    ws,
                    &tx,
                    Some(json!(1)),
                    json!({ "number": 7, "body": "hi" }),
                ),
            }
            assert_eq!(
                recv_json(&mut rx)["error"]["code"],
                ERR_GH_ABSENT,
                "{tag} gh-absent → -32095"
            );
        }
    }

    // ---- mid-session model switching (half-1) ----

    // A ServerState over a tempdir workspace with no runs — enough to exercise the sticky override.
    fn test_state() -> Arc<ServerState> {
        let dir = tempfile::tempdir().unwrap();
        Arc::new(ServerState {
            workspace: dir.path().to_path_buf(),
            runs: Mutex::new(HashMap::new()),
            next_run: AtomicU64::new(1),
            port: 0,
            agent: AgentConfig::default(),
            catalog: Mutex::new(None),
            model_override: Mutex::new(None),
        })
    }

    // Model-switch validation: aliases resolve through config and must be offered by the gateway;
    // an unknown model is a STRUCTURED error, never a silent fallback (the core half-1 guarantee).
    #[test]
    fn resolve_valid_model_accepts_aliases_and_rejects_unknown() {
        let cfg = Config::default();
        let available = vec![
            "fast".to_string(),
            "qwen3.6-local".to_string(),
            "coding".to_string(),
        ];
        // alias → resolved concrete id that the gateway offers.
        assert_eq!(
            resolve_valid_model(&cfg, "fast", &available).unwrap(),
            "fast"
        );
        assert_eq!(
            resolve_valid_model(&cfg, "local", &available).unwrap(),
            "qwen3.6-local"
        );
        // concrete id offered directly.
        assert_eq!(
            resolve_valid_model(&cfg, "coding", &available).unwrap(),
            "coding"
        );
        // unknown → Err, and the message names the offending request (no silent default).
        let err = resolve_valid_model(&cfg, "gpt-9-imaginary", &available).unwrap_err();
        assert!(
            err.contains("gpt-9-imaginary"),
            "structured refusal names the model: {err}"
        );
    }

    // decide_model is ADVISORY: the two live failures that motivated it must both now proceed.
    #[test]
    fn decide_model_attempts_rather_than_refusing() {
        let cfg = Config::default();
        let listed = vec![
            "fast".to_string(),
            "coding".to_string(),
            "local".to_string(),
        ];

        // Confirmed by the gateway → resolved id, no warning.
        let c = decide_model(&cfg, "coding", Ok(&listed));
        assert_eq!(c.model, "coding");
        assert!(c.warning.is_none(), "a listed model needs no warning");

        // FAILURE 1 — an id the gateway routes but does not enumerate (`/v1/models` advertises
        // aliases only). This killed the three free-laguna lanes at one task each.
        let pinned = "openrouter/poolside/laguna-m.1:free";
        let c = decide_model(&cfg, pinned, Ok(&listed));
        assert_eq!(
            c.model, pinned,
            "must pass the request through unchanged, never substitute"
        );
        assert!(
            c.warning.is_some(),
            "unlisted id is attempted, but the doubt is recorded"
        );

        // FAILURE 2 — the list could not be fetched at all (transport blip on a healthy gateway).
        // This killed tasks in 0.3s and parked a lane for 30 minutes.
        let c = decide_model(
            &cfg,
            "coding",
            Err("transport error: error sending request"),
        );
        assert_eq!(c.model, "coding");
        assert!(c.warning.as_deref().unwrap().contains("could not reach"));

        // An empty list is no evidence either.
        let c = decide_model(&cfg, "coding", Ok(&[]));
        assert_eq!(c.model, "coding");
        assert!(c.warning.is_some());

        // The half-1 guarantee still holds: no substitution in ANY branch.
        for avail in [Ok(&listed[..]), Ok(&[][..]), Err("boom")] {
            assert_eq!(
                decide_model(&cfg, "gpt-9-imaginary", avail).model,
                "gpt-9-imaginary"
            );
        }
    }

    // Turn-model precedence + the RouteReason recorded on the chain: explicit wins (Override), a
    // sticky override carries across turns (Override), the bare config default is Primary.
    #[test]
    fn pick_turn_model_precedence_and_reason() {
        use auto_events::event::RouteReason;
        let (m, r) = pick_turn_model(Some("fast".into()), Some("coding".into()), "coding".into());
        assert_eq!(m, "fast");
        assert_eq!(r, RouteReason::Override);

        let (m, r) = pick_turn_model(None, Some("fast".into()), "coding".into());
        assert_eq!(
            m, "fast",
            "sticky override inherited by a turn with no explicit model"
        );
        assert_eq!(r, RouteReason::Override);

        let (m, r) = pick_turn_model(None, None, "coding".into());
        assert_eq!(m, "coding");
        assert_eq!(r, RouteReason::Primary);
    }

    // Persistence across turns: once the override is set on the state, a later turn with no explicit
    // model resolves to it. Exercises the real ServerState field the `chat`/`session.model.set`
    // handlers mutate (no gateway needed).
    #[tokio::test]
    async fn model_override_persists_across_turns() {
        let st = test_state();
        assert!(
            st.model_override.lock().await.is_none(),
            "no override initially"
        );
        // session.model.set stores the resolved override (simulated post-validation).
        *st.model_override.lock().await = Some("fast".into());
        // Turn N+1 arrives with no explicit model → inherits the sticky override.
        let sticky = st.model_override.lock().await.clone();
        let (m, r) = pick_turn_model(None, sticky, Config::default().resolve("coding"));
        assert_eq!(m, "fast");
        assert_eq!(r, auto_events::event::RouteReason::Override);
    }

    // The routing event puts the model id on the chain in PLAINTEXT (unlike the hashed
    // ModelRequest digest), which is what makes the mid-session switch auditable per turn.
    #[test]
    fn routing_decision_carries_model_id_plaintext() {
        use auto_events::event::{Event as KEvent, ProviderId, Role, RouteReason};
        let ev = KEvent::RoutingDecision {
            role: Role::Planner,
            chose: ProviderId("fast".into()),
            reason: RouteReason::Override,
        };
        let s = serde_json::to_value(&ev).unwrap().to_string();
        assert!(s.contains("routing_decision"), "tagged type: {s}");
        assert!(s.contains("fast"), "model id in plaintext: {s}");
    }

    // agent.status on an unconfigured bridge reports configured:false (and never connected).
    #[tokio::test]
    async fn agent_status_unconfigured() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let bridge = AgentBridge::new(AgentConfig::default(), tx);
        assert_eq!(bridge.status().await, (false, false));
    }

    // agent.* proxying on an unconfigured bridge is refused with -32094, not a connect attempt.
    #[tokio::test]
    async fn agent_profiles_unconfigured_errors() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let bridge = AgentBridge::new(AgentConfig::default(), tx);
        let err = bridge
            .request(json!({ "kind": "profiles" }))
            .await
            .expect_err("unconfigured must error");
        assert_eq!(err.rpc().0, crate::agentd::ERR_AGENT_NOT_CONFIGURED);
    }
}
