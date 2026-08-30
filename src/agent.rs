//! The Plan-Execute-Verify agent loop (feature J/M1) — autocode's own turn loop, composed
//! from kernel primitives. Unlike the kernel's reference loop it keeps the FULL, correct
//! OpenAI tool-message history (assistant tool-calls + matching tool results), advertises the
//! tool surface to the gateway, and injects the deterministic context layer. Every transition
//! is a kernel `Event` on the hash-chained log; every effect is banded by the kernel policy
//! and run in the kernel sandbox.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use auto_context::Assembler;
use auto_events::event::{
    ChunkDelta, ContextPlan, Event, FinishReason, FragmentId, InputRef, ProviderId, RetryClass,
    Role as EventRole, RouteReason, StepId, ToolCallId, ToolId, ToolOutcomeRef, Usage,
};
use auto_events::{EmitCtx, Hash, new_ulid};
use auto_policy::sandbox::SandboxAdapter;
use auto_policy::{ResolvedPolicy, SandboxMode, SecretRegistry};
use auto_session::Session;
use auto_tool::{Tool, ToolOutcome};
use serde_json::{Value, json};
use ulid::Ulid;

use crate::config::Config;
use crate::context;
use crate::exec::AutoCtx;
use crate::gateway::{Gateway, Msg, StreamDelta, ToolCall as GwToolCall, ToolSpec};
use crate::mcp_client;
use crate::prompts;
use crate::tools;

/// Which harness design is under the wheel — autocode vs the two competition baselines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    /// Full discipline: deterministic context, edit compiler, PEV verify loop.
    Autocode,
    /// The naive competitor: a single bash tool, no repo map, no discipline.
    Bash,
    /// autocode's tools minus the edit-compiler discipline (isolates discipline's value).
    Undisciplined,
}

impl Profile {
    pub fn label(&self) -> &'static str {
        match self {
            Profile::Autocode => "autocode",
            Profile::Bash => "baseline-bash",
            Profile::Undisciplined => "baseline-files",
        }
    }
    pub fn parse(s: &str) -> Option<Profile> {
        match s {
            "autocode" => Some(Profile::Autocode),
            "bash" | "baseline-bash" => Some(Profile::Bash),
            "files" | "undisciplined" | "baseline-files" => Some(Profile::Undisciplined),
            _ => None,
        }
    }
}

/// One run's measured outcome — the raw material for the metrics table.
#[derive(Clone, Debug, Default)]
pub struct RunReport {
    pub profile: String,
    pub model: String,
    pub finished: bool,
    pub rounds: u32,
    pub tool_calls: u32,
    pub edits: u32,
    pub commands: u32,
    pub ran_command: bool,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub wall_ms: u128,
    pub final_text: String,
    pub events: usize,
    pub chain_ok: bool,
    pub error: Option<String>,
    /// Honest verification signal (FM-5 follow-up, `temp-research/small-model-quality.md`): a
    /// run can currently end `finished=true` with edits but zero verification commands run —
    /// this never forces different loop behavior, it just tells the truth about what happened.
    /// `Some(true)` — edits happened AND a command tool (`run_command`/`bash`) ran during the
    /// run with a successful outcome (exit 0; same `is_error` classification `run_and_format`
    /// in tools.rs already uses: `is_error = exit != 0`). `Some(false)` — edits happened but no
    /// command ran successfully (none ran at all, or every one failed/was staged). `None` — the
    /// run made no edits, so there is nothing to verify. See [`verified_from`].
    ///
    /// When the project configures `Config.verify` (via [`Agent::set_verify_commands`]), a
    /// generic successful command no longer suffices for `Some(true)` — one of the CONFIGURED
    /// verify commands specifically must have run and succeeded. See [`verify_signal`].
    pub verified: Option<bool>,
}

/// Pure classifier behind [`RunReport::verified`] — see that field's doc for the full
/// rationale. Kept free of any I/O so it is directly unit-testable.
fn verified_from(edits: u32, successful_command: bool) -> Option<bool> {
    if edits == 0 {
        None
    } else {
        Some(successful_command)
    }
}

/// Whether a real command run satisfies the honest verification signal, given the project's
/// configured `verify` commands (`Config.verify`). Before this, `RunReport.verified`/the
/// verify-gate could be satisfied by ANY successful command — even an incidental `ls` — which
/// defeats the point of asking for real evidence. When `verify` names real commands, only a run
/// that actually matched one of them counts; an empty `verify` list keeps the old, permissive
/// behavior unchanged (nothing configured to hold the run to). Pure so it is directly
/// unit-testable.
fn verify_signal(
    any_successful_command: bool,
    matched_configured_verify: bool,
    verify_configured: bool,
) -> bool {
    if verify_configured {
        matched_configured_verify
    } else {
        any_successful_command
    }
}

/// The literal command text a `run_command`/`bash` tool call executed, for matching against
/// `Config.verify` — `None` for any other tool. `bash` carries the shell command verbatim;
/// `run_command` reconstructs `program arg1 arg2 …` from its structured argv. A malformed `args`
/// (already rejected earlier by [`tools::parse_command_args`] with its own error) degrades to just
/// the program name here rather than failing again — this text is only used for a prefix match,
/// not replayed.
fn command_text(name: &str, args: &Value) -> Option<String> {
    match name {
        "bash" => args
            .get("command")
            .and_then(Value::as_str)
            .map(str::to_string),
        "run_command" => {
            let program = args.get("program").and_then(Value::as_str)?;
            let argv = tools::parse_command_args(args).unwrap_or_default();
            let mut parts = vec![program.to_string()];
            parts.extend(argv);
            Some(parts.join(" "))
        }
        _ => None,
    }
}

/// The `Config.verify` matching rule: `cmd` (trimmed) starts with, or equals, one of the
/// configured verify commands (each also trimmed). A prefix match — not exact-equality — so
/// `"cargo test --workspace"` still matches a configured `"cargo test"`.
fn command_matches_verify(cmd: &str, verify: &[String]) -> bool {
    let cmd = cmd.trim();
    verify.iter().any(|v| {
        let v = v.trim();
        !v.is_empty() && cmd.starts_with(v)
    })
}

/// Resolve the planner's per-request `max_tokens` cap: `AUTOCODE_MAX_TOKENS` overrides the default
/// (2048) when it parses as a positive integer. Unset or invalid keeps the default — truncation
/// from too small a budget was already a suspected cause of garbled tool calls, so a malformed
/// override must never silently collapse the budget further. Pure so it is directly unit-testable.
fn max_tokens_override(raw: Option<&str>) -> u32 {
    raw.and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(2048)
}

/// How many times the apply-before-answer gate will nudge a turn that tries to finish with no
/// applied edit before it honors the finish (Cluster 1, `NATIVE-FAILURE-ANALYSIS.md` Fix 1).
/// Bounded so a task that genuinely needs no change is never trapped in a loop.
const MAX_APPLY_NUDGES: u32 = 2;

/// The deterministic apply-before-answer / verify-before-done gate decision (Cluster 1). Pure so
/// it is directly unit-testable and can never fabricate a result — it only decides whether the
/// loop should inject one more continuation before accepting a finish.
#[derive(Debug, PartialEq, Eq)]
enum FinishGate {
    /// Accept the finish.
    Finish,
    /// The turn applied nothing — nudge it to apply the fix.
    NudgeApply,
    /// The turn applied an edit but never verified — nudge it to run the tests.
    NudgeVerify,
}

fn finish_gate(
    applied_edits: u32,
    successful_command: bool,
    apply_nudges: u32,
    verify_nudged: bool,
) -> FinishGate {
    if applied_edits == 0 {
        if apply_nudges < MAX_APPLY_NUDGES {
            FinishGate::NudgeApply
        } else {
            FinishGate::Finish
        }
    } else if !successful_command && !verify_nudged {
        FinishGate::NudgeVerify
    } else {
        FinishGate::Finish
    }
}

fn turn_finish_gate(
    chat_mode: bool,
    task_requires_edit: bool,
    applied_edits: u32,
    successful_command: bool,
    apply_nudges: u32,
    verify_nudged: bool,
) -> FinishGate {
    if chat_mode || !task_requires_edit {
        return FinishGate::Finish;
    }
    finish_gate(
        applied_edits,
        successful_command,
        apply_nudges,
        verify_nudged,
    )
}

fn task_requests_edit(task: &str) -> bool {
    let task = task.to_lowercase();
    [
        "fix",
        "implement",
        "add",
        "change",
        "modify",
        "edit",
        "update",
        "refactor",
        "migrat",
        "create",
        "write",
        "remove",
        "delete",
        "rename",
        "replace",
        "patch",
        "repair",
        "correct",
        "make",
        "upgrade",
        "bump",
        "stage",
        "restore",
        "rework",
        "resolve",
    ]
    .iter()
    .any(|word| word_leading_boundary_contains(&task, word))
}

/// Fan-out threshold for the ceiling-task routing trigger (Fix 4): the number of distinct
/// file-shaped tokens a task instruction must name before it counts as the "solution touches many
/// files" signal (`NATIVE-FAILURE-ANALYSIS.md`: "single file, ≤15 diff lines... harness-losable"
/// vs. "≥3 files... model-ceiling"). A live task has no ground-truth solution to diff, so the
/// task text's own file mentions are the closest zero-token proxy available at chat time.
const CEILING_FANOUT_THRESHOLD: usize = 3;

/// Extensions that make a bare token look like a source file reference rather than an ordinary
/// word (kept short and code-shaped; deliberately excludes prose-common extensions like `.md`).
const CEILING_CODE_EXTS: &[&str] = &[
    ".rs", ".py", ".js", ".jsx", ".ts", ".tsx", ".go", ".java", ".rb", ".c", ".h", ".hpp", ".cc",
    ".cpp", ".toml", ".json", ".yaml", ".yml",
];

/// Whether a bare token looks like a real file reference rather than ordinary prose. A
/// recognized code extension is always enough; a bare slash is NOT (`client/server`,
/// `input/output` are prose, not paths) — a slash only counts when the segment after the last
/// `/` itself carries a dotted suffix (e.g. `docs/readme.md`, an extension outside the curated
/// list but still clearly a filename).
fn looks_like_file_token(tok: &str) -> bool {
    if CEILING_CODE_EXTS.iter().any(|ext| tok.ends_with(ext)) {
        return true;
    }
    match tok.rsplit_once('/') {
        Some((_, last_segment)) => {
            !last_segment.is_empty() && last_segment.contains('.') && !last_segment.starts_with('.')
        }
        None => false,
    }
}

/// Count distinct file-shaped tokens named in a task instruction — the fan-out half of the Fix 4
/// deterministic-first signal. Pure string scanning, no I/O, no model call. Splits on commas and
/// semicolons as well as whitespace so a list like `a.rs,b.rs,c.rs` counts as three files, not one.
fn task_file_fanout(task: &str) -> usize {
    let mut seen = std::collections::HashSet::new();
    for raw in task.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';')) {
        let tok = raw.trim_matches(|c: char| matches!(c, '`' | '\'' | '"' | '(' | ')' | '.' | ':'));
        if tok.is_empty() {
            continue;
        }
        if looks_like_file_token(tok) {
            seen.insert(tok.to_string());
        }
    }
    seen.len()
}

/// Whether `needle` occurs in `haystack` at a word-start boundary (not preceded by an
/// alphanumeric character) — enough to stop a stem keyword like `migrat` (migrate/migration)
/// from firing inside an unrelated word (e.g. `immigration`). Only the LEADING edge is checked:
/// several keywords are deliberate stems meant to match multiple suffixes (`refactor` should
/// still catch `refactored`/`refactoring`), so this does not fully disambiguate whole words, and
/// it does not understand negation — "do not refactor" still fires. Both are known, deliberately
/// unhandled gaps in this zero-token heuristic (full NL negation handling would need a model
/// call, which the deterministic-first invariant rules out here).
fn word_leading_boundary_contains(haystack: &str, needle: &str) -> bool {
    let mut start = 0;
    while let Some(rel) = haystack[start..].find(needle) {
        let idx = start + rel;
        let before_is_alnum = haystack[..idx]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric);
        if !before_is_alnum {
            return true;
        }
        start = idx + 1;
    }
    false
}

