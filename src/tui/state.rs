//! Pure UI state + reducer for the interactive terminal (bare `autocode`).
//!
//! The TUI is a *projection of the kernel event chain*: every line it shows is folded from a
//! real `EventEnvelope` the agent appended, never from a parallel narration the UI invented.
//! That is what keeps the screen honest — if the chain did not record it, the UI cannot show
//! it. Tool lines carry the plaintext target and the classify band straight off
//! `EffectClassified`, so what you read is the decision the kernel actually made.
//!
//! Everything here is pure and synchronous so it can be unit-tested without a terminal.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use auto_events::EventEnvelope;
use auto_events::event::{Band, ChunkDelta, EffectTarget, Event, ToolCallId};
use serde_json::Value;

/// What the harness is doing right now — drives the status line and the spinner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    /// No turn in flight; the composer is live.
    #[default]
    Idle,
    /// A model request is out but no text has come back yet.
    Thinking,
    /// Tokens are arriving.
    Streaming,
    /// A tool call is executing.
    Tool,
}

impl Stage {
    pub fn label(self) -> &'static str {
        match self {
            Stage::Idle => "ready",
            Stage::Thinking => "thinking",
            Stage::Streaming => "responding",
            Stage::Tool => "running tool",
        }
    }

    /// Whether a turn is in flight.
    pub fn busy(self) -> bool {
        !matches!(self, Stage::Idle)
    }
}

/// Outcome of a tool call, as recorded by `ToolResult`. `Running` means no result yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolStatus {
    Running,
    Ok,
    Failed,
}

/// One rendered transcript item.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    /// A prompt the user submitted.
    User(String),
    /// Assistant prose for one round.
    Assistant(String),
    /// A tool call, enriched as its classify/result events arrive.
    Tool {
        name: String,
        /// Plaintext target from `EffectClassified` (workspace-relative path, host, …). Empty
        /// until that event arrives — never guessed from the digest.
        target: String,
        /// Classify verdict: `direct` / `staged` / `denied (…)`. Empty until classified.
        band: String,
        /// Honest stats from the agent's side-map (`+12 -3`, `exit 1`, `1.2 kB`). Empty when
        /// the agent recorded none — absent, never fabricated.
        stats: String,
        status: ToolStatus,
    },
    /// Harness-level note (model switch, cancellation, retry classification).
    Notice(String),
    /// An error, from an `Error` event or a failed run.
    Error(String),
}

/// One keyboard-selectable composer command. Keeping this in pure UI state lets the palette be
/// rendered and snapshot-tested without a terminal or gateway.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandSuggestion {
    pub command: String,
    pub description: String,
}

/// The whole screen, as a value.
#[derive(Clone, Debug, Default)]
pub struct AppState {
    pub entries: Vec<Entry>,
    /// Assistant text accumulating from `ModelChunk`s for the round in flight.
    pub streaming: String,
    /// Reasoning-channel text for the round in flight (shown dimmed, then discarded — it is
    /// not part of the answer).
    pub reasoning: String,
    pub stage: Stage,
    /// Composer draft. May contain newlines (Alt+Enter / Ctrl-J insert one).
    pub composer: String,
    /// Slash-command matches for the current draft. Empty hides the palette.
    pub suggestions: Vec<CommandSuggestion>,
    pub suggestion: usize,
    /// Lines scrolled back from the tail. 0 == following the newest output.
    pub scroll: u16,
    pub help: bool,
    pub model: String,
    pub workspace: PathBuf,
    /// The gateway this session talks to, as `host:port`, shown dim in the header. Empty renders
    /// nothing — a wrong gateway is invisible from a model name alone, and pointing at the wrong
    /// one is a real failure mode (`HARNESS_BEHAVIOR.md` A6: a session silently talking to a dead
    /// `localhost:4000`). Set by the event loop at startup; not folded from any event.
    pub gateway: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// Model requests issued in the turn in flight (one per Plan-Execute-Verify round).
    pub rounds: u32,
    /// Wall time of the turn in flight, ms. Maintained by the event loop's ticker.
    pub elapsed_ms: u64,
    /// Spinner frame, advanced by the event loop's ticker.
    pub tick: usize,
    /// call_id → index into `entries`, so a later `EffectClassified` / `ToolResult` lands on
    /// the tool line it belongs to rather than on the most recent one.
    calls: HashMap<ToolCallId, usize>,
}

impl AppState {
    pub fn new(model: impl Into<String>, workspace: impl Into<PathBuf>) -> Self {
        Self {
            model: model.into(),
            workspace: workspace.into(),
            ..Default::default()
        }
    }