/// Category keywords for the categories the analysis found wiped out (refactor 0/11, migration
/// 1/10, long-horizon 0/9 — `NATIVE-FAILURE-ANALYSIS.md` §A "Task *shape* dominates, not raw
/// difficulty") — the task-category half of the Fix 4 signal. Deliberately narrow: broader words
/// like "feature" appear in ordinary asks too often to be a reliable zero-token signal, so that
/// wiped-out category is left uncovered by keyword (deferred — see the routing writeup).
fn task_category_hint(task: &str) -> bool {
    let t = task.to_lowercase();
    [
        "refactor",
        "migrat", // migrate / migration
        "long-horizon",
        "long horizon",
        "across the codebase",
        "throughout the repo",
        "every file",
        "multi-file",
        "multiple files",
    ]
    .iter()
    .any(|kw| word_leading_boundary_contains(&t, kw))
}

/// The Fix 4 ceiling-task trigger: "Use the deterministic-first signal already available
/// (solution touches many files / task category / repo-map fan-out) to route these to a bigger
/// model... while keeping the cheap local model for single-file diagnostic/bugfix work where it
/// already wins." (`NATIVE-FAILURE-ANALYSIS.md`, Fix 4). Pure and unit-testable; never a model call.
fn ceiling_trigger(task: &str) -> bool {
    task_file_fanout(task) >= CEILING_FANOUT_THRESHOLD || task_category_hint(task)
}

/// Whether a gateway failure on the routed model should fall back to the pre-route base model
/// (honest-failure requirement: never fabricate a result, never loop forever). Fires only once
/// per run — `already_used` — and only when the model that just failed really is the routed one
/// and differs from the base (a no-op route, e.g. base == route target, never triggers a
/// fallback event because there is nothing to fall back from).
fn should_fallback_from_route(
    current_model: &str,
    route_model: &str,
    base_model: &str,
    already_used: bool,
) -> bool {
    !already_used && current_model == route_model && current_model != base_model
}

/// Cap a debug string at `max` bytes on a char boundary, appending a truncation note. Used only by
/// the opt-in content-capture mode (`AUTOCODE_EVENT_CONTENT`) — never on by default.
fn cap_content(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut cut = max;
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    format!(
        "{}…[truncated {} of {} bytes]",
        &s[..cut],
        s.len() - cut,
        s.len()
    )
}

/// Cap on the pinned plan reminder re-injected every round (see [`render_plan_pin`]) — a long
/// plan must never crowd out the rest of the request.
const PLAN_PIN_CHAR_CAP: usize = 2000;

/// Render a validated `propose_plan` snapshot (`{"revision":N,"steps":[{"label","state"}]}`) as
/// the pinned planning reminder re-injected every round. A small local model routinely loses
/// track of its own multi-step plan once enough tool-result history has scrolled it out of
/// context; re-stating the latest ACCEPTED plan from the harness's own record (never the model's
/// unverified claim) keeps the plan alive without trusting the model to remember it. `None` when
/// the snapshot doesn't have the expected shape (defensive — should not happen for an
/// already-validated plan).
fn render_plan_pin(plan: &Value) -> Option<String> {
    let revision = plan.get("revision").and_then(Value::as_u64)?;
    let steps = plan.get("steps").and_then(Value::as_array)?;
    let mut body = format!("Current plan (rev {revision}):\n");
    for s in steps {
        let label = s.get("label").and_then(Value::as_str).unwrap_or("");
        let state = s.get("state").and_then(Value::as_str).unwrap_or("todo");
        body.push_str(&format!("- [{state}] {label}\n"));
    }
    Some(cap_content(body.trim_end(), PLAN_PIN_CHAR_CAP))
}

impl RunReport {
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens + self.output_tokens
    }
}

pub struct Agent {
    gateway: Gateway,
    model: String,
    tools: Vec<Arc<dyn Tool>>,
    specs: Vec<ToolSpec>,
    mcp_loaded: bool,
    mcp_tool_ids: HashSet<String>,
    policy: ResolvedPolicy,
    sandbox: Arc<dyn SandboxAdapter>,
    secrets: SecretRegistry,
    session: Session,
    workspace: PathBuf,
    system_prompt: String,
    memory: Option<String>,
    repo_map: String,
    use_context: bool,
    max_rounds: u32,
    max_tokens: u32,
    assembler: Assembler,
    profile: Profile,
    hooks: Vec<crate::hooks::Hook>,
    /// The session working set (read-before-edit content), shared with the tool instances. The
    /// agent keeps a handle so it can compute an honest edit diff-stat from the real before/after
    /// content around each `edit_file`/`write_file` call.
    work: tools::Work,
    /// Honest per-tool-result stats keyed by the emitting `ToolResult` call_id (bytes / lines /
    /// exit_code / insertions-deletions), computed from real tool output. The kernel `ToolResult`
    /// event carries only a digest, so the serve bridge reads this side-map to enrich the wire
    /// `tool_result` payload the IDE renders (never fabricated — absent when not knowable).
    tool_stats: Arc<Mutex<HashMap<ToolCallId, Value>>>,
    /// Stream planner turns via SSE and emit live `ModelChunk` text deltas. Off by default
    /// (bench wants the whole response + honest usage, not incremental rendering); the IDE
    /// serve path opts in with [`Agent::set_stream`].
    stream: bool,
    /// Verify-gated internal retry (Fix 4, `NATIVE-FAILURE-ANALYSIS.md`). Default OFF — behavior is
    /// unchanged unless `AUTOCODE_VERIFY_RETRY=1`. When on, a completed-but-unverified turn triggers
    /// exactly ONE fresh-context retry against the same workspace. Failure is stochastic, so a
    /// second attempt converts a real fraction of `verified≠true` runs into passing ones with no
    /// model change.
    verify_retry: bool,
    /// Opt-in content capture (Fix 5). Default OFF — the event chain stays digest-only (its
    /// fabrication-proofing property). When `AUTOCODE_EVENT_CONTENT=1`, the per-tool side-map the
    /// serve bridge merges onto `tool_result` also carries bounded raw args + result body so an
    /// edit hunk / failing-test output is recoverable for debugging.
    capture_content: bool,
    /// Ceiling-task model routing (Fix 4). Default OFF — behavior is unchanged unless
    /// `AUTOCODE_MODEL_ROUTING=1`. When on and [`ceiling_trigger`] fires for the task, the run
    /// switches `model` to `route_model` for the whole turn and records a
    /// `RoutingDecision { reason: DeterministicFirst }` on the chain.
    model_routing: bool,
    /// The model this turn started with, before any ceiling-task route — kept so a routed-model
    /// failure has a real target to honestly fall back to (never fabricated).
    base_model: String,
    /// The stronger gateway model ceiling tasks route to. `AUTOCODE_ROUTE_MODEL`, default
    /// `bench_large` (`NATIVE-FAILURE-ANALYSIS.md` Fix 4 names `bench_large`/`glm-5.2` as
    /// examples; `bench_large` is the one already live as a real gateway alias).
    route_model: String,
    /// Set once the routed model has failed and the run has fallen back to `base_model` — caps
    /// the fallback to a single attempt per run so a persistently broken route can never loop.
    route_fallback_used: bool,
    /// The project's configured verify commands (`Config.verify`), if any. Empty by default (set
    /// via [`Agent::set_verify_commands`]) — matches the old, permissive behavior where any
    /// successful command counted. Non-empty narrows `RunReport.verified`/the verify-gate to
    /// require one of THESE commands specifically (see [`verify_signal`]).
    verify_commands: Vec<String>,
    history: Vec<Msg>,
    turn_system: Option<String>,
    base_sandbox: auto_policy::SandboxMode,
    chat_mode: bool,
}

const HISTORY_TURNS: usize = 16;

/// Read a boolean env toggle (`1`/`true`), defaulting to `false`. Behavior-affecting toggles are
/// read once at construction so every entry point (CLI `run`, `serve` chat, bench lane) honors them.
fn env_flag(key: &str) -> bool {
    matches!(std::env::var(key).as_deref(), Ok("1") | Ok("true"))
}

impl Agent {
    /// Build an agent for a profile, wired to the gateway + a fresh kernel session.
    #[allow(clippy::too_many_arguments)]
    pub fn build(
        profile: Profile,
        model: impl Into<String>,
        workspace: impl Into<PathBuf>,
        gateway: Gateway,
        session: Session,
        policy: ResolvedPolicy,
        sandbox: Arc<dyn SandboxAdapter>,
        max_rounds: u32,
    ) -> Self {
        let workspace = workspace.into();
        let work = tools::new_work();
        let (tool_set, system_prompt, use_context) = match profile {
            Profile::Autocode => (
                tools::coding_tools(work.clone()),
                prompts::AUTOCODE_SYSTEM.to_string(),
                true,
            ),
            Profile::Bash => (
                tools::bash_tools(),
                prompts::BASELINE_SYSTEM.to_string(),
                false,
            ),
            Profile::Undisciplined => (
                tools::undisciplined_tools(work.clone()),
                prompts::UNDISCIPLINED_SYSTEM.to_string(),
                false,
            ),
        };
        let specs: Vec<ToolSpec> = tool_set
            .iter()
            .map(|t| tools::to_spec(t.as_ref()))
            .collect();
        let memory = if use_context {
            context::load_memory(&workspace)
        } else {
            None
        };
        let repo_map = if use_context {
            context::repo_map(&workspace, 6000)
        } else {
            String::new()
        };
        let hooks = crate::hooks::load(&workspace);
        let model = model.into();
        let base_sandbox = policy.sandbox;
        Self {
            gateway,
            base_model: model.clone(),
            model,
            tools: tool_set,
            specs,
            mcp_loaded: false,
            mcp_tool_ids: HashSet::new(),
            policy,
            sandbox,
            secrets: SecretRegistry::new(),
            session,
            workspace,
            system_prompt,
            memory,
            repo_map,
            use_context,
            max_rounds,
            max_tokens: max_tokens_override(std::env::var("AUTOCODE_MAX_TOKENS").ok().as_deref()),
            assembler: Assembler::new(64_000),
            profile,
            hooks,
            work,
            tool_stats: Arc::new(Mutex::new(HashMap::new())),
            stream: false,
            verify_retry: env_flag("AUTOCODE_VERIFY_RETRY"),
            capture_content: env_flag("AUTOCODE_EVENT_CONTENT"),
            model_routing: env_flag("AUTOCODE_MODEL_ROUTING"),
            route_model: std::env::var("AUTOCODE_ROUTE_MODEL")
                .unwrap_or_else(|_| "bench_large".into()),
            route_fallback_used: false,
            verify_commands: Vec::new(),
            history: Vec::new(),
            turn_system: None,
            base_sandbox,
            chat_mode: false,
        }
    }

    pub fn set_chat_mode(&mut self, on: bool) {
        self.chat_mode = on;
    }