    /// Move the in-flight assistant text into the transcript. Called whenever a round ends — a
    /// `ModelResponse`, a tool call interleaving, or the turn finishing.
    pub fn flush(&mut self) {
        self.reasoning.clear();
        let text = std::mem::take(&mut self.streaming);
        let text = text.trim();
        if !text.is_empty() {
            self.entries.push(Entry::Assistant(text.to_string()));
        }
    }

    /// Whether any assistant prose was recorded at or after `from`. The event loop uses this to
    /// decide if the report's `final_text` still needs showing (it does only when streaming was
    /// unavailable), so the same answer is never printed twice.
    pub fn has_assistant_since(&self, from: usize) -> bool {
        self.entries[from.min(self.entries.len())..]
            .iter()
            .any(|e| matches!(e, Entry::Assistant(_)))
    }

    /// Attach the agent's honest per-tool stats to an already-recorded tool line.
    ///
    /// Only fields the agent actually measured are rendered; an absent field prints nothing.
    /// The kernel's `ToolResult` carries a digest, not a payload, so these numbers come from
    /// the agent's side-map — the same source the IDE renders from.
    pub fn annotate_tool(&mut self, call_id: ToolCallId, stats: &Value) {
        let Some(&idx) = self.calls.get(&call_id) else {
            return;
        };
        let Some(Entry::Tool { stats: slot, .. }) = self.entries.get_mut(idx) else {
            return;
        };
        let mut parts: Vec<String> = Vec::new();
        if let (Some(ins), Some(del)) = (
            stats.get("insertions").and_then(Value::as_u64),
            stats.get("deletions").and_then(Value::as_u64),
        ) {
            parts.push(format!("+{ins} -{del}"));
        }
        if let Some(code) = stats.get("exit_code").and_then(Value::as_i64) {
            parts.push(format!("exit {code}"));
        }
        if let Some(lines) = stats.get("lines").and_then(Value::as_u64) {
            parts.push(format!("{lines} lines"));
        } else if let Some(bytes) = stats.get("bytes").and_then(Value::as_u64) {
            parts.push(human_bytes(bytes));
        }
        *slot = parts.join(" · ");
    }

    /// Scroll back toward older output.
    pub fn scroll_up(&mut self, n: u16) {
        self.scroll = self.scroll.saturating_add(n);
    }

    /// Scroll toward the tail; reaching 0 resumes following live output.
    pub fn scroll_down(&mut self, n: u16) {
        self.scroll = self.scroll.saturating_sub(n);
    }
}

/// Fold one kernel event into the UI. Pure: no I/O and no clock.
pub fn fold(state: &mut AppState, env: &EventEnvelope) {
    match &env.kind {
        Event::ModelRequest { .. } => {
            state.rounds = state.rounds.saturating_add(1);
            if state.stage != Stage::Tool {
                state.stage = Stage::Thinking;
            }
        }
        Event::ModelChunk { delta, .. } => match delta {
            ChunkDelta::Text { text } => {
                state.streaming.push_str(text);
                state.stage = Stage::Streaming;
            }
            ChunkDelta::Reasoning { text } => {
                state.reasoning.push_str(text);
                if state.stage != Stage::Streaming {
                    state.stage = Stage::Thinking;
                }
            }
            // Tool-call and usage deltas are rendered from their terminal events
            // (`ToolCall` / `ModelResponse`), which carry assembled, non-partial values.
            _ => {}
        },
        Event::ModelResponse { usage, .. } => {
            state.input_tokens += u64::from(usage.input_tokens);
            state.output_tokens += u64::from(usage.output_tokens);
            state.flush();
            state.stage = Stage::Thinking;
        }
        Event::ToolCall { call_id, tool, .. } => {
            // Close out prose the model emitted before reaching for the tool, so the transcript
            // reads in the order things actually happened.
            state.flush();
            state.calls.insert(*call_id, state.entries.len());
            state.entries.push(Entry::Tool {
                name: tool.0.clone(),
                target: String::new(),
                band: String::new(),
                stats: String::new(),
                status: ToolStatus::Running,
            });
            state.stage = Stage::Tool;
        }
        Event::EffectClassified {
            tool_call_id,
            request,
            band,
            ..
        } => {
            let label = target_label(&request.target, &state.workspace);
            let verdict = band_label(band);
            if let Some(&idx) = state.calls.get(tool_call_id)
                && let Some(Entry::Tool {
                    target, band: slot, ..
                }) = state.entries.get_mut(idx)
            {
                *target = label;
                *slot = verdict;
            }
        }
        Event::ToolResult { call_id, outcome } => {
            if let Some(&idx) = state.calls.get(call_id)
                && let Some(Entry::Tool { status, .. }) = state.entries.get_mut(idx)
            {
                *status = if outcome.is_error {
                    ToolStatus::Failed
                } else {
                    ToolStatus::Ok
                };
            }
            state.stage = Stage::Thinking;
        }
        Event::RoutingDecision { chose, .. } => {
            if chose.0 != state.model {
                state
                    .entries
                    .push(Entry::Notice(format!("model → {}", chose.0)));
                state.model = chose.0.clone();
            }
        }
        Event::RetryClassified { class, detail } => {
            let detail = detail.trim();
            let suffix = if detail.is_empty() {
                String::new()
            } else {
                format!(": {detail}")
            };
            state
                .entries
                .push(Entry::Notice(format!("retry ({class:?}){suffix}")));
        }
        Event::Error { code, message, .. } => {
            state.flush();
            state
                .entries
                .push(Entry::Error(format!("{code}: {message}")));
        }
        Event::TurnCompleted { .. } => {
            state.flush();
            state.stage = Stage::Idle;
        }
        // tolerate additive upstream variants
        _ => {}
    }
}

/// Render an effect target for a tool line. Paths are shown workspace-relative — the absolute
/// prefix is noise the user already knows, and it crowds out the part identifying the file.
fn target_label(target: &EffectTarget, workspace: &Path) -> String {
    match target {
        EffectTarget::Path(p) => p
            .strip_prefix(workspace)
            .unwrap_or(p)
            .display()
            .to_string()
            .replace('\\', "/"),
        EffectTarget::PathGlob(g) => g.clone(),
        EffectTarget::Host { host, port } => match port {
            Some(p) => format!("{host}:{p}"),
            None => host.clone(),
        },
        EffectTarget::Artifact(id) => format!("artifact {id}"),
        EffectTarget::Session(_) => "session".to_string(),
        EffectTarget::None => String::new(),
    }
}

/// The classify verdict, compressed to a status word. A denial keeps its reason — that is the
/// one band where the user needs to know *why* in order to act on it.
fn band_label(band: &Band) -> String {
    match band {
        Band::DirectSafe => "direct".to_string(),
        Band::StagedForReview { .. } => "staged".to_string(),
        Band::PolicyDenied { reason } => format!("denied ({reason:?})"),
    }
}

/// Byte counts at a glance. Deliberately coarse: a status annotation, not a metric.
fn human_bytes(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} kB", n as f64 / 1024.0)
    } else {
        format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use auto_events::event::{
        DenyReason, EffectClass, EffectId, EffectRequest, FinishReason, RiskTier, StepId, ToolId,
        ToolOutcomeRef, Usage,
    };
    use auto_events::{EmitCtx, EventSink, Hash};
    use serde_json::json;
    use ulid::Ulid;

    /// Build real envelopes through the kernel's own sink, so the reducer is exercised against
    /// the shapes the agent actually emits rather than hand-rolled structs that could drift.
    fn envelopes(kinds: Vec<Event>) -> Vec<EventEnvelope> {
        let sink = EventSink::new(Ulid::nil(), 256);
        for k in kinds {
            sink.append(k, &EmitCtx::default());
        }
        sink.log()
    }

    fn fold_all(state: &mut AppState, kinds: Vec<Event>) {
        for env in envelopes(kinds) {
            fold(state, &env);
        }
    }

    fn chunk(text: &str) -> Event {
        Event::ModelChunk {
            correlation_id: Ulid::nil(),
            delta: ChunkDelta::Text { text: text.into() },
        }
    }

    fn response() -> Event {
        Event::ModelResponse {
            correlation_id: Ulid::nil(),
            finish: FinishReason::Stop,
            usage: Usage {
                input_tokens: 10,
                output_tokens: 3,
                reasoning_tokens: 0,
            },
        }
    }

    fn call(id: ToolCallId, tool: &str) -> Event {
        Event::ToolCall {
            call_id: id,
            step_id: StepId(Ulid::nil()),
            tool: ToolId(tool.into()),
            args_digest: Hash::ZERO,
        }
    }

    #[test]
    fn streamed_chunks_become_one_assistant_entry_on_response() {
        let mut s = AppState::default();
        fold_all(&mut s, vec![chunk("hel"), chunk("lo"), response()]);
        assert_eq!(s.entries, vec![Entry::Assistant("hello".into())]);
        assert!(
            s.streaming.is_empty(),
            "the buffer is consumed, so the next round starts clean"
        );
        assert_eq!((s.input_tokens, s.output_tokens), (10, 3));
    }

    #[test]
    fn a_tool_call_closes_the_prose_before_it_so_ordering_is_truthful() {
        // Regression guard: without the flush in the ToolCall arm, text the model emitted
        // BEFORE reaching for a tool would land in the transcript AFTER the tool line, showing
        // the user an order of events that never happened.
        let mut s = AppState::default();
        fold_all(
            &mut s,
            vec![
                chunk("let me look"),
                call(ToolCallId(Ulid::nil()), "read_file"),
            ],
        );
        assert_eq!(s.entries.len(), 2);
        assert_eq!(s.entries[0], Entry::Assistant("let me look".into()));
        assert!(matches!(s.entries[1], Entry::Tool { .. }));
    }

    #[test]
    fn classify_and_result_land_on_their_own_call_not_the_latest() {
        // Two tools in flight: the second one's result must not mark the first one done.
        let (a, b) = (ToolCallId::new(), ToolCallId::new());
        let mut s = AppState::new("m", "/ws");
        fold_all(
            &mut s,
            vec![
                call(a, "read_file"),
                call(b, "edit_file"),
                Event::EffectClassified {
                    effect_id: EffectId::new(),
                    tool_call_id: a,
                    request: EffectRequest {
                        class: EffectClass::FsRead,
                        tier: RiskTier::ReadOnly,
                        target: EffectTarget::Path("/ws/src/main.rs".into()),
                        params: json!({}),
                        provenance: Ulid::nil(),
                    },
                    band: Band::DirectSafe,
                },
                Event::ToolResult {
                    call_id: b,
                    outcome: ToolOutcomeRef {
                        digest: Hash::ZERO,
                        is_error: true,
                    },
                },
            ],
        );

        let Entry::Tool {
            target,
            band,
            status,
            ..
        } = &s.entries[0]
        else {
            panic!("first entry is a tool line")
        };
        assert_eq!(target, "src/main.rs", "path shown workspace-relative");
        assert_eq!(band, "direct");
        assert_eq!(
            *status,
            ToolStatus::Running,
            "call A has no result yet — B's failure must not mark it done"
        );

        let Entry::Tool { status, .. } = &s.entries[1] else {
            panic!("second entry is a tool line")
        };
        assert_eq!(*status, ToolStatus::Failed);
    }

    #[test]
    fn denied_band_keeps_its_reason() {
        assert_eq!(
            band_label(&Band::PolicyDenied {
                reason: DenyReason::OutOfSandbox
            }),
            "denied (OutOfSandbox)"
        );
    }

    #[test]
    fn tool_stats_render_only_fields_the_agent_actually_measured() {
        // The kernel ToolResult is digest-only; these numbers come from the agent's side-map.
        // A field the agent did not record must produce no text rather than a fabricated zero.
        let id = ToolCallId::new();
        let mut s = AppState::default();
        fold_all(&mut s, vec![call(id, "edit_file")]);
        s.annotate_tool(id, &json!({ "insertions": 12, "deletions": 3 }));
        let Entry::Tool { stats, .. } = &s.entries[0] else {
            panic!()
        };
        assert_eq!(
            stats, "+12 -3",
            "no exit code was recorded, so none is shown"
        );
    }

    #[test]
    fn annotating_an_unknown_call_is_a_no_op() {
        let mut s = AppState::default();
        s.annotate_tool(ToolCallId::new(), &json!({ "bytes": 10 }));
        assert!(s.entries.is_empty());
    }

    #[test]
    fn turn_completed_returns_to_idle_and_flushes_trailing_prose() {
        let mut s = AppState::default();
        fold_all(
            &mut s,
            vec![
                chunk("done"),
                Event::TurnCompleted {
                    finish: FinishReason::Stop,
                },
            ],
        );
        assert_eq!(s.entries, vec![Entry::Assistant("done".into())]);
        assert_eq!(s.stage, Stage::Idle, "the composer goes live again");
    }

    #[test]
    fn has_assistant_since_scopes_to_the_current_turn() {
        let mut s = AppState::default();
        s.entries.push(Entry::Assistant("older turn".into()));
        let mark = s.entries.len();
        assert!(
            !s.has_assistant_since(mark),
            "a previous turn's answer must not count as this turn's"
        );
        s.entries.push(Entry::Assistant("this turn".into()));
        assert!(s.has_assistant_since(mark));
    }

    #[test]
    fn human_bytes_scales() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(2048), "2.0 kB");
    }
}