    pub fn set_turn_system(&mut self, text: Option<String>) {
        self.turn_system = text;
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn set_model(&mut self, model: impl Into<String>) {
        let model = model.into();
        self.base_model = model.clone();
        self.model = model;
    }

    pub fn set_read_only(&mut self, on: bool) {
        self.policy.sandbox = if on {
            auto_policy::SandboxMode::ReadOnly
        } else {
            self.base_sandbox
        };
    }

    /// The widest sandbox mode this agent was built with. Child agents use this value as a hard
    /// ceiling, so exposing it does not grant or widen authority.
    pub fn sandbox_mode(&self) -> auto_policy::SandboxMode {
        self.base_sandbox
    }

    pub fn push_history(&mut self, user: &str, assistant: &str) {
        self.history.push(Msg::User(user.to_string()));
        self.history.push(Msg::Assistant {
            text: assistant.to_string(),
            tool_calls: Vec::new(),
        });
        let max_msgs = HISTORY_TURNS * 2;
        if self.history.len() > max_msgs {
            let drop = self.history.len() - max_msgs;
            self.history.drain(..drop);
        }
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
    }

    /// Set the project's configured verify commands (`Config.verify`) — narrows
    /// `RunReport.verified`/the verify-gate to require one of these specifically ran and
    /// succeeded, instead of any successful command. A no-op (old, permissive behavior) when left
    /// empty, which is the default.
    pub fn set_verify_commands(&mut self, commands: Vec<String>) {
        self.verify_commands = commands;
    }

    /// Override the verify-gated internal retry toggle (Fix 4). Normally set from
    /// `AUTOCODE_VERIFY_RETRY`; exposed for explicit callers/tests.
    pub fn set_verify_retry(&mut self, on: bool) {
        self.verify_retry = on;
    }

    /// Override the ceiling-task model-routing toggle (Fix 4). Normally set from
    /// `AUTOCODE_MODEL_ROUTING`; exposed for explicit callers/tests.
    pub fn set_model_routing(&mut self, on: bool) {
        self.model_routing = on;
    }

    /// Override the ceiling-task route target (Fix 4). Normally set from
    /// `AUTOCODE_ROUTE_MODEL`; exposed for explicit callers/tests.
    pub fn set_route_model(&mut self, model: impl Into<String>) {
        self.route_model = model.into();
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    /// Shared handle to the honest per-tool-result stats side-map (call_id → `{bytes, lines,
    /// exit_code?, insertions?, deletions?}`). The serve bridge clones this and, when it forwards a
    /// `tool_result` envelope, merges the matching entry into the wire payload so the IDE's
    /// per-tool cards can show real output sizes and edit diff-stats. Empty for a run with no tools.
    pub fn tool_stats(&self) -> Arc<Mutex<HashMap<ToolCallId, Value>>> {
        Arc::clone(&self.tool_stats)
    }

    /// Enable SSE token streaming: planner turns emit live `ModelChunk` text deltas on the
    /// session event chain (they flow to the IDE via `on_event`). The accumulated result is
    /// identical to the non-streaming path, so correctness is unchanged.
    pub fn set_stream(&mut self, stream: bool) {
        self.stream = stream;
    }

    /// Append an extra system instruction (e.g. an invoked skill's prompt pack). Skills add
    /// instructions only — they never widen policy.
    pub fn augment_system(&mut self, text: &str) {
        self.system_prompt.push_str("\n\n");
        self.system_prompt.push_str(text);
    }

    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    /// Run the task to completion (or round/error limit). Returns the measured report.
    ///
    /// With the verify-gated internal retry enabled (Fix 4, off by default), a first attempt that
    /// finished WITHOUT honest verification (`verified ≠ Some(true)` and no hard error) triggers
    /// exactly ONE fresh-context retry against the same workspace. The better of the two attempts is
    /// returned: a verified retry wins; otherwise the retry (freshest, and it ran against the
    /// latest disk state) is returned. Never fabricates — `verified` is always the honest signal.
    ///
    /// Ceiling-task routing (Fix 4) is scoped to exactly this call: `route_fallback_used` resets
    /// at the top so every top-level run gets its own one-shot fallback, and `model` is restored
    /// to `base_model` before returning — on every path, success or failure — so a reused `Agent`
    /// never silently keeps running later, non-ceiling tasks on the bigger routed model.
    pub async fn run(&mut self, task: &str) -> RunReport {
        self.route_fallback_used = false;
        let turn_id = new_ulid();
        self.route_if_ceiling(task, turn_id);
        let first = self.run_once(task, turn_id).await;
        let result = if !self.verify_retry
            || first.error.is_some()
            || !first.finished
            || matches!(first.verified, Some(true))
        {
            first
        } else {
            let _ = self.session.append(
                Event::RetryClassified {
                    class: RetryClass::HarnessFault,
                    detail:
                        "verify-gated retry: first attempt finished unverified — one fresh-context \
                             retry against the same workspace"
                            .into(),
                },
                &EmitCtx::turn(new_ulid()),
            );
            let second = self.run_once(task, new_ulid()).await;
            if matches!(second.verified, Some(true)) || !second.finished {
                second
            } else if matches!(first.verified, Some(true)) {
                first
            } else {
                second
            }
        };
        self.model = self.base_model.clone();
        self.turn_system = None;
        result
    }

    /// Ceiling-task model routing (Fix 4, off by default — `AUTOCODE_MODEL_ROUTING=1`). When on
    /// and [`ceiling_trigger`] fires for this task, switch `model` to `route_model` for the whole
    /// turn and record the switch as a `RoutingDecision { reason: DeterministicFirst }` on the
    /// same turn the decision applies to — the same event `server.rs::chat` already emits for
    /// user-driven switches, so an autonomous route is exactly as observable as an explicit one.
    /// No event when it does not trigger (the baseline stays silent — the spec only asks for an
    /// observable route, not a null one).
    fn route_if_ceiling(&mut self, task: &str, turn_id: Ulid) {
        if !self.model_routing || self.base_model == self.route_model || !ceiling_trigger(task) {
            return;
        }
        self.model = self.route_model.clone();
        let _ = self.session.append(
            Event::RoutingDecision {
                role: EventRole::Planner,
                chose: ProviderId(self.model.clone()),
                reason: RouteReason::DeterministicFirst,
            },
            &EmitCtx::turn(turn_id),
        );
    }

    /// One attempt at the task (the Plan-Execute-Verify loop). `run` may invoke this twice when the
    /// verify-gated retry is enabled, each with its own fresh `turn_id`.
    async fn run_once(&mut self, task: &str, turn_id: Ulid) -> RunReport {
        let start = Instant::now();
        let tctx = EmitCtx::turn(turn_id);
        let _ = self.session.append(
            Event::TurnStarted {
                input: InputRef {
                    digest: dig(&json!({ "task": task })),
                },
            },
            &tctx,
        );
        crate::hooks::fire(
            &self.hooks,
            "session_start",
            &self.session,
            &self.policy,
            self.sandbox.as_ref(),
            &self.workspace,
            turn_id,
        );

        // History deliberately stores the raw user/assistant exchange rather than a copy of the
        // repository map. Re-attach the current map to the ephemeral request every turn so a
        // stateless gateway still sees repository context after turn one without growing history.
        let user0 = if self.use_context {
            format!("{}\n\n# Task\n{task}", self.repo_map)
        } else {
            task.to_string()
        };
        let system = match &self.turn_system {
            Some(extra) => format!("{}\n\n{extra}", self.system_prompt),
            None => self.system_prompt.clone(),
        };
        let mut msgs = vec![Msg::System(system)];
        msgs.extend(self.history.iter().cloned());
        msgs.push(Msg::User(user0));
        // Fed to the context Assembler each round (`context::plan_and_emit`) as the evictable
        // tool-observation fragments — exactly the bytes in the matching `msgs[.]` `Msg::Tool`
        // entry, so the Assembler's budget accounting matches what the request actually spends.
        let mut observations: Vec<String> = Vec::new();
        // Parallel to `observations`: the join key back to `msgs` (B5 — see `apply_evictions`).
        let mut tool_obs: Vec<ToolObsMeta> = Vec::new();
        // Which `msgs` indices have already been stubbed by a prior round's eviction decision
        // (idempotent — never re-stub, never "un-evict").
        let mut evicted_idx: HashSet<usize> = HashSet::new();
        // Honest verify evidence for `report.verified` (FM-5 follow-up): true once ANY
        // run_command/bash tool call in this run comes back with a non-error (exit 0) outcome.
        // Never inferred from the model's claim — only from the real `ToolResult`.
        let mut successful_command = false;
        // Honest verify evidence when `Config.verify` names real commands (item 3): true once a
        // run_command/bash call whose command text MATCHES one of them comes back non-error. See
        // [`verify_signal`] for how this combines with `successful_command`.
        let mut verify_command_matched = false;
        // Honest count of edits that actually changed the file (not merely attempted — a rejected
        // or no-op edit does not count). Drives the apply-before-answer gate: a turn that diagnosed
        // a fix in prose but applied nothing must not be allowed to finish.
        let mut applied_edits = 0u32;
        let mut apply_nudges = 0u32;
        let mut verify_nudged = false;
        let task_requires_edit =
            task_requests_edit(task) && self.policy.sandbox != auto_policy::SandboxMode::ReadOnly;
        const MAX_IDENTICAL_TOOL_ROUNDS: u32 = 3;
        // A model can evade an identical-call detector by cycling through several tools while
        // making no attempt to answer (the browser harness exposed this as navigate/snapshot/type
        // churn). Bound the whole tool-only streak too, then reserve a tool-free round in which
        // the model must synthesize from the observations it already has.
        const MAX_TOOL_ONLY_ROUNDS: u32 = 8;
        let mut last_tool_fingerprint: Option<String> = None;
        let mut identical_tool_rounds = 0u32;
        let mut tool_only_rounds = 0u32;
        let mut force_synthesis = false;
        // The latest ACCEPTED `propose_plan` snapshot, rendered for re-injection (item 4). Kept
        // separate from `msgs` so every round replaces last round's reminder instead of
        // accumulating one per round into the persisted history.
        let mut plan_pin: Option<String> = None;
        let mut report = RunReport {
            profile: self.profile.label().to_string(),
            model: self.model.clone(),
            ..Default::default()
        };

        let mcp_ready = if let Err(error) = self
            .load_mcp_tools(&Config::load(&self.workspace), &tctx)
            .await
        {
            let _ = self.session.append(
                Event::Error {
                    scope: auto_events::event::ErrorScope::Provider,
                    code: "mcp-tools".into(),
                    message: error.clone(),
                },
                &tctx,
            );
            report.error = Some(error);
            false
        } else {
            true
        };

        // Manual round counter (not a `for _ in 0..max_rounds`): the honest-failure fallback
        // below must retry the SAME round rather than consuming one — with `max_rounds == 1` a
        // plain range-for would exhaust the only iteration on the routed model's failure and the
        // base model would never actually be called (Fix 4 regression). `round` is incremented
        // at the top of every iteration and decremented back only on that one retry path, so
        // every other branch (nudge/finish/error) keeps the exact budget accounting a range-for
        // would have given it.
        let mut round = 0u32;
        while mcp_ready && round < self.max_rounds {
            round += 1;
            // Reserve the final configured model call for synthesis once at least one tool round
            // has run. Setting this after the final dispatch is too late: the loop has no call
            // left in which the model can answer.
            if !force_synthesis && tool_only_rounds > 0 && round == self.max_rounds {
                force_synthesis = true;
                msgs.push(Msg::User(prompts::SYNTHESIS_NUDGE.to_string()));
            }
            if self.use_context {
                let plan = context::plan_and_emit(
                    &self.session,
                    &mut self.assembler,
                    turn_id,
                    &self.system_prompt,
                    self.memory.as_deref(),
                    &self.repo_map,
                    task,
                    &observations,
                );
                // B5: apply the Assembler's eviction decisions to the real request array —
                // previously ContextPlan was logging-only and `msgs` grew unboundedly.
                // OPT-IN: measured −3 on the weekly bench (oldest-first eviction deletes the
                // early reference read exactly on long iterative tasks), so the mutation is
                // gated until the selection policy is smarter. Planning still runs above
                // unconditionally — ContextPlan events and budget accounting are unchanged.
                if context_evict_enabled(std::env::var("AUTOCODE_CONTEXT_EVICT").ok().as_deref()) {
                    apply_evictions(
                        &plan,
                        &tool_obs,
                        observations.len(),
                        &mut msgs,
                        &mut evicted_idx,
                    );
                }
            }

            let corr = new_ulid();
            // One step = this model request plus the tool/effect work it causes, so the
            // step identity is minted alongside the request correlation id.
            let step_id = StepId::new();
            let _ = self.session.append(
                Event::ModelRequest {
                    provider: ProviderId("gateway".into()),
                    role: EventRole::Planner,
                    req_digest: dig(&json!({ "model": self.model, "messages": msgs.len() })),
                },
                &corr_ctx(turn_id, corr),
            );

            // Item 4 (plan persistence): pin the latest ACCEPTED plan as the last message of THIS
            // request only — never persisted into `msgs` itself, so each round's pin replaces the
            // last one instead of accumulating a growing stack of stale reminders.
            let mut pinned_storage;
            let send_msgs: &[Msg] = if let Some(p) = &plan_pin {
                pinned_storage = msgs.clone();
                pinned_storage.push(Msg::User(p.clone()));
                &pinned_storage
            } else {
                &msgs
            };

            // Streaming path emits live `ModelChunk` text deltas on the same correlated event
            // context as `ModelResponse`, so they interleave correctly on the hash chain and
            // reach the IDE via `on_event` before the turn completes. Tool-call fragments still
            // accumulate into the identical `ChatResult`; only text is surfaced live (the
            // kernel's `ChunkDelta::ToolCall` id is a Ulid, provider tool-call ids are opaque
            // strings — so per-fragment tool-call chunks are a deliberate v0 boundary).
            let round_specs: &[ToolSpec] = if force_synthesis { &[] } else { &self.specs };
            let call = if self.stream {
                let sess = &self.session;
                let cctx = corr_ctx(turn_id, corr);
                self.gateway
                    .chat_stream(&self.model, send_msgs, round_specs, self.max_tokens, |d| {
                        if let StreamDelta::Text(text) = d {
                            let _ = sess.append(
                                Event::ModelChunk {
                                    correlation_id: corr,
                                    delta: ChunkDelta::Text { text },
                                },
                                &cctx,
                            );
                        }
                    })
                    .await
            } else {
                self.gateway
                    .chat(&self.model, send_msgs, round_specs, self.max_tokens)
                    .await
            };
            let res = match call {
                Ok(r) => r,
                Err(e) => {
                    // Honest-failure fallback (Fix 4): a failure on the ceiling-routed model
                    // falls back to the pre-route base model exactly once, then retries this
                    // round — never fabricates a result, never loops (route_fallback_used caps
                    // it to a single attempt per run; a base-model failure still hard-errors).
                    if should_fallback_from_route(
                        &self.model,
                        &self.route_model,
                        &self.base_model,
                        self.route_fallback_used,
                    ) {
                        self.route_fallback_used = true;
                        self.model = self.base_model.clone();
                        let _ = self.session.append(
                            Event::RoutingDecision {
                                role: EventRole::Planner,
                                chose: ProviderId(self.model.clone()),
                                reason: RouteReason::Fallback,
                            },
                            &tctx,
                        );
                        // Budget-neutral retry: this attempt never got a real answer, so it must
                        // not count against `max_rounds` (see the comment on `round` above).
                        round -= 1;
                        continue;
                    }
                    let _ = self.session.append(
                        Event::Error {
                            scope: auto_events::event::ErrorScope::Provider,
                            code: "gateway".into(),
                            message: e.to_string(),
                        },
                        &tctx,
                    );
                    report.error = Some(e.to_string());
                    break;
                }
            };

            report.rounds += 1;
            report.input_tokens += res.input_tokens as u64;
            report.output_tokens += res.output_tokens as u64;
            let usage = Usage {
                input_tokens: res.input_tokens,
                output_tokens: res.output_tokens,
                reasoning_tokens: 0,
            };
            let _ = self.session.append(
                Event::ModelResponse {
                    correlation_id: corr,
                    finish: finish_from(&res.finish),
                    usage,
                },
                &corr_ctx(turn_id, corr),
            );
            let _ = self.session.append(
                Event::UsageCost {
                    role: EventRole::Planner,
                    usage,
                    cost_micros: None,
                },
                &tctx,
            );

            if res.tool_calls.is_empty() {
                let text = res.text;
                msgs.push(Msg::Assistant {
                    text: text.clone(),
                    tool_calls: vec![],
                });
                // Apply-before-answer / verify-before-done gate (Cluster 1). Only the disciplined
                // autocode profile runs it — the baselines exist to measure the loop WITHOUT this
                // discipline. Bounded (≤ MAX_APPLY_NUDGES apply nudges + 1 verify nudge), so a
                // genuine no-op or no-verify-needed finish is always eventually honored. Never
                // fabricates: `verified` is still derived only from real command outcomes.
                if self.profile == Profile::Autocode {
                    let verified = verify_signal(
                        successful_command,
                        verify_command_matched,
                        !self.verify_commands.is_empty(),
                    );
                    match turn_finish_gate(
                        self.chat_mode,
                        task_requires_edit,
                        applied_edits,
                        verified,
                        apply_nudges,
                        verify_nudged,
                    ) {
                        FinishGate::NudgeApply => {
                            apply_nudges += 1;
                            let _ = self.session.append(
                                Event::RetryClassified {
                                    class: RetryClass::ModelFault,
                                    detail: format!(
                                        "apply-gate: turn ended with no applied edit — nudging to apply ({apply_nudges}/{MAX_APPLY_NUDGES})"
                                    ),
                                },
                                &tctx,
                            );
                            // Not pushed to `observations`: this reminder has no backing
                            // `Msg::Tool` entry (it lives only as the `Msg::User` above), so it
                            // isn't an eviction candidate — `observations` stays 1:1 with
                            // `tool_obs` (see `apply_evictions`).
                            msgs.push(Msg::User(prompts::APPLY_NUDGE.to_string()));
                            continue;
                        }
                        FinishGate::NudgeVerify => {
                            verify_nudged = true;
                            let _ = self.session.append(
                                Event::RetryClassified {
                                    class: RetryClass::ModelFault,
                                    detail: "verify-gate: edit applied but no passing verification ran — nudging to run the tests".into(),
                                },
                                &tctx,
                            );
                            // Same reasoning as the apply-gate branch above: no backing
                            // `Msg::Tool`, so not an eviction candidate.
                            msgs.push(Msg::User(prompts::VERIFY_NUDGE.to_string()));
                            continue;
                        }
                        FinishGate::Finish => {}
                    }
                }
                report.final_text = text;
                report.finished = true;
                break;
            }

            // Cluster 2: repair batched/concatenated tool-call names (e.g. read_fileread_file…)
            // BEFORE dispatch — split recoverable ones into clean individual calls so the model is
            // never blinded by a null-param read.
            let tcs = self.expand_batched_calls(res.tool_calls.clone(), turn_id);
            if force_synthesis {
                msgs.push(Msg::Assistant {
                    text: res.text,
                    tool_calls: tcs.clone(),
                });
                for tc in &tcs {
                    report.tool_calls += 1;
                    msgs.push(Msg::Tool {
                        call_id: tc.id.clone(),
                        content: "tool call rejected: tools are disabled for the final synthesis round; answer from the existing results".into(),
                    });
                }
                msgs.push(Msg::User(prompts::SYNTHESIS_NUDGE.to_string()));
                continue;
            }
            let tool_fingerprint = tcs
                .iter()
                .map(|tc| format!("{}\u{0}{}", tc.name, tc.arguments))
                .collect::<Vec<_>>()
                .join("\u{1}");
            if last_tool_fingerprint.as_deref() == Some(tool_fingerprint.as_str()) {
                identical_tool_rounds += 1;
            } else {
                last_tool_fingerprint = Some(tool_fingerprint);
                identical_tool_rounds = 1;
            }
            tool_only_rounds += 1;
            msgs.push(Msg::Assistant {
                text: res.text,
                tool_calls: tcs.clone(),
            });

            for tc in &tcs {
                report.tool_calls += 1;
                match tc.name.as_str() {
                    "edit_file" | "write_file" => report.edits += 1,
                    "run_command" | "bash" => {
                        report.commands += 1;
                        report.ran_command = true;
                    }
                    _ => {}
                }
                let call_id = ToolCallId::new();
                let _ = self.session.append(
                    Event::ToolCall {
                        call_id,
                        step_id,
                        tool: ToolId(tc.name.clone()),
                        args_digest: dig(&json!({ "args": tc.arguments })),
                    },
                    &tctx,
                );
                // Parse failures degrade stats/verify-matching downstream, so they must at
                // least be diagnosable — the same parse inside dispatch reports to the model,
                // but this copy feeds edit snapshots and the verify gate silently.
                let args: Value = serde_json::from_str(&tc.arguments).unwrap_or_else(|e| {
                    crate::debuglog::record(
                        "agent",
                        "args_parse_err",
                        &json!({"tool": tc.name, "err": e.to_string()}),
                    );
                    Value::Null
                });
                // Snapshot the pre-edit content BEFORE dispatch so an honest diff-stat can be taken
                // against the tool's post-write state (the tool updates the shared work set).
                let before = self.edit_target_snapshot(&tc.name, &args);
                let (mut text, is_error, outcome) = self.dispatch(tc, turn_id, call_id).await;
                // B4: fire the declared-but-previously-unfired post_tool_call hooks, and after
                // a successful edit/write run a fast syntax check (Python to start — the
                // dominant task language) and append the result so the model gets immediate
                // compile feedback without spending a separate run_command turn. The ACI lever
                // (arxiv 2405.15793): observation tokens dominate ReAct spend, and a syntax
                // error caught in-round is a turn saved.
                if matches!(tc.name.as_str(), "edit_file" | "write_file") && !is_error {
                    crate::hooks::fire(
                        &self.hooks,
                        "post_tool_call",
                        &self.session,
                        &self.policy,
                        self.sandbox.as_ref(),
                        &self.workspace,
                        turn_id,
                    );
                    if let Some(note) = self.post_edit_syntax_check(&tc.arguments) {
                        text.push_str(&note);
                    }
                }
                if matches!(tc.name.as_str(), "run_command" | "bash") && !is_error {
                    successful_command = true;
                    if !self.verify_commands.is_empty() {
                        if let Some(cmd) = command_text(&tc.name, &args) {
                            if command_matches_verify(&cmd, &self.verify_commands) {
                                verify_command_matched = true;
                            }
                        }
                    }
                }
                // Compute honest result stats (real bytes/lines/exit/diff — never fabricated).
                let stats = self.result_stats(&tc.name, &args, outcome.as_ref(), before);
                // An edit/write with real stats means the file actually changed — the honest signal
                // for the apply-before-answer gate (a rejected/no-op edit does NOT count).
                if matches!(tc.name.as_str(), "edit_file" | "write_file") && stats.is_some() {
                    applied_edits += 1;
                }
                // Item 4: a successful `propose_plan` carries the validated snapshot in `stats`
                // (see `result_stats`'s `"propose_plan"` arm) — pin it for re-injection next round.
                if tc.name == "propose_plan" {
                    if let Some(plan) = stats.as_ref().and_then(|s| s.get("plan")) {
                        plan_pin = render_plan_pin(plan);
                    }
                }
                // Publish stats (+ opt-in bounded content) under this call_id BEFORE the event
                // fires, so the serve bridge sees them already present when it forwards the
                // `tool_result` envelope.
                let mut entry = stats.unwrap_or_else(|| json!({}));
                if self.capture_content {
                    if let Some(obj) = entry.as_object_mut() {
                        obj.insert(
                            "args_content".into(),
                            json!(cap_content(&tc.arguments, 4096)),
                        );
                        obj.insert("result_content".into(), json!(cap_content(&text, 4096)));
                    }
                }
                if entry.as_object().is_some_and(|o| !o.is_empty()) {
                    // Poison-proof: a panic elsewhere while this lock was held must not also
                    // kill stats publishing (the map stays consistent — inserts are atomic).
                    self.tool_stats
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(call_id, entry);
                }
                let _ = self.session.append(
                    Event::ToolResult {
                        call_id,
                        outcome: ToolOutcomeRef {
                            digest: dig(&json!({ "text": &text })),
                            is_error,
                        },
                    },
                    &tctx,
                );
                let fed = truncate(&text, 6000);
                // Record the join key BEFORE pushing, so `msg_idx` is exactly where the
                // `Msg::Tool` below lands — the mapping `apply_evictions` uses to turn the
                // Assembler's fragment-level decision back into a real message to stub (B5).
                tool_obs.push(ToolObsMeta {
                    msg_idx: msgs.len(),
                    tool_name: tc.name.clone(),
                    len: fed.len(),
                });
                // Fed to the Assembler as the fragment content — identical bytes to what's
                // actually sent in `msgs`, so its budget accounting reflects the real request.
                observations.push(fed.clone());
                msgs.push(Msg::Tool {
                    call_id: tc.id.clone(),
                    content: fed,
                });
            }
            if identical_tool_rounds >= MAX_IDENTICAL_TOOL_ROUNDS
                || tool_only_rounds >= MAX_TOOL_ONLY_ROUNDS
            {
                force_synthesis = true;
                msgs.push(Msg::User(prompts::SYNTHESIS_NUDGE.to_string()));
            }
        }

        if !report.finished && report.error.is_none() {
            report.error = Some(format!(
                "round limit exceeded after {} model rounds without a final answer",
                report.rounds
            ));
        }

        crate::hooks::fire(
            &self.hooks,
            "session_end",
            &self.session,
            &self.policy,
            self.sandbox.as_ref(),
            &self.workspace,
            turn_id,
        );
        let terminal_finish = if report.finished {
            FinishReason::Stop
        } else if report
            .error
            .as_deref()
            .is_some_and(|error| error.starts_with("round limit exceeded"))
        {
            FinishReason::Length
        } else {
            FinishReason::Error
        };
        let _ = self.session.append(
            Event::TurnCompleted {
                finish: terminal_finish,
            },
            &tctx,
        );
        report.wall_ms = start.elapsed().as_millis();
        report.events = self.session.read_all().map(|e| e.len()).unwrap_or(0);
        report.chain_ok = self.session.verify().is_ok();
        report.verified = verified_from(
            report.edits,
            verify_signal(
                successful_command,
                verify_command_matched,
                !self.verify_commands.is_empty(),
            ),
        );
        // Honest final model (a mid-run route fallback can change `self.model` after the report
        // was seeded at the top of this function — never report the model the run started with
        // if it isn't the one that actually finished it).
        report.model = self.model.clone();
        report
    }

    async fn load_mcp_tools(&mut self, cfg: &Config, tctx: &EmitCtx) -> Result<(), String> {
        if self.mcp_loaded {
            return Ok(());
        }

        let options = mcp_client::McpClientOptions {
            danger_full_access: self.policy.sandbox == SandboxMode::DangerFullAccess,
        };
        let loaded = match mcp_client::load_configured_tools(cfg, &self.workspace, options).await {
            Ok(loaded) => loaded,
            Err(error) => return Err(format!("required MCP server failed: {error}")),
        };
        for warning in loaded.warnings {
            crate::debuglog::record("mcp", "tool-load-warning", &json!({ "warning": warning }));
            let _ = self.session.append(
                Event::RetryClassified {
                    class: RetryClass::ModelFault,
                    detail: format!("mcp warning: {warning}"),
                },
                tctx,
            );
        }
        // A previous partial load is replaced, not extended, when an optional server is retried.
        // This drops the old client processes and prevents duplicate model-visible tool names.
        if !self.mcp_tool_ids.is_empty() {
            self.tools
                .retain(|tool| !self.mcp_tool_ids.contains(&tool.id().0));
            self.mcp_tool_ids.clear();
        }
        if !loaded.tools.is_empty() {
            self.mcp_tool_ids
                .extend(loaded.tools.iter().map(|tool| tool.id().0));
            self.tools.extend(loaded.tools);
            self.specs = self
                .tools
                .iter()
                .map(|tool| tools::to_spec(tool.as_ref()))
                .collect();
        }
        // Descriptor-safety warnings are stable and do not merit reconnecting every turn. An
        // unavailable optional server can recover, so only that condition leaves loading open.
        self.mcp_loaded = loaded.optional_failures == 0;
        Ok(())
    }

    /// The tool names advertised to the model this run (for batched-call detection).
    fn known_tool_names(&self) -> Vec<&str> {
        self.specs.iter().map(|s| s.name.as_str()).collect()
    }

    /// Cluster 2: expand a batched/concatenated tool call (`read_fileread_file…` or the
    /// heterogeneous `read_fileedit_file`) into clean individual calls when the concatenated
    /// arguments recover as N sequential JSON objects. Unrecoverable mangled calls are left
    /// untouched — [`Agent::dispatch`] then surfaces the structured, retryable hint instead of
    /// a silent null-param failure. Normal calls pass through.
    fn expand_batched_calls(&self, tcs: Vec<GwToolCall>, turn_id: Ulid) -> Vec<GwToolCall> {
        let known = self.known_tool_names();
        let mut out = Vec::with_capacity(tcs.len());
        for tc in tcs {
            if let Some(names) = tools::detect_concatenated_tools(&tc.name, &known) {
                let k = names.len();
                // B3/Fix3: require a CLEAN full split — strict parse (no trailing garbage) AND
                // part count exactly matching the recovered name count. A partial split
                // previously silently dropped the model's remaining calls (take_while truncated
                // on first error); now it falls through to dispatch, which returns the hint.
                if let Some(parts) = tools::split_concatenated_args(&tc.arguments) {
                    if parts.len() == k {
                        // B3/Fix4: emit a distinct observability event so a successful split is
                        // visible in the event log (resolves the "repair vs upstream fix"
                        // ambiguity permanently — countable via the `batched_call_split:` prefix).
                        let _ = self.session.append(
                            Event::RetryClassified {
                                class: RetryClass::ModelFault,
                                detail: format!(
                                    "batched_call_split: recovered {k} calls ({}) from \
                                     concatenated name `{}`",
                                    names.join("+"),
                                    tc.name
                                ),
                            },
                            &EmitCtx::turn(turn_id),
                        );
                        for (i, (name, arguments)) in names.into_iter().zip(parts).enumerate() {
                            out.push(GwToolCall {
                                id: format!("{}_{i}", tc.id),
                                name,
                                arguments,
                            });
                        }
                        continue;
                    }
                }
                // Unrecoverable — keep the original so dispatch returns the structured hint.
            }
            out.push(tc);
        }
        out
    }

    async fn dispatch(
        &self,
        tc: &GwToolCall,
        turn_id: Ulid,
        call_id: ToolCallId,
    ) -> (String, bool, Option<ToolOutcome>) {
        let Some(tool) = self.tools.iter().find(|t| t.id().0 == tc.name).cloned() else {
            // Cluster 2 / B3 Fix 2+6: a concatenated batch reaches here because its arguments
            // could not be cleanly recovered. Reject with a structured, retryable instruction
            // rather than an opaque "unknown tool". detect_concatenated_tools covers both the
            // homogeneous self-repeat and heterogeneous shapes (read_fileedit_file).
            let known = self.known_tool_names();
            if let Some(parts) = tools::detect_concatenated_tools(&tc.name, &known) {
                log_toolcall(
                    tc,
                    "concatenated_split_hint",
                    json!({"parts": parts, "known": known}),
                );
                return (tools::concatenated_call_hint(&tc.name, &parts), true, None);
            }
            // Fix 6: even when the name does not partition cleanly, ≥2 known tool names embedded
            // in it is a strong signal the model tried to fuse parallel calls — still hint so it
            // retries each separately instead of seeing an opaque "unknown tool".
            let embedded = known.iter().filter(|&&k| tc.name.contains(k)).count();
            if embedded >= 2 {
                log_toolcall(tc, "concatenated_embedded_hint", json!({"known": known}));
                return (
                    format!(
                        "tool-call rejected: `{}` looks like multiple tool calls concatenated \
                         into one. Issue each as a SEPARATE tool call, one per response.",
                        tc.name
                    ),
                    true,
                    None,
                );
            }
            log_toolcall(tc, "unknown_tool", json!({"known": known}));
            return (format!("unknown tool: {}", tc.name), true, None);
        };
        // Parsed EXPLICITLY rather than `.unwrap_or(Value::Null)`: a model that emits malformed
        // argument JSON and a model that omits a required argument both end up at the same
        // "missing string arg `path`" error downstream, which makes the two indistinguishable in
        // the logs — and they need opposite repairs (re-ask for valid JSON vs. supply the field).
        let args: Value = match serde_json::from_str(&tc.arguments) {
            Ok(v) => {
                log_toolcall(tc, "dispatched", json!({"args_parse": "ok"}));
                v
            }
            Err(e) => {
                log_toolcall(
                    tc,
                    "args_parse_error",
                    json!({"error": e.to_string(), "arg_len": tc.arguments.len()}),
                );
                Value::Null
            }
        };
        let declared = tool.declared_effects().to_vec();
        let ctx = AutoCtx {
            session: &self.session,
            policy: &self.policy,
            sandbox: self.sandbox.as_ref(),
            secrets: &self.secrets,
            workspace: &self.workspace,
            declared: &declared,
            turn_id,
            tool_call_id: call_id,
        };
        match tool.call(args, &ctx).await {
            Ok(o) => {
                if o.is_error {
                    log_toolcall(
                        tc,
                        "tool_reported_error",
                        json!({"output": truncate_for_log(&render_outcome(&o))}),
                    );
                }
                (render_outcome(&o), o.is_error, Some(o))
            }
            Err(e) => {
                log_toolcall(tc, "tool_error", json!({"error": e.to_string()}));
                (format!("tool error: {e}"), true, None)
            }
        }
    }

    /// B4: after a successful edit_file/write_file, run a fast syntax check on the edited file
    /// when the language is supported (Python to start — the dominant task language) and return
    /// a short note to append to the tool observation. `None` (no note) when the file isn't
    /// checkable, python3 is absent, or the check itself fails — never breaks the turn. Uses
    /// `compile()` over the file content (pure parse, no .pyc writes) through the same sandbox
    /// every other process spawn goes through, so it inherits the existing 25s wall guard.
    fn post_edit_syntax_check(&self, arguments: &str) -> Option<String> {
        let args: Value = serde_json::from_str(arguments).ok()?;
        let path = args.get("path").and_then(Value::as_str)?;
        if !path.ends_with(".py") {
            return None;
        }
        let abs = tools::resolve_in_workspace(&self.workspace, path).ok()?;
        let mut req = auto_effect::request(
            auto_effect::EffectClass::ProcessSpawn,
            auto_effect::RiskTier::WorkspaceWrite,
            auto_effect::EffectTarget::None,
            new_ulid(),
        );
        // `compile()` parses without importing — no side effects, no .pyc. The path travels as
        // argv[1] (never string-interpolated), so unusual characters can't break the snippet.
        req.params = json!({
            "program": "python3",
            "args": [
                "-c",
                "import sys; compile(open(sys.argv[1]).read(), sys.argv[1], 'exec')",
                abs.to_string_lossy()
            ]
        });
        let res = crate::exec::execute_effect(&req, self.sandbox.as_ref(), &self.workspace).ok()?;
        let exit = res.get("exit").and_then(Value::as_i64).unwrap_or(-1);
        if exit == 0 {
            return Some("\n\n[syntax check: ok]".to_string());
        }
        // Keep the diagnostic short — the SyntaxError line + a couple of traceback frames.
        let stderr = res
            .get("stderr")
            .and_then(Value::as_str)
            .unwrap_or("(no stderr)");
        let note = stderr.lines().take(6).collect::<Vec<_>>().join("\n");
        Some(format!(
            "\n\n[syntax check FAILED — fix this before continuing]\n{note}"
        ))
    }

    /// The current shared-work content of an `edit_file`/`write_file` target, captured before the
    /// call so the post-call state can be diffed against it. `None` for other tools or an
    /// unresolvable path; `Some("")` for a not-yet-seen (new) file so a fresh write reads as all
    /// insertions.
    fn edit_target_snapshot(&self, name: &str, args: &Value) -> Option<String> {
        if name != "edit_file" && name != "write_file" {
            return None;
        }
        let path = args.get("path").and_then(Value::as_str)?;
        let abs = tools::resolve_in_workspace(&self.workspace, path).ok()?;
        Some(
            self.work
                .lock()
                .unwrap()
                .read_files
                .get(&abs)
                .cloned()
                .unwrap_or_default(),
        )
    }

    /// Build the honest additive stats for one tool result, or `None` when nothing real is
    /// knowable. Every number is derived from actual output/content — there is no token estimate
    /// (per-tool tokenizer usage is model-side and not knowable here, so no `tokens` field is ever
    /// emitted).
    fn result_stats(
        &self,
        name: &str,
        args: &Value,
        outcome: Option<&ToolOutcome>,
        before: Option<String>,
    ) -> Option<Value> {
        match name {
            // Read: the real on-disk content the tool cached in the work set (raw, not the
            // line-numbered rendering the model sees).
            "read_file" => {
                let path = args.get("path").and_then(Value::as_str)?;
                let abs = tools::resolve_in_workspace(&self.workspace, path).ok()?;
                let g = self.work.lock().unwrap();
                Some(size_stats(g.read_files.get(&abs)?))
            }
            // Search / listing: the length of the produced result body is the honest output size.
            "list_files" | "grep" => Some(size_stats(&outcome_content(outcome?))),
            // Command: output size = stdout+stderr framing; exit code parsed from autocode's own
            // `exit {N}` summary (the format this harness controls), absent when staged.
            "run_command" | "bash" => {
                let o = outcome?;
                Some(command_stats(&o.summary, &outcome_content(o)))
            }
            // Edit / write: a real line diff-stat between the before-snapshot and the tool's
            // post-write state. Omitted entirely when nothing changed (e.g. a rejected or staged
            // edit) so the card shows no misleading `+0 −0`.
            "edit_file" | "write_file" => {
                let path = args.get("path").and_then(Value::as_str)?;
                let abs = tools::resolve_in_workspace(&self.workspace, path).ok()?;
                let after = self
                    .work
                    .lock()
                    .unwrap()
                    .read_files
                    .get(&abs)
                    .cloned()
                    .unwrap_or_default();
                let (ins, del) = tools::diff_stat(&before.unwrap_or_default(), &after);
                if ins == 0 && del == 0 {
                    return None;
                }
                Some(json!({ "insertions": ins, "deletions": del }))
            }
            // Task plan: attach the ACCEPTED plan snapshot so the serve bridge merges it into the
            // `tool_result` envelope the IDE's Plan rail parses. Honest by construction: only a
            // non-error outcome (the tool already enforced shape + monotonic revision) yields a
            // payload, re-normalized through the same pure validator — a rejected plan attaches
            // nothing and renders nothing. Retires when the spec-amend TaskPlan kernel event lands
            // (docs/plans/wave-e/01) — the IDE then parses the canonical event instead.
            "propose_plan" => {
                let o = outcome?;
                if o.is_error {
                    return None;
                }
                tools::validate_plan(args, None)
                    .ok()
                    .map(|plan| json!({ "plan": plan }))
            }
            _ => None,
        }
    }
}

/// `{bytes, lines}` for a body of output — the honest output size a read/search/list result
/// produced. Pure so it is directly unit-testable per tool.
fn size_stats(body: &str) -> Value {
    json!({ "bytes": body.len(), "lines": body.lines().count() })
}

/// `{bytes, exit_code?}` for a command result. `bytes` is the stdout+stderr output size; the exit
/// code is read from autocode's own `exit {N}` summary line (a format this harness controls) and is
/// omitted when the command was staged for review rather than run (no honest code to report).
fn command_stats(summary: &str, body: &str) -> Value {
    let mut v = json!({ "bytes": body.len() });
    if let Some(code) = summary
        .strip_prefix("exit ")
        .and_then(|s| s.trim().parse::<i64>().ok())
    {
        v["exit_code"] = json!(code);
    }
    v
}

/// The textual body a tool result carries (Text / command stdout+stderr / listing), concatenated —
/// used only to size the honest output-length stat.
fn outcome_content(o: &ToolOutcome) -> String {
    use auto_tool::Block;
    let mut parts: Vec<String> = Vec::new();
    for b in &o.blocks {
        match b {
            Block::Text(t) => parts.push(t.clone()),
            Block::CommandResult { stdout, stderr, .. } => {
                parts.push(stdout.clone());
                parts.push(stderr.clone());
            }
            Block::Listing(items) => parts.push(items.join("\n")),
            _ => {}
        }
    }
    parts.join("\n")
}

fn dig(v: &Value) -> Hash {
    auto_events::digest(&auto_events::jcs::canonicalize(v))
}

fn corr_ctx(turn_id: Ulid, correlation_id: Ulid) -> EmitCtx {
    EmitCtx {
        turn_id: Some(auto_events::event::TurnId(turn_id)),
        causation_id: None,
        correlation_id: Some(correlation_id),
    }
}

fn finish_from(s: &str) -> FinishReason {
    match s {
        "stop" => FinishReason::Stop,
        "length" => FinishReason::Length,
        "tool_calls" | "function_call" => FinishReason::ToolCalls,
        _ => FinishReason::Stop,
    }
}

fn render_outcome(o: &ToolOutcome) -> String {
    use auto_tool::Block;
    let mut parts = vec![o.summary.clone()];
    for b in &o.blocks {
        match b {
            Block::Text(t) => parts.push(t.clone()),
            Block::CommandResult {
                exit,
                stdout,
                stderr,
            } => parts.push(format!("exit={exit}\n{stdout}\n{stderr}")),
            Block::Diagnostic {
                severity,
                message,
                location,
            } => parts.push(format!(
                "[{severity}] {message} {}",
                location.clone().unwrap_or_default()
            )),
            Block::Listing(items) => parts.push(items.join("\n")),
            _ => {}
        }
    }
    parts.join("\n").trim().to_string()
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        let mut cut = max;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        format!("{}\n…[truncated {} chars]", &s[..cut], s.len() - cut)
    }
}

/// Join key from an `observations[i]` fragment (fed to the Assembler) back to the real
/// request array (B5). Recorded at the exact point a tool observation is pushed, so
/// `msgs[msg_idx]` is always the `Msg::Tool` this metadata describes.
struct ToolObsMeta {
    msg_idx: usize,
    tool_name: String,
    len: usize,
}

/// Apply the Assembler's per-round eviction decisions to the live `msgs` history — the whole
/// of B5. `context::plan_and_emit` scores tool-observation fragments and reports which ones
/// don't fit the budget (`plan.evicted`), keyed by ids of the form `"obs{age_rank:06}"` where
/// `age_rank` counts back from the newest observation (see `context::plan_and_emit`). This
/// turns each evicted id back into a chronological index (`obs_count - 1 - age_rank`), looks up
/// the `msgs` index it corresponds to via `tool_obs`, and replaces that message's content with
/// an honest stub — the call still shows in history, nothing is fabricated or silently
/// dropped. Idempotent via `evicted_idx`: a message stubbed in an earlier round is never
/// touched again (and never "un-evicted" just because it fell out of a later round's decision
/// set), and pinned/non-tool messages are never candidates because only real tool observations
/// ever appear in `tool_obs`.
/// Whether B5 eviction actually mutates the request history. Default OFF: the blanket
/// oldest-first policy measured −3 tasks on the weekly bench (it evicts the early reference
/// read on long iterative tasks). `AUTOCODE_CONTEXT_EVICT=1`/`true` opts in for measurement.
/// Pure for unit-testability.
fn context_evict_enabled(raw: Option<&str>) -> bool {
    matches!(raw.map(str::trim), Some("1") | Some("true"))
}

fn apply_evictions(
    plan: &ContextPlan,
    tool_obs: &[ToolObsMeta],
    obs_count: usize,
    msgs: &mut [Msg],
    evicted_idx: &mut HashSet<usize>,
) {
    for (FragmentId(id), _reason) in &plan.evicted {
        let Some(rank_str) = id.strip_prefix("obs") else {
            continue;
        };
        let Ok(age_rank) = rank_str.parse::<usize>() else {
            continue;
        };
        if age_rank >= obs_count {
            continue;
        }
        let i = obs_count - 1 - age_rank;
        let Some(meta) = tool_obs.get(i) else {
            continue;
        };
        if !evicted_idx.insert(meta.msg_idx) {
            continue; // already stubbed in an earlier round
        }
        if let Some(Msg::Tool { content, .. }) = msgs.get_mut(meta.msg_idx) {
            *content = format!("[evicted: {} output, {} bytes]", meta.tool_name, meta.len);
        }
    }
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;
    use crate::config::{Config, McpServerConfig};
    use auto_events::event::ConfigVersionId;
    use auto_session::SessionStore;
    use auto_tool::Block;

    #[test]
    fn read_and_list_stats_carry_honest_size() {
        // read_file / list_files / grep publish the real output size + line count.
        let s = size_stats("alpha\nbeta\ngamma\n");
        assert_eq!(s["bytes"], json!(17));
        assert_eq!(s["lines"], json!(3));
        // Empty output is an honest zero, not omitted-by-panic.
        let e = size_stats("");
        assert_eq!(e["bytes"], json!(0));
        assert_eq!(e["lines"], json!(0));
    }

    #[test]
    fn command_stats_carry_bytes_and_exit_code() {
        // run_command / bash: output size + the exit code parsed from the `exit {N}` summary.
        let ok = command_stats("exit 0", "hello\n");
        assert_eq!(ok["bytes"], json!(6));
        assert_eq!(ok["exit_code"], json!(0));
        let fail = command_stats("exit 2", "boom");
        assert_eq!(fail["exit_code"], json!(2));
        // A staged command has no honest exit code — the field is omitted, never faked.
        let staged = command_stats("command staged for review", "");
        assert!(staged.get("exit_code").is_none());
        assert_eq!(staged["bytes"], json!(0));
    }

    #[test]
    fn command_stats_never_fake_tokens() {
        // Tokenizer usage is model-side and not knowable per tool — no `tokens` field, ever.
        let v = command_stats("exit 0", "out");
        assert!(v.get("tokens").is_none());
        assert!(size_stats("x").get("tokens").is_none());
    }

    #[test]
    fn verified_from_signal() {
        // No edits ⇒ nothing to verify, regardless of whether a command happened to run.
        assert_eq!(verified_from(0, false), None);
        assert_eq!(verified_from(0, true), None);
        // Edits + a successful command ⇒ honest "verified".
        assert_eq!(verified_from(3, true), Some(true));
        // Edits but no successful command (none ran, or all failed/staged) ⇒ honest "unverified"
        // — this is the FM-5 case: `finished=true` with edits and zero passing verification.
        assert_eq!(verified_from(1, false), Some(false));
    }

    #[test]
    fn verify_signal_requires_a_configured_command_only_when_verify_is_set() {
        // No `verify` configured ⇒ old, permissive behavior: any successful command counts.
        assert!(verify_signal(true, false, false));
        assert!(!verify_signal(false, false, false));
        // `verify` configured ⇒ a generic successful command (e.g. `ls`) no longer suffices —
        // only a match against one of the configured commands counts.
        assert!(!verify_signal(true, false, true));
        assert!(verify_signal(true, true, true));
        assert!(verify_signal(false, true, true));
    }

    #[test]
    fn command_text_reconstructs_bash_and_run_command() {
        assert_eq!(
            command_text("bash", &json!({ "command": "cargo test --workspace" })),
            Some("cargo test --workspace".to_string())
        );
        assert_eq!(
            command_text(
                "run_command",
                &json!({ "program": "cargo", "args": ["test", "--workspace"] })
            ),
            Some("cargo test --workspace".to_string())
        );
        // A malformed `args` degrades to just the program name rather than failing outright —
        // this text is only ever used for a prefix match, never replayed.
        assert_eq!(
            command_text(
                "run_command",
                &json!({ "program": "cargo", "args": "test" })
            ),
            Some("cargo".to_string())
        );
        assert_eq!(command_text("read_file", &json!({ "path": "a.rs" })), None);
    }

    #[test]
    fn command_matches_verify_is_a_trimmed_prefix_match() {
        let verify = vec!["cargo test".to_string()];
        assert!(command_matches_verify("cargo test", &verify));
        assert!(command_matches_verify("cargo test --workspace", &verify));
        assert!(command_matches_verify("  cargo test  ", &verify));
        // An incidental unrelated successful command (the failure this feature closes) does not
        // satisfy a configured verify command.
        assert!(!command_matches_verify("ls", &verify));
        assert!(!command_matches_verify("cargo build", &verify));
    }

    fn mock_mcp_config(required: bool, tool_timeout_sec: u64) -> Config {
        let command = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let mut config = Config::default();
        config.mcp_servers.insert(
            "mock_mcp".into(),
            McpServerConfig {
                command,
                args: vec![
                    "--exact".into(),
                    "mcp_client::tests::mock_stdio_server_process".into(),
                    "--ignored".into(),
                    "--nocapture".into(),
                ],
                cwd: None,
                enabled: true,
                required,
                startup_timeout_sec: 5,
                tool_timeout_sec,
                server_enforced_approval: false,
            },
        );
        config
    }

    fn test_agent(cfg: &Config, workspace: &std::path::Path) -> Agent {
        let gateway = Gateway::new("http://127.0.0.1:9", "x");
        let store = crate::open_store(workspace).unwrap();
        let session = crate::new_session_cfg(&store, cfg).unwrap();
        Agent::build(
            Profile::Autocode,
            "coding",
            workspace,
            gateway,
            session,
            cfg.policy(workspace),
            crate::sandbox(),
            1,
        )
    }

    #[tokio::test]
    async fn autocode_loads_mcp_tools_once_without_duplication() {
        let workspace = tempfile::tempdir().unwrap();
        let cfg = mock_mcp_config(true, 2);
        let mut agent = test_agent(&cfg, workspace.path());
        let mut specs: Vec<_> = agent.specs.iter().map(|s| s.name.clone()).collect();
        let before = specs.len();
        let tctx = corr_ctx(new_ulid(), new_ulid());

        agent
            .load_mcp_tools(&cfg, &tctx)
            .await
            .expect("mock MCP should load");
        let after_first = agent.specs.len();
        assert!(
            after_first > before,
            "mcp tools should extend advertised specs"
        );
        assert!(
            agent
                .specs
                .iter()
                .any(|s| s.name.starts_with("mcp__mock_mcp__")),
            "advertised specs should include MCP names"
        );

        specs = agent.specs.iter().map(|s| s.name.clone()).collect();
        let len_before_repeat = specs.len();
        agent
            .load_mcp_tools(&cfg, &tctx)
            .await
            .expect("MCP load should be idempotent");
        assert_eq!(len_before_repeat, agent.specs.len());
    }

    #[tokio::test]
    async fn autocode_required_mcp_failure_is_reported_as_error() {
        let workspace = tempfile::tempdir().unwrap();
        let mut cfg = mock_mcp_config(true, 2);
        cfg.mcp_servers.get_mut("mock_mcp").unwrap().command = workspace
            .path()
            .join("definitely-missing-mcp-server.exe")
            .to_string_lossy()
            .into_owned();

        let command = cfg.mcp_servers.get("mock_mcp").unwrap().command.clone();
        let config_toml = format!(
            "[mcp_servers.mock_mcp]\ncommand = '{}'\nargs = [\"--exact\", \"mcp_client::tests::mock_stdio_server_process\", \"--ignored\", \"--nocapture\"]\nenabled = true\nrequired = true\nstartup_timeout_sec = 5\ntool_timeout_sec = 2\n",
            command
        );
        std::fs::write(workspace.path().join(".autocode.toml"), config_toml).unwrap();

        let mut agent = test_agent(&cfg, workspace.path());
        let report = agent.run_once("no-op", new_ulid()).await;
        assert!(
            report.error.is_some(),
            "required MCP startup failure should stop the run"
        );
        assert!(
            report
                .error
                .as_ref()
                .unwrap()
                .contains("required MCP server"),
            "{}",
            report.error.unwrap_or_default()
        );
        assert!(
            report.chain_ok,
            "failed startup must still finalize a valid event chain"
        );
        let events = agent.session.read_all().unwrap();
        assert!(matches!(
            events.last().map(|event| &event.kind),
            Some(Event::TurnCompleted {
                finish: FinishReason::Error
            })
        ));
    }

    #[tokio::test]
    async fn autocode_optional_mcp_failure_is_a_warning_only() {
        let workspace = tempfile::tempdir().unwrap();
        let mut cfg = mock_mcp_config(false, 2);
        cfg.mcp_servers.get_mut("mock_mcp").unwrap().command = workspace
            .path()
            .join("definitely-missing-mcp-server.exe")
            .to_string_lossy()
            .into_owned();
        let mut agent = test_agent(&cfg, workspace.path());
        let tctx = corr_ctx(new_ulid(), new_ulid());
        let before = agent.tools.len();
        agent
            .load_mcp_tools(&cfg, &tctx)
            .await
            .expect("optional MCP should not fail load");
        assert_eq!(
            before,
            agent.tools.len(),
            "optional MCP failure should not add tools"
        );
        assert!(
            !agent.mcp_loaded,
            "an unavailable optional server should be retried"
        );
    }

    #[tokio::test]
    async fn optional_mcp_retry_replaces_prior_tools_without_duplicates() {
        let workspace = tempfile::tempdir().unwrap();
        let mut cfg = mock_mcp_config(false, 2);
        cfg.mcp_servers.insert(
            "missing_optional".into(),
            McpServerConfig {
                command: workspace
                    .path()
                    .join("definitely-missing-mcp-server.exe")
                    .to_string_lossy()
                    .into_owned(),
                args: vec![],
                cwd: None,
                enabled: true,
                required: false,
                startup_timeout_sec: 1,
                tool_timeout_sec: 1,
                server_enforced_approval: false,
            },
        );
        let mut agent = test_agent(&cfg, workspace.path());
        let tctx = corr_ctx(new_ulid(), new_ulid());
        agent.load_mcp_tools(&cfg, &tctx).await.unwrap();
        let first: Vec<_> = agent
            .specs
            .iter()
            .filter(|spec| spec.name.starts_with("mcp__mock_mcp__"))
            .map(|spec| spec.name.clone())
            .collect();
        assert!(!first.is_empty());
        assert!(!agent.mcp_loaded);

        agent.load_mcp_tools(&cfg, &tctx).await.unwrap();
        let second: Vec<_> = agent
            .specs
            .iter()
            .filter(|spec| spec.name.starts_with("mcp__mock_mcp__"))
            .map(|spec| spec.name.clone())
            .collect();
        assert_eq!(
            second, first,
            "retry must replace rather than duplicate MCP tools"
        );
    }

    #[test]
    fn max_tokens_override_defaults_and_ignores_invalid() {
        assert_eq!(max_tokens_override(None), 2048);
        assert_eq!(max_tokens_override(Some("not-a-number")), 2048);
        assert_eq!(max_tokens_override(Some("0")), 2048); // zero is not a usable budget
        assert_eq!(max_tokens_override(Some("4096")), 4096);
    }

    #[test]
    fn render_plan_pin_formats_steps_and_caps_length() {
        let plan = json!({
            "revision": 3,
            "steps": [
                { "label": "read the file", "state": "done" },
                { "label": "apply the fix", "state": "doing" },
                { "label": "run the tests", "state": "todo" },
            ]
        });
        let rendered = render_plan_pin(&plan).unwrap();
        assert!(rendered.contains("Current plan (rev 3):"), "{rendered}");
        assert!(rendered.contains("- [done] read the file"), "{rendered}");
        assert!(rendered.contains("- [doing] apply the fix"), "{rendered}");
        assert!(rendered.contains("- [todo] run the tests"), "{rendered}");
        // A malformed snapshot (missing the expected shape) renders nothing rather than garbage.
        assert!(render_plan_pin(&json!({ "revision": 1 })).is_none());
    }

    #[test]
    fn render_plan_pin_caps_long_plans() {
        let steps: Vec<Value> = (0..200)
            .map(|i| json!({ "label": format!("step number {i} with some padding text"), "state": "todo" }))
            .collect();
        let plan = json!({ "revision": 1, "steps": steps });
        let rendered = render_plan_pin(&plan).unwrap();
        assert!(
            rendered.len() <= PLAN_PIN_CHAR_CAP + 64,
            "{}",
            rendered.len()
        );
        assert!(rendered.contains("truncated"), "{rendered}");
    }

    #[test]
    fn finish_gate_forces_apply_then_verify_then_allows_finish() {
        // No applied edit ⇒ nudge to apply, up to MAX_APPLY_NUDGES, then honor the finish.
        assert_eq!(finish_gate(0, false, 0, false), FinishGate::NudgeApply);
        assert_eq!(finish_gate(0, false, 1, false), FinishGate::NudgeApply);
        assert_eq!(
            finish_gate(0, false, MAX_APPLY_NUDGES, false),
            FinishGate::Finish
        );
        // Edit applied but nothing verified ⇒ nudge to verify once.
        assert_eq!(finish_gate(1, false, 0, false), FinishGate::NudgeVerify);
        // …but only once — after the verify nudge, allow the finish (honest: verified stays false).
        assert_eq!(finish_gate(1, false, 0, true), FinishGate::Finish);
        // Edit applied AND a command succeeded ⇒ honestly verified, finish immediately.
        assert_eq!(finish_gate(3, true, 0, false), FinishGate::Finish);
    }

    #[test]
    fn task_mode_only_requires_edits_for_explicit_mutation_tasks() {
        assert_eq!(
            turn_finish_gate(false, true, 0, false, 0, false),
            FinishGate::NudgeApply
        );
        assert_eq!(
            turn_finish_gate(false, false, 0, false, 0, false),
            FinishGate::Finish
        );
        assert_eq!(
            turn_finish_gate(true, true, 0, false, 0, false),
            FinishGate::Finish
        );
    }

    #[test]
    fn edit_intent_is_positive_and_does_not_turn_research_into_a_write_task() {
        assert!(task_requests_edit("fix the failing test in src/lib.rs"));
        assert!(task_requests_edit("implement a cache and update its tests"));
        for task in [
            "repair the parser",
            "correct the failing assertion",
            "make the build stable",
            "upgrade serde",
            "bump the package version",
            "stage the necessary changes",
            "restore the removed behavior",
            "rework this module",
            "resolve the regression",
        ] {
            assert!(task_requests_edit(task), "missed mutation intent: {task}");
        }
        assert!(!task_requests_edit(
            "search Google for playwright login and report the first result"
        ));
        assert!(!task_requests_edit(
            "inspect the repository and explain the current behavior"
        ));
    }

    #[test]
    fn cap_content_truncates_on_char_boundary_with_note() {
        // Under the cap: returned verbatim.
        assert_eq!(cap_content("hello", 16), "hello");
        // Over the cap: truncated, with an honest byte-count note.
        let long = "x".repeat(100);
        let capped = cap_content(&long, 10);
        assert!(capped.starts_with(&"x".repeat(10)));
        assert!(capped.contains("truncated 90 of 100 bytes"), "{capped}");
        // Multi-byte safety: never split a char.
        let s = "é".repeat(50); // 2 bytes each
        let capped = cap_content(&s, 5);
        assert!(capped.starts_with("éé"));
    }

    #[test]
    fn outcome_content_sums_text_and_command_blocks() {
        let o = ToolOutcome {
            summary: "s".into(),
            blocks: vec![
                Block::Text("line one".into()),
                Block::CommandResult {
                    exit: 0,
                    stdout: "out".into(),
                    stderr: "err".into(),
                },
                Block::Listing(vec!["a".into(), "b".into()]),
            ],
            is_error: false,
        };
        // "line one" \n "out" \n "err" \n "a\nb" — all honest body content contributes to size.
        let body = outcome_content(&o);
        assert!(body.contains("line one") && body.contains("out") && body.contains("err"));
        assert!(size_stats(&body)["bytes"].as_u64().unwrap() > 0);
    }

    #[test]
    fn task_file_fanout_counts_distinct_code_shaped_tokens() {
        // Bare prose has no file mentions.
        assert_eq!(
            task_file_fanout("fix the bug where retries swallow the exception"),
            0
        );
        // A single-file bugfix names one file — below the ceiling threshold.
        assert_eq!(
            task_file_fanout("fix the off-by-one in src/pagination.rs"),
            1
        );
        // Repeats of the same file are not double-counted.
        assert_eq!(
            task_file_fanout("src/lib.rs imports from src/lib.rs incorrectly"),
            1
        );
        // Three or more distinct files named ⇒ the fan-out signal (matches the analysis's
        // "≥3 files ⇒ model-ceiling" footprint bucket).
        assert_eq!(
            task_file_fanout("rename the symbol across a.rs, b.py and pkg/c.go"),
            3
        );
    }

    #[test]
    fn task_file_fanout_splits_on_commas_and_semicolons_too() {
        // Regression: a comma/semicolon-joined list must not collapse into a single token —
        // "a.rs,b.rs,c.rs" is three files, not one bare whitespace-token.
        assert_eq!(task_file_fanout("touch a.rs,b.rs,c.rs please"), 3);
        assert_eq!(task_file_fanout("edit a.rs;b.rs;c.rs in order"), 3);
    }

    #[test]
    fn task_file_fanout_requires_a_file_shape_not_just_a_slash() {
        // Regression: ordinary slash-joined prose ("client/server", "input/output") must not
        // count as a file mention — only a recognized extension, or a path whose last segment
        // itself has a dotted suffix, looks like a real file.
        assert_eq!(
            task_file_fanout("split the client/server input/output boundary cleanly"),
            0
        );
        // A path with an extension outside the curated list still counts (e.g. docs).
        assert_eq!(task_file_fanout("update docs/readme.md please"), 1);
        // A real code path is unaffected by the tightened rule.
        assert_eq!(task_file_fanout("fix src/pagination.rs"), 1);
    }

    #[test]
    fn task_category_hint_matches_wiped_out_categories_only() {
        // The categories the analysis found wiped out (§A: refactor 0/11, migration 1/10,
        // long-horizon 0/9) hit; an ordinary single-file ask does not.
        assert!(task_category_hint(
            "Refactor the payment module to use the new client"
        ));
        assert!(task_category_hint(
            "Migrate the queue from threads to futures"
        ));
        assert!(task_category_hint(
            "This is a long-horizon task: build a template engine"
        ));
        assert!(!task_category_hint(
            "fix the retry loop so it re-raises on exhaustion"
        ));
    }

    #[test]
    fn task_category_hint_word_boundary_excludes_embedded_stems() {
        // Regression: "migrat" is a deliberate stem for migrate/migration, but it must not fire
        // just because it appears embedded in an unrelated word like "immigration".
        assert!(!task_category_hint("update the immigration policy config"));
        // The intended suffixes of the same stem still match.
        assert!(task_category_hint("this needs migrating to the new queue"));
        // Known, deliberately unhandled gap: no negation handling (documented on
        // `word_leading_boundary_contains`) — "do not refactor" still routes.
        assert!(task_category_hint("do not refactor this module"));
    }

    #[test]
    fn ceiling_trigger_fires_on_fanout_or_category_not_on_ordinary_asks() {
        // Fix 4: "solution touches many files / task category" — either half alone is enough.
        assert!(ceiling_trigger(
            "touch a.rs, b.rs and c.rs to fix the shared helper"
        ));
        assert!(ceiling_trigger("refactor the auth flow"));
        // A plain single-file diagnostic ask — the shape native already wins on — never triggers.
        assert!(!ceiling_trigger(
            "the export pagination check uses >= where it should use >, fix src/export.rs"
        ));
    }

    #[test]
    fn context_evict_is_opt_in() {
        // Default OFF: B5's blanket eviction measured −3 weekly; mutation requires opting in.
        assert!(!context_evict_enabled(None));
        assert!(!context_evict_enabled(Some("")));
        assert!(!context_evict_enabled(Some("0")));
        assert!(context_evict_enabled(Some("1")));
        assert!(context_evict_enabled(Some("true")));
    }

    #[test]
    fn should_fallback_from_route_fires_once_only_when_routed_model_failed() {
        // Routed model just failed, differs from base, no prior fallback ⇒ fall back.
        assert!(should_fallback_from_route(
            "bench_large",
            "bench_large",
            "coding",
            false
        ));
        // Already fell back once this run ⇒ never a second time (no infinite retry loop).
        assert!(!should_fallback_from_route(
            "coding",
            "bench_large",
            "coding",
            true
        ));
        // The failing model isn't the routed one (e.g. base model itself failed) ⇒ hard error,
        // no fallback to attempt.
        assert!(!should_fallback_from_route(
            "coding",
            "bench_large",
            "coding",
            false
        ));
        // A no-op route (base already equals the route target) has nothing to fall back to.
        assert!(!should_fallback_from_route(
            "bench_large",
            "bench_large",
            "bench_large",
            false
        ));
    }

    /// A throwaway file-backed session for context-plan tests (B5) — no network, mirrors the
    /// fixture pattern already used by `hooks.rs`/`sessions.rs` tests.
    fn test_session() -> Session {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path()).unwrap();
        store.create(None, ConfigVersionId(Hash::ZERO)).unwrap()
    }

    /// The real per-message byte cost this run's request would spend — mirrors what the
    /// gateway actually serializes, so a shrinking sum here means the request itself shrank.
    fn msgs_len(msgs: &[Msg]) -> usize {
        msgs.iter()
            .map(|m| match m {
                Msg::System(s) | Msg::User(s) => s.len(),
                Msg::Assistant { text, .. } => text.len(),
                Msg::Tool { content, .. } => content.len(),
            })
            .sum()
    }

    /// (a) B5 ACCEPTANCE: a long synthetic session's assembled request size plateaus instead of
    /// growing linearly. A tiny Assembler budget forces eviction quickly; once the budget is
    /// saturated, each additional round's stub (a short fixed-format line) should cost about the
    /// same as the round it evicts, so total size stops climbing — unlike the pre-B5 behavior
    /// where `msgs` grew by one full tool observation every round forever.
    #[test]
    fn eviction_plateaus_a_long_synthetic_session() {
        let session = test_session();
        let mut assembler = Assembler::new(200); // tiny — a couple of observations exhaust it
        let turn_id = new_ulid();
        let mut msgs: Vec<Msg> = vec![Msg::System("sys".into()), Msg::User("task".into())];
        let mut observations: Vec<String> = Vec::new();
        let mut tool_obs: Vec<ToolObsMeta> = Vec::new();
        let mut evicted_idx: HashSet<usize> = HashSet::new();
        let mut totals = Vec::new();

        for round in 0..60 {
            let fed = "y".repeat(300); // one simulated tool observation per round
            tool_obs.push(ToolObsMeta {
                msg_idx: msgs.len(),
                tool_name: "read_file".into(),
                len: fed.len(),
            });
            observations.push(fed.clone());
            msgs.push(Msg::Tool {
                call_id: format!("c{round}"),
                content: fed,
            });

            let plan = context::plan_and_emit(
                &session,
                &mut assembler,
                turn_id,
                "sys",
                None,
                "",
                "task",
                &observations,
            );
            apply_evictions(
                &plan,
                &tool_obs,
                observations.len(),
                &mut msgs,
                &mut evicted_idx,
            );
            totals.push(msgs_len(&msgs));
        }

        // Without eviction this would be strictly, unboundedly increasing (300 bytes/round ⇒
        // ~18000 bytes by round 60). With eviction applied, growth tapers off hard: the last
        // 10 rounds add far less than the first 10 did.
        let early_growth = totals[9] - totals[0];
        let late_growth = totals[59] - totals[49];
        assert!(
            late_growth < early_growth,
            "growth should taper off once the budget saturates: early={early_growth} late={late_growth}"
        );
        // And the plateaued total must stay a small, bounded multiple of one round's raw
        // observation size — nowhere near the unbounded 60 * 300 = 18000 bytes it would reach
        // without B5.
        assert!(
            totals[59] < 3000,
            "expected a plateau well under naive linear growth, got {}",
            totals[59]
        );
    }

    /// (b) B5 REQUIREMENT: system prompt, task, memory, and repo-map are pinned and must never
    /// appear among the Assembler's evicted fragments, however tight the budget — only tool
    /// observations are ever eviction candidates.
    #[test]
    fn pinned_fragments_survive_eviction() {
        let session = test_session();
        let mut assembler = Assembler::new(1); // budget of ~1 token — maximal pressure
        let turn_id = new_ulid();
        let observations: Vec<String> = (0..20)
            .map(|i| format!("tool result #{i}").repeat(20))
            .collect();

        let plan = context::plan_and_emit(
            &session,
            &mut assembler,
            turn_id,
            "the system prompt",
            Some("AGENTS.md memory content"),
            "# Repository map\nsrc/main.rs",
            "do the task",
            &observations,
        );

        let evicted_ids: Vec<&str> = plan
            .evicted
            .iter()
            .map(|(FragmentId(id), _)| id.as_str())
            .collect();
        for pinned_id in ["system", "task", "repo_map", "memory:AGENTS.md"] {
            assert!(
                !evicted_ids.contains(&pinned_id),
                "{pinned_id} must never be evicted, got evicted={evicted_ids:?}"
            );
            assert!(
                plan.loaded.iter().any(|FragmentId(id)| id == pinned_id),
                "{pinned_id} must still be loaded"
            );
        }
        // Under this much pressure at least some tool observations must have been evicted —
        // otherwise the test would not actually be exercising the eviction path.
        assert!(
            !plan.evicted.is_empty(),
            "expected some observations to be evicted"
        );
    }

    /// (c) B5 REQUIREMENT: an evicted observation leaves an honest stub in place — the model can
    /// still see the call happened (tool name + original byte count), never silent, never
    /// fabricated content.
    #[test]
    fn evicted_tool_result_becomes_an_honest_stub() {
        let mut msgs = vec![
            Msg::System("sys".into()),
            Msg::User("task".into()),
            Msg::Tool {
                call_id: "c0".into(),
                content: "z".repeat(500),
            },
        ];
        let tool_obs = vec![ToolObsMeta {
            msg_idx: 2,
            tool_name: "grep".into(),
            len: 500,
        }];
        let plan = ContextPlan {
            loaded: vec![],
            pinned: vec![],
            summarized: vec![],
            evicted: vec![(
                FragmentId("obs000000".into()),
                auto_events::event::EvictReason::Budget,
            )],
            tokens_by_class: Default::default(),
            headroom: 0,
            cache_hit_estimate: 0.0,
            meter_quality: Default::default(),
            summary_provenance: vec![],
            projection_revision: 0,
            limits: Default::default(),
            stable_prefix: Default::default(),
            volatile_suffix: Default::default(),
            cache_stable_prefix_tokens: Default::default(),
            spilled: Default::default(),
            tools_selected: Default::default(),
            tools_omitted: Default::default(),
            output_reserve: Default::default(),
            request_estimate: Default::default(),
            compaction: Default::default(),
            provider_fragments: Default::default(),
        };
        let mut evicted_idx: HashSet<usize> = HashSet::new();

        apply_evictions(&plan, &tool_obs, 1, &mut msgs, &mut evicted_idx);

        match &msgs[2] {
            Msg::Tool { content, .. } => {
                assert_eq!(content, "[evicted: grep output, 500 bytes]");
            }
            other => panic!("expected a Tool message, got {other:?}"),
        }
        assert!(evicted_idx.contains(&2));

        // Idempotent: applying the same plan again must not corrupt the already-honest stub
        // (e.g. by re-wrapping it as "[evicted: grep output, 40 bytes]" of the stub itself).
        apply_evictions(&plan, &tool_obs, 1, &mut msgs, &mut evicted_idx);
        match &msgs[2] {
            Msg::Tool { content, .. } => assert_eq!(content, "[evicted: grep output, 500 bytes]"),
            other => panic!("expected a Tool message, got {other:?}"),
        }
    }
}

/// Explicit per-tool-call disposition record — the substrate for self-healing tool calls.
///
/// Small self-hosted models fail tool calling in ways that all collapse into the same opaque
/// downstream error unless they are distinguished AT THE POINT OF DISPATCH: a hallucinated tool
/// name, several calls fused into one name, argument JSON that does not parse, arguments that
/// parse but violate the schema, and a tool that ran and reported failure are five different
/// repairs. Each is logged here with the RAW arguments string, so a repair strategy can be
/// designed against real traffic and, later, verified against it.
///
/// `disposition` is one of: `dispatched`, `unknown_tool`, `args_parse_error`,
/// `concatenated_split_hint`, `concatenated_embedded_hint`, `tool_error`, `tool_reported_error`.
fn log_toolcall(tc: &GwToolCall, disposition: &str, extra: Value) {
    crate::debuglog::record(
        "toolcall",
        disposition,
        &json!({
            "name": tc.name,
            "call_id": tc.id,
            "arguments_raw": tc.arguments,
            "detail": extra,
        }),
    );
}

/// Tool output can be a whole file; keep the log record bounded (the full text is already in the
/// event stream when AUTOCODE_EVENT_CONTENT is on).
fn truncate_for_log(s: &str) -> String {
    const MAX: usize = 2000;
    if s.len() <= MAX {
        return s.to_string();
    }
    let mut cut = MAX;
    while cut > 0 && !s.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}… [{} bytes total]", &s[..cut], s.len())
}
