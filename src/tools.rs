//! The coding tool surface (kernel `Tool` impls). Every tool touches the world ONLY through
//! `ctx.emit_effect` (VC-TC-1) and declares its effects, which the emission gate enforces.
//!
//! The differentiator lives in `edit_file`: it is a proposer→compiler seam. The model
//! proposes a search/replace; the deterministic `compile_edit` enforces read-before-edit
//! (VC-AC-3), uniqueness (VC-AC-4) and stale-hunk detection (VC-AC-5) BEFORE any write is
//! emitted. This is what keeps small local models from silently corrupting files.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use auto_effect::{
    EffectClass, EffectRequest, EffectSpec, EffectTarget, RiskTier, ScopeTemplate, request,
};
use auto_tool::{EffectOutcome, Tool, ToolCtx, ToolDescriptor, ToolError, ToolId, ToolOutcome};
use serde_json::{Value, json};
use ulid::Ulid;

use crate::gateway::ToolSpec;

/// Session working set: which files the model has read (for read-before-edit) and their
/// last-seen content. Shared across tools for one agent run.
#[derive(Default)]
pub struct WorkState {
    pub read_files: HashMap<PathBuf, String>,
    /// The highest `propose_plan` revision accepted this run (`None` = no plan yet). Enforces the
    /// monotonic-revision rule at the tool boundary so a stale/replayed revision is refused.
    pub last_plan_revision: Option<u64>,
    /// Per-file count of `edit_file` rejections this run — the whole-file fallback nudge (a model
    /// stuck retrying hunks on the same file is told to rewrite it with `write_file` instead) fires
    /// once a file's count reaches 2. Monotonic for the run's lifetime; never reset on a later
    /// success, since a file that has already proven hard to hunk-edit stays a fallback candidate.
    pub edit_failures: HashMap<PathBuf, u32>,
}
pub type Work = Arc<Mutex<WorkState>>;

pub fn new_work() -> Work {
    Arc::new(Mutex::new(WorkState::default()))
}

/// Cap what the work set retains per file. The cache only feeds the read-before-edit gate
/// (key presence) and cosmetic diff stats — edits always re-read disk — so keeping an empty
/// body for a huge file loses nothing that matters, and stops one giant read from staying
/// resident for the rest of the run.
const MAX_CACHED_FILE_BYTES: usize = 2 * 1024 * 1024;

fn cacheable(content: String) -> String {
    if content.len() > MAX_CACHED_FILE_BYTES {
        String::new()
    } else {
        content
    }
}

// --------------------------------------------------------------------------------------
// The edit compiler (pure, deterministic — the anti-hallucination core).
// --------------------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
pub enum EditError {
    /// The file was never read this session (read-before-edit, VC-AC-3).
    ReadBeforeEdit,
    /// `old` is empty — an unanchored edit is refused.
    EmptyAnchor,
    /// `old` does not occur in the current file (stale hunk / wrong text, VC-AC-5).
    NotFound,
    /// `old` occurs more than once — ambiguous, could hit the wrong site (VC-AC-4).
    Ambiguous(usize),
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EditError::ReadBeforeEdit => write!(
                f,
                "read_before_edit: read the file with read_file before editing it"
            ),
            EditError::EmptyAnchor => write!(f, "empty_anchor: `old` must be non-empty"),
            EditError::NotFound => write!(
                f,
                "not_found: `old` text is not present in the current file (it may be stale — re-read)"
            ),
            EditError::Ambiguous(n) => write!(
                f,
                "ambiguous: `old` matches {n} sites; add surrounding context so it is unique"
            ),
        }
    }
}

/// Compile a search/replace into the full new file content, or reject it. Pure: identical
/// inputs → identical verdict (the property the compiler's replay tier rests on).
///
/// Match tiers, exact-first (Cluster 3 robustness):
/// 1. Exact substring — the strict, byte-for-byte path (unchanged; still the common case).
/// 2. Whitespace-tolerant line match — only when the exact match finds ZERO sites. Small local
///    models routinely reproduce a hunk with the wrong leading indentation or trailing
///    whitespace/line-endings. We locate the region by comparing lines under `trim()` and, when
///    the site is unique AND every matched line shares the SAME indentation delta, splice `new`
///    re-indented by that single uniform delta. The uniform-delta requirement is what makes this
///    safe: the edit is provably a constant whitespace shift, so relative structure inside `new`
///    is preserved and a mis-indented block can never be silently corrupted. Anything non-uniform
///    (or non-unique) falls through to `NotFound`, exactly as before.
pub fn compile_edit(was_read: bool, disk: &str, old: &str, new: &str) -> Result<String, EditError> {
    if !was_read {
        return Err(EditError::ReadBeforeEdit);
    }
    if old.is_empty() {
        return Err(EditError::EmptyAnchor);
    }
    match disk.matches(old).count() {
        0 => fuzzy_edit(disk, old, new),
        1 => Ok(disk.replacen(old, new, 1)),
        n => Err(EditError::Ambiguous(n)),
    }
}

/// A uniform leading-whitespace transform applied to every line of `new` so a hunk written with
/// the wrong base indentation still lands correctly. `Same` = indentation already matches.
#[derive(Debug, Clone, PartialEq, Eq)]
enum IndentDelta {
    Same,
    /// The real file is indented `prefix` MORE than the model's hunk — prepend it to each line.
    Add(String),
    /// The model's hunk is indented `prefix` MORE than the real file — strip it from each line.
    Strip(String),
}

/// The leading-whitespace prefix of a line (spaces/tabs before the first non-whitespace char).
fn leading_ws(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

/// The indent delta between a real disk line (`have`) and a model hunk line (`want`), or `None`
/// when neither prefix is a prefix of the other (mixed tabs/spaces — refuse to guess).
fn indent_delta(have: &str, want: &str) -> Option<IndentDelta> {
    let (hw, ww) = (leading_ws(have), leading_ws(want));
    if hw == ww {
        Some(IndentDelta::Same)
    } else if let Some(extra) = hw.strip_prefix(ww) {
        Some(IndentDelta::Add(extra.to_string()))
    } else {
        ww.strip_prefix(hw)
            .map(|extra| IndentDelta::Strip(extra.to_string()))
    }
}

/// Apply a uniform indent delta to `new`, skipping blank lines (they carry no indentation intent).
fn reindent(new: &str, delta: &IndentDelta) -> String {
    match delta {
        IndentDelta::Same => new.to_string(),
        IndentDelta::Add(p) => new
            .split_inclusive('\n')
            .map(|l| {
                if l.trim().is_empty() {
                    l.to_string()
                } else {
                    format!("{p}{l}")
                }
            })
            .collect(),
        IndentDelta::Strip(p) => new
            .split_inclusive('\n')
            .map(|l| l.strip_prefix(p.as_str()).unwrap_or(l).to_string())
            .collect(),
    }
}

/// Whitespace-tolerant fallback used only when the exact match found zero sites. See
/// [`compile_edit`] for the safety argument (unique site + single uniform indent delta).
fn fuzzy_edit(disk: &str, old: &str, new: &str) -> Result<String, EditError> {
    let old_lines: Vec<&str> = old.lines().collect();
    if old_lines.is_empty() {
        return Err(EditError::NotFound);
    }
    let old_key: Vec<&str> = old_lines.iter().map(|l| l.trim()).collect();
    let seg: Vec<&str> = disk.split_inclusive('\n').collect();
    if old_lines.len() > seg.len() {
        return Err(EditError::NotFound);
    }
    let seg_key: Vec<&str> = seg.iter().map(|s| s.trim()).collect();
    // Byte offset where each segment starts (starts[i]..starts[i+1] is segment i).
    let mut starts = Vec::with_capacity(seg.len() + 1);
    let mut acc = 0usize;
    for s in &seg {
        starts.push(acc);
        acc += s.len();
    }
    starts.push(acc);

    let l = old_lines.len();
    let hits: Vec<usize> = (0..=seg.len() - l)
        .filter(|&i| seg_key[i..i + l] == old_key[..])
        .collect();
    match hits.len() {
        0 => Err(EditError::NotFound),
        1 => {
            let i = hits[0];
            // Require ONE uniform indent delta across every non-blank matched line — otherwise the
            // block is not a clean whitespace shift and we refuse rather than risk a wrong splice.
            let mut delta: Option<IndentDelta> = None;
            for (o, d) in old_lines.iter().zip(&seg[i..i + l]) {
                if o.trim().is_empty() {
                    continue;
                }
                match indent_delta(d, o) {
                    None => return Err(EditError::NotFound),
                    Some(cur) => match &delta {
                        None => delta = Some(cur),
                        Some(prev) if *prev != cur => return Err(EditError::NotFound),
                        _ => {}
                    },
                }
            }
            let delta = delta.unwrap_or(IndentDelta::Same);
            let mut spliced = reindent(new, &delta);
            // Preserve the region's trailing newline: if the last replaced segment ended a line and
            // `new` does not, keep the file's line structure intact.
            if seg[i + l - 1].ends_with('\n') && !spliced.ends_with('\n') {
                spliced.push('\n');
            }
            Ok(format!(
                "{}{}{}",
                &disk[..starts[i]],
                spliced,
                &disk[starts[i + l]..]
            ))
        }
        n => Err(EditError::Ambiguous(n)),
    }
}

/// A short, model-facing hint pointing at the disk line most similar to the model's hunk, appended
/// to a `NotFound` rejection so a small model can self-correct in one round instead of burning
/// several. Pure and cheap — picks the line sharing the longest common (trimmed) prefix with the
/// first non-blank line of `old`. `None` when nothing overlaps.
///
/// Also includes a verbatim (untrimmed) window of up to 3 real file lines around the match — one
/// before, the match itself, one after, clearly fenced — so the model can see the file's actual
/// indentation/whitespace and correct its `old` text without spending a whole extra round just to
/// re-read the file.
pub fn closest_line_hint(disk: &str, old: &str) -> Option<String> {
    let needle = old.lines().map(str::trim).find(|l| !l.is_empty())?;
    let lines: Vec<&str> = disk.lines().collect();
    let mut best: Option<(usize, usize)> = None; // (overlap, 0-based line index)
    for (idx, line) in lines.iter().enumerate() {
        let t = line.trim();
        let overlap = t
            .chars()
            .zip(needle.chars())
            .take_while(|(a, b)| a == b)
            .count();
        if overlap > 0 && best.map(|(o, _)| overlap > o).unwrap_or(true) {
            best = Some((overlap, idx));
        }
    }
    let (_, idx) = best?;
    let shown: String = lines[idx].trim().chars().take(120).collect();
    let start = idx.saturating_sub(1);
    let end = (idx + 2).min(lines.len());
    let mut context = String::new();
    for (i, l) in lines[start..end].iter().enumerate() {
        context.push_str(&format!("{:>4}  {l}\n", start + i + 1));
    }
    Some(format!(
        "closest existing line is {}: `{shown}`\n--- file content around line {} ---\n{context}--- end ---",
        idx + 1,
        idx + 1
    ))
}

/// Prompt-level nudge appended to an `edit_file` rejection once the SAME file has failed twice or
/// more this run: stop retrying hunks, re-read the file, and rewrite it whole with `write_file`.
/// Text only — it never forces the behavior, it just gives a small model stuck in a hunk-retry
/// loop a way out. `""` below the threshold (a single failure is normal self-correction).
fn whole_file_fallback_hint(failures_on_this_file: u32) -> String {
    if failures_on_this_file >= 2 {
        "\nedit_file has failed on this file multiple times this run — consider reading the whole \
         file again and rewriting it completely with write_file instead of retrying hunks."
            .to_string()
    } else {
        String::new()
    }
}

// --------------------------------------------------------------------------------------
// Batched / concatenated tool-call repair (Cluster 2, `NATIVE-FAILURE-ANALYSIS.md`).
//
// A local model that emits several parallel calls (typically several `read_file`s) sometimes has
// them serialized into ONE malformed call whose name is a known tool repeated
// (`read_fileread_fileread_fileread_file`) with the argument objects concatenated — the streaming
// tool-call accumulator merges fragments that share an `index`. Accepted as-is this becomes a
// null-param effect that errors and BLINDS the model. We detect the shape and either split it into
// clean individual calls (when the arguments recover) or reject it with a structured, retryable
// instruction to issue the calls one at a time — never a silent null failure.
// --------------------------------------------------------------------------------------

/// If `name` is exactly a known tool name repeated k≥2 times, return `(base, k)` (longest base
/// wins). Otherwise `None` — a normal single call passes straight through.
///
/// Homogeneous-only view (one base repeated). For heterogeneous concatenations
/// (`read_fileedit_file`) use [`detect_concatenated_tools`], which subsumes this case and is
/// what the repair path actually consults. Kept as a narrow public helper for callers/tests
/// that specifically ask "is this ONE tool self-repeated?".
pub fn detect_repeated_tool(name: &str, known: &[&str]) -> Option<(String, usize)> {
    let parts = detect_concatenated_tools(name, known)?;
    let first = parts[0].as_str();
    // detect_concatenated_tools already guarantees ≥2 parts; homogeneous = all identical.
    parts
        .iter()
        .all(|p| p == first)
        .then(|| (first.to_string(), parts.len()))
}

/// If `name` partitions ENTIRELY into ≥2 known tool names (greedy longest-match), return that
/// partition. Handles both homogeneous self-repeats (`read_fileread_file` → `[read_file,
/// read_file]`) and heterogeneous concatenations (`read_fileedit_file` → `[read_file,
/// edit_file]`) — the latter is the shape [`detect_repeated_tool`] misses but still reaches
/// [`crate::agent::Agent::dispatch`] as one mangled call. `None` for a normal single call or
/// for any name with residual characters no known tool accounts for.
pub fn detect_concatenated_tools(name: &str, known: &[&str]) -> Option<Vec<String>> {
    if name.is_empty() {
        return None;
    }
    // Greedy longest-match: try the longest known name first at each position so a longer
    // prefix like `read_file` wins over a hypothetical shorter `read` even if both are known.
    let mut sorted: Vec<&str> = known.iter().copied().filter(|s| !s.is_empty()).collect();
    sorted.sort_by_key(|s| std::cmp::Reverse(s.len()));
    let mut parts: Vec<String> = Vec::new();
    let mut rest = name;
    while !rest.is_empty() {
        let matched = sorted.iter().find(|k| rest.starts_with(*k))?;
        parts.push(matched.to_string());
        rest = &rest[matched.len()..];
    }
    (parts.len() >= 2).then_some(parts)
}

/// Split a concatenated JSON argument blob (`{"path":"a"}{"path":"b"}`) into its sequential
/// objects, each re-serialized. `None` when the payload is blank/unparseable OR when any
/// trailing garbage follows the last object — the strict signal that the batched call is NOT
/// cleanly recoverable and must be rejected (B3/Fix3) rather than partially accepted. Silent
/// truncation on the first parse error previously dropped the model's remaining calls.
pub fn split_concatenated_args(arguments: &str) -> Option<Vec<String>> {
    let mut parts = Vec::new();
    for item in serde_json::Deserializer::from_str(arguments).into_iter::<Value>() {
        match item {
            Ok(v) if !v.is_null() => parts.push(v.to_string()),
            Ok(_) => {}            // a bare `null` fragment is skipped, not fatal
            Err(_) => return None, // mid-stream or trailing-garbage parse failure → reject
        }
    }
    (!parts.is_empty()).then_some(parts)
}

/// The structured, retryable rejection for a homogeneous batched tool call whose arguments
/// could not be recovered (`detect_repeated_tool` shape: one base repeated k times).
pub fn batched_call_hint(name: &str, base: &str, k: usize) -> String {
    format!(
        "tool-call rejected: the tool name `{name}` is `{base}` repeated {k} times — several \
         parallel `{base}` calls were concatenated into one malformed call. Issue each `{base}` as \
         a SEPARATE tool call, one per response, and read each result before the next."
    )
}

/// The structured, retryable rejection for a heterogeneous concatenation (`read_fileedit_file`)
/// whose arguments could not be recovered. `parts` is the recovered name partition; the model
/// is told exactly which distinct calls it tried to fuse.
pub fn concatenated_call_hint(name: &str, parts: &[String]) -> String {
    format!(
        "tool-call rejected: `{name}` is {} tool calls concatenated into one malformed call \
         ({}). Issue each as a SEPARATE tool call, one per response, and read each result before \
         the next.",
        parts.len(),
        parts.join(" + ")
    )
}

/// A tiny, order-insensitive line diff-stat: `(insertions, deletions)` between `old` and `new`.
///
/// This is deliberately NOT a true LCS/Myers diff. It compares the line MULTISETS of the two
/// versions: a line that appears more times in `new` than in `old` contributes that surplus as
/// insertions, and the reverse contributes deletions. The count is honest — it is computed from
/// the real before/after content, never estimated — and cheap. Its one documented imprecision is
/// that a pure reordering of otherwise-identical lines nets zero (a moved line is neither added nor
/// removed), which is acceptable for a per-tool card badge. `str::lines()` is used, so a trailing
/// newline does not manufacture a phantom empty line (`"a\n"` is one line).
pub fn diff_stat(old: &str, new: &str) -> (u64, u64) {
    let mut counts: HashMap<&str, i64> = HashMap::new();
    for l in old.lines() {
        *counts.entry(l).or_default() -= 1;
    }
    for l in new.lines() {
        *counts.entry(l).or_default() += 1;
    }
    let (mut ins, mut del) = (0u64, 0u64);
    for c in counts.values() {
        if *c > 0 {
            ins += *c as u64;
        } else if *c < 0 {
            del += c.unsigned_abs();
        }
    }
    (ins, del)
}

// --------------------------------------------------------------------------------------
// The task-plan validator (pure, deterministic — the propose_plan seam).
//
// `propose_plan` is an effect-FREE tool: its whole value is the typed `tool_call` event it
// puts on the session chain, which the IDE projects into the "TASK PLAN" checklist rail. To
// keep the honest-source guarantee (P5) the payload must be validated deterministically before
// it is trusted as a plan — a malformed shape is rejected, never rendered. This mirrors the
// spec-amend `TaskPlan` event's semantics (`docs/plans/wave-e/01-SPEC-AMEND-PLAN-EVENT.md`):
// a closed 3-state enum, full-snapshot revisions, monotonic per run. When the canonical kernel
// event lands, this validator becomes the event's compiler unchanged.
// --------------------------------------------------------------------------------------

/// Validate a `propose_plan` payload and return the normalized `{revision, steps:[{label,state}]}`
/// snapshot, or a caller-facing rejection string. Pure: shape + monotonicity are decided purely
/// from the args and the previously-accepted revision, so identical inputs → identical verdict.
///
/// Rules: `revision` is a non-negative integer that must strictly exceed `prev_revision` (the last
/// accepted one, if any); `steps` is a 1..=20 list; each step has a 1..=120-char `label` and a
/// `state` in the closed set `todo|doing|done` (defaulting to `todo` when omitted).
pub fn validate_plan(args: &Value, prev_revision: Option<u64>) -> Result<Value, String> {
    let revision = args
        .get("revision")
        .and_then(Value::as_u64)
        .ok_or("propose_plan: `revision` must be a non-negative integer")?;
    if let Some(prev) = prev_revision {
        if revision <= prev {
            return Err(format!(
                "propose_plan: revision {revision} must exceed the previous revision {prev}"
            ));
        }
    }
    let steps = args
        .get("steps")
        .and_then(Value::as_array)
        .ok_or("propose_plan: `steps` must be an array")?;
    if steps.is_empty() || steps.len() > 20 {
        return Err(format!(
            "propose_plan: expected 1..=20 steps, got {}",
            steps.len()
        ));
    }
    let mut out = Vec::with_capacity(steps.len());
    for (i, s) in steps.iter().enumerate() {
        let label = s
            .get("label")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("propose_plan: step {i} is missing a string `label`"))?;
        let len = label.chars().count();
        if len == 0 || len > 120 {
            return Err(format!(
                "propose_plan: step {i} label must be 1..=120 chars (got {len})"
            ));
        }
        let state = s.get("state").and_then(Value::as_str).unwrap_or("todo");
        if !matches!(state, "todo" | "doing" | "done") {
            return Err(format!(
                "propose_plan: step {i} state `{state}` is not one of todo|doing|done"
            ));
        }
        out.push(json!({ "label": label, "state": state }));
    }
    Ok(json!({ "revision": revision, "steps": out }))
}

// --------------------------------------------------------------------------------------
// Path resolution (trust-boundary input validation — never simplify away).
// --------------------------------------------------------------------------------------

/// Resolve a model-supplied path against the workspace, refusing traversal / absolute
/// escapes. The in-process fs.write is not itself sandboxed, so this guard matters.
pub fn resolve_in_workspace(workspace: &Path, path: &str) -> Result<PathBuf, String> {
    let p = Path::new(path);
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        workspace.join(p)
    };
    // Reject any `..` component outright.
    if joined
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(format!("path traversal refused: {path}"));
    }
    if !joined.starts_with(workspace) {
        return Err(format!("path escapes workspace: {path}"));
    }
    Ok(joined)
}

// --------------------------------------------------------------------------------------
// Small helpers for building tools.
// --------------------------------------------------------------------------------------

fn schema(v: Value) -> schemars::Schema {
    schemars::Schema::try_from(v).expect("valid schema literal")
}

fn empty_schema() -> schemars::Schema {
    schema(json!({ "type": "object" }))
}

/// Validate `run_command`'s `args` field into a real argv, or reject it with an instructive
/// message. Pure, like `compile_edit`/`validate_plan`, so it is directly unit-testable.
///
/// Small local models frequently emit the argv as ONE string that merely looks like an array
/// (`"args": "[-m, unittest, test_solution.py]"`). The previous `as_array().unwrap_or_default()`
/// SILENTLY DROPPED such args and ran the bare program — for `python3` that is a REPL reading
/// EOF, which exits 0, handing the model a fake "tests passed" signal without any test running
/// (an anti-fabrication hazard, VC-AC-8). Refusing loudly with the exact right shape turns three
/// confused retry rounds into one self-correcting round. Non-string items are refused for the
/// same reason: silently filtering them would run a different command than the model asked for.
pub fn parse_command_args(args: &Value) -> Result<Vec<String>, String> {
    const EXAMPLE: &str =
        r#"example: {"program":"python3","args":["-m","unittest","test_solution.py"]}"#;
    match args.get("args") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| {
                v.as_str().map(String::from).ok_or_else(|| {
                    format!(
                        "run_command rejected: every item of `args` must be a string, got {v}; {EXAMPLE}"
                    )
                })
            })
            .collect(),
        Some(other) => Err(format!(
            "run_command rejected: `args` must be a JSON array of strings (one element per \
             argument), not a single {}; {EXAMPLE}",
            json_kind(other)
        )),
    }
}

/// Human name of a JSON value's type, for instructive tool-rejection messages.
fn json_kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn arg_str<'a>(args: &'a Value, k: &str) -> Result<&'a str, ToolError> {
    args.get(k)
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::BadArgs(format!("missing string arg `{k}`")))
}

/// The kernel `ToolDescriptor` → the gateway `ToolSpec` advertised to the model.
pub fn to_spec(t: &dyn Tool) -> ToolSpec {
    let d = t.descriptor();
    ToolSpec {
        name: d.name.clone(),
        description: d.description.clone(),
        schema: serde_json::to_value(&d.input_schema).unwrap_or_else(|_| json!({"type":"object"})),
    }
}

fn read_only_fs() -> Vec<EffectSpec> {
    vec![EffectSpec::new(
        EffectClass::FsRead,
        RiskTier::ReadOnly,
        ScopeTemplate::new("{workspace}/**"),
    )]
}

// --------------------------------------------------------------------------------------
// list_files
// --------------------------------------------------------------------------------------

pub struct ListFiles {
    d: ToolDescriptor,
    e: Vec<EffectSpec>,
}
impl ListFiles {
    pub fn new() -> Self {
        Self {
            d: ToolDescriptor::new(
                "list_files",
                "List the repository's files (recursive, skips VCS/build dirs). Optional `path` scopes to a subdirectory.",
                schema(json!({
                    "type": "object",
                    "properties": { "path": { "type": "string", "description": "subdirectory, default repo root" } }
                })),
                empty_schema(),
                "0.1.0",
            ),
            e: read_only_fs(),
        }
    }
}
#[async_trait]
impl Tool for ListFiles {
    fn id(&self) -> ToolId {
        ToolId("list_files".into())
    }
    fn descriptor(&self) -> &ToolDescriptor {
        &self.d
    }
    fn declared_effects(&self) -> &[EffectSpec] {
        &self.e
    }
    async fn call(&self, args: Value, ctx: &dyn ToolCtx) -> Result<ToolOutcome, ToolError> {
        let sub = args.get("path").and_then(Value::as_str).unwrap_or("");
        let dir = if sub.is_empty() {
            ctx.cwd().to_path_buf()
        } else {
            resolve_in_workspace(ctx.cwd(), sub).map_err(ToolError::BadArgs)?
        };
        let req = request(
            EffectClass::FsRead,
            RiskTier::ReadOnly,
            EffectTarget::Path(dir),
            Ulid::nil(),
        );
        match ctx.emit_effect(req) {
            EffectOutcome::Executed { output } => {
                let entries: Vec<String> = output
                    .get("entries")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                let body = entries.join("\n");
                Ok(ToolOutcome::text(format!("{} files", entries.len()), body))
            }
            EffectOutcome::Denied { reason } => Err(ToolError::Denied(reason)),
            EffectOutcome::Staged { .. } => Ok(ToolOutcome::error("list staged (unexpected)")),
        }
    }
}

// --------------------------------------------------------------------------------------
// read_file
// --------------------------------------------------------------------------------------

/// B4: render a 1-based, line-numbered window of `content`. `offset` is 1-based; `limit`
/// caps the line count (`None` ⇒ all). Returns `(start_idx, end_idx, numbered_body)` where the
/// indices are 0-based half-open `[start, end)` into the line array — the caller builds the
/// human header (totals + "next offset") from them. Pure over the content string, so directly
/// unit-testable without a workspace or effect broker.
pub fn render_line_window(
    content: &str,
    offset: usize,
    limit: Option<usize>,
) -> (usize, usize, String) {
    let lines: Vec<&str> = content.lines().collect();
    let total = lines.len();
    let start = offset.saturating_sub(1).min(total);
    let end = match limit {
        Some(n) => (start + n).min(total),
        None => total,
    };
    let numbered = lines[start..end]
        .iter()
        .enumerate()
        .map(|(i, l)| format!("{:>4}  {l}", start + i + 1))
        .collect::<Vec<_>>()
        .join("\n");
    (start, end, numbered)
}

pub struct ReadFile {
    d: ToolDescriptor,
    e: Vec<EffectSpec>,
    work: Work,
}
impl ReadFile {
    pub fn new(work: Work) -> Self {
        Self {
            d: ToolDescriptor::new(
                "read_file",
                "Read a file's contents with line numbers. Read a file before editing it. For large files, pass `offset` (1-based first line, default 1) and `limit` (max lines) to read just a window — the footer names the next offset so you can page through without re-reading the whole file each turn.",
                schema(json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "offset": { "type": "integer", "description": "1-based first line to show (default 1)" },
                        "limit": { "type": "integer", "description": "max lines to show (default: whole file)" }
                    },
                    "required": ["path"]
                })),
                empty_schema(),
                "0.1.0",
            ),
            e: read_only_fs(),
            work,
        }
    }
}
#[async_trait]
impl Tool for ReadFile {
    fn id(&self) -> ToolId {
        ToolId("read_file".into())
    }
    fn descriptor(&self) -> &ToolDescriptor {
        &self.d
    }
    fn declared_effects(&self) -> &[EffectSpec] {
        &self.e
    }
    async fn call(&self, args: Value, ctx: &dyn ToolCtx) -> Result<ToolOutcome, ToolError> {
        let path = arg_str(&args, "path")?;
        let abs = resolve_in_workspace(ctx.cwd(), path).map_err(ToolError::BadArgs)?;
        // B4: optional window — `offset` (1-based) + `limit`. No `limit` ⇒ whole file (backward
        // compatible). A footer names the next offset so the model can page large files instead
        // of re-reading (and re-paying for) the whole file every turn.
        let offset = args
            .get("offset")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .max(1) as usize;
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map(|n| n as usize);
        let req = request(
            EffectClass::FsRead,
            RiskTier::ReadOnly,
            EffectTarget::Path(abs.clone()),
            Ulid::nil(),
        );
        match ctx.emit_effect(req) {
            EffectOutcome::Executed { output } => {
                let content = output
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                // Record for read-before-edit (the WHOLE file, regardless of the window shown,
                // so a subsequent edit_file on a later line still passes the read gate).
                self.work
                    .lock()
                    .unwrap()
                    .read_files
                    .insert(abs.clone(), cacheable(content.clone()));
                let (start, end, numbered) = render_line_window(&content, offset, limit);
                let total = content.lines().count();
                let mut header = format!("read {path} ({total} lines)");
                if limit.is_some() {
                    if end < total {
                        header.push_str(&format!(
                            "; showing lines {}-{}; next offset={}",
                            start + 1,
                            end,
                            end + 1
                        ));
                    } else {
                        header.push_str(&format!("; showing lines {}-{}", start + 1, end));
                    }
                }
                Ok(ToolOutcome::text(header, numbered))
            }
            EffectOutcome::Denied { reason } => Err(ToolError::Denied(reason)),
            EffectOutcome::Staged { .. } => Ok(ToolOutcome::error("read staged (unexpected)")),
        }
    }
}

// --------------------------------------------------------------------------------------
// grep (fixed-string line search, deterministic, read-only)
// --------------------------------------------------------------------------------------

/// B4: trim and char-boundary-safe width-cap a grep match line so one minified/very-long line
/// can't dominate the result list (each match stays one manageable line). `max_chars` counts
/// chars not bytes, so a multi-byte cut never panics; an ellipsis marks a truncation.
pub fn cap_match_line(line: &str, max_chars: usize) -> String {
    let trimmed = line.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut s: String = trimmed.chars().take(max_chars).collect();
    s.push('…');
    s
}

pub struct Grep {
    d: ToolDescriptor,
    e: Vec<EffectSpec>,
}
impl Grep {
    pub fn new() -> Self {
        Self {
            d: ToolDescriptor::new(
                "grep",
                "Search the repository for a fixed (literal) substring; returns file:line: matches.",
                schema(json!({
                    "type": "object",
                    "properties": {
                        "pattern": { "type": "string" },
                        "path": { "type": "string", "description": "subdir to scope the search" }
                    },
                    "required": ["pattern"]
                })),
                empty_schema(),
                "0.1.0",
            ),
            e: read_only_fs(),
        }
    }
}
#[async_trait]
impl Tool for Grep {
    fn id(&self) -> ToolId {
        ToolId("grep".into())
    }
    fn descriptor(&self) -> &ToolDescriptor {
        &self.d
    }
    fn declared_effects(&self) -> &[EffectSpec] {
        &self.e
    }
    async fn call(&self, args: Value, ctx: &dyn ToolCtx) -> Result<ToolOutcome, ToolError> {
        let pattern = arg_str(&args, "pattern")?;
        let sub = args.get("path").and_then(Value::as_str).unwrap_or("");
        let dir = if sub.is_empty() {
            ctx.cwd().to_path_buf()
        } else {
            resolve_in_workspace(ctx.cwd(), sub).map_err(ToolError::BadArgs)?
        };
        // 1) list files (brokered dir read)
        let list_req = request(
            EffectClass::FsRead,
            RiskTier::ReadOnly,
            EffectTarget::Path(dir.clone()),
            Ulid::nil(),
        );
        let entries: Vec<String> = match ctx.emit_effect(list_req) {
            EffectOutcome::Executed { output } => output
                .get("entries")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default(),
            EffectOutcome::Denied { reason } => return Err(ToolError::Denied(reason)),
            EffectOutcome::Staged { .. } => return Ok(ToolOutcome::error("grep staged")),
        };
        // 2) scan each file (brokered file reads), bounded.
        let mut matches = Vec::new();
        let mut scanned = 0usize;
        for rel in entries.iter().take(400) {
            let abs = dir.join(rel);
            let req = request(
                EffectClass::FsRead,
                RiskTier::ReadOnly,
                EffectTarget::Path(abs),
                Ulid::nil(),
            );
            if let EffectOutcome::Executed { output } = ctx.emit_effect(req) {
                let content = output.get("content").and_then(Value::as_str).unwrap_or("");
                scanned += 1;
                for (i, line) in content.lines().enumerate() {
                    if line.contains(pattern) {
                        matches.push(format!("{rel}:{}: {}", i + 1, cap_match_line(line, 200)));
                        if matches.len() >= 100 {
                            break;
                        }
                    }
                }
            }
            if matches.len() >= 100 {
                break;
            }
        }
        Ok(ToolOutcome::text(
            format!("{} matches in {scanned} files", matches.len()),
            matches.join("\n"),
        ))
    }
}

// --------------------------------------------------------------------------------------
// edit_file (the compiler seam)
// --------------------------------------------------------------------------------------

pub struct EditFile {
    d: ToolDescriptor,
    e: Vec<EffectSpec>,
    work: Work,
}
impl EditFile {
    pub fn new(work: Work) -> Self {
        Self {
            d: ToolDescriptor::new(
                "edit_file",
                "Replace an exact snippet in a file. `old` must occur exactly once and the file must have been read first. Preserves the rest of the file.",
                schema(json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "old": { "type": "string", "description": "exact text to replace (unique in the file)" },
                        "new": { "type": "string", "description": "replacement text" }
                    },
                    "required": ["path", "old", "new"]
                })),
                empty_schema(),
                "0.1.0",
            ),
            e: vec![
                EffectSpec::new(
                    EffectClass::FsRead,
                    RiskTier::ReadOnly,
                    ScopeTemplate::new("{workspace}/**"),
                ),
                EffectSpec::new(
                    EffectClass::FsWrite,
                    RiskTier::WorkspaceWrite,
                    ScopeTemplate::new("{workspace}/**"),
                ),
            ],
            work,
        }
    }

    /// Bump and return this run's rejection count for `path` — the honest signal behind
    /// [`whole_file_fallback_hint`]. Kept on `WorkState` (not a local var) so it survives across
    /// separate `edit_file` calls in the same run.
    fn bump_edit_failure(&self, path: &Path) -> u32 {
        let mut w = self.work.lock().unwrap();
        let c = w.edit_failures.entry(path.to_path_buf()).or_insert(0);
        *c += 1;
        *c
    }
}
#[async_trait]
impl Tool for EditFile {
    fn id(&self) -> ToolId {
        ToolId("edit_file".into())
    }
    fn descriptor(&self) -> &ToolDescriptor {
        &self.d
    }
    fn declared_effects(&self) -> &[EffectSpec] {
        &self.e
    }
    async fn call(&self, args: Value, ctx: &dyn ToolCtx) -> Result<ToolOutcome, ToolError> {
        let path = arg_str(&args, "path")?;
        let old = arg_str(&args, "old")?;
        let new = arg_str(&args, "new")?;
        let abs = resolve_in_workspace(ctx.cwd(), path).map_err(ToolError::BadArgs)?;

        let was_read = self.work.lock().unwrap().read_files.contains_key(&abs);

        // Current disk content (brokered) — for uniqueness + stale detection.
        let read_req = request(
            EffectClass::FsRead,
            RiskTier::ReadOnly,
            EffectTarget::Path(abs.clone()),
            Ulid::nil(),
        );
        let disk = match ctx.emit_effect(read_req) {
            EffectOutcome::Executed { output } => output
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            EffectOutcome::Denied { reason } => return Err(ToolError::Denied(reason)),
            EffectOutcome::Staged { .. } => return Ok(ToolOutcome::error("read staged")),
        };

        let new_full = match compile_edit(was_read, &disk, old, new) {
            Ok(c) => c,
            // A rejected edit is a normal, explainable observation the model re-plans on —
            // NOT a crash, and NOT a silent wrong-site write. On a stale/absent anchor, point the
            // model at the closest existing line so it can self-correct in the next round.
            Err(e @ EditError::NotFound) => {
                let hint = closest_line_hint(&disk, old)
                    .map(|h| format!("\n{h}"))
                    .unwrap_or_default();
                let fallback = whole_file_fallback_hint(self.bump_edit_failure(&abs));
                return Ok(ToolOutcome::error(format!(
                    "edit rejected: {e}{hint}{fallback}"
                )));
            }
            Err(e) => {
                let fallback = whole_file_fallback_hint(self.bump_edit_failure(&abs));
                return Ok(ToolOutcome::error(format!("edit rejected: {e}{fallback}")));
            }
        };

        let mut write_req = request(
            EffectClass::FsWrite,
            RiskTier::WorkspaceWrite,
            EffectTarget::Path(abs.clone()),
            Ulid::nil(),
        );
        write_req.params = json!({ "content": new_full });
        match ctx.emit_effect(write_req) {
            EffectOutcome::Executed { .. } => {
                self.work
                    .lock()
                    .unwrap()
                    .read_files
                    .insert(abs, cacheable(new_full));
                Ok(ToolOutcome::text(
                    format!("edited {path}"),
                    "applied 1 replacement".to_string(),
                ))
            }
            EffectOutcome::Denied { reason } => Err(ToolError::Denied(reason)),
            EffectOutcome::Staged { review_id } => Ok(ToolOutcome::text(
                format!("edit to {path} staged for review"),
                format!("review {review_id}"),
            )),
        }
    }
}

// --------------------------------------------------------------------------------------
// write_file (create / overwrite a whole file)
// --------------------------------------------------------------------------------------

pub struct WriteFile {
    d: ToolDescriptor,
    e: Vec<EffectSpec>,
    work: Work,
}
impl WriteFile {
    pub fn new(work: Work) -> Self {
        Self {
            d: ToolDescriptor::new(
                "write_file",
                "Create a new file or overwrite an existing one with the given content.",
                schema(json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "content": { "type": "string" }
                    },
                    "required": ["path", "content"]
                })),
                empty_schema(),
                "0.1.0",
            ),
            e: vec![EffectSpec::new(
                EffectClass::FsWrite,
                RiskTier::WorkspaceWrite,
                ScopeTemplate::new("{workspace}/**"),
            )],
            work,
        }
    }
}
#[async_trait]
impl Tool for WriteFile {
    fn id(&self) -> ToolId {
        ToolId("write_file".into())
    }
    fn descriptor(&self) -> &ToolDescriptor {
        &self.d
    }
    fn declared_effects(&self) -> &[EffectSpec] {
        &self.e
    }
    async fn call(&self, args: Value, ctx: &dyn ToolCtx) -> Result<ToolOutcome, ToolError> {
        let path = arg_str(&args, "path")?;
        let content = arg_str(&args, "content")?;
        let abs = resolve_in_workspace(ctx.cwd(), path).map_err(ToolError::BadArgs)?;
        let mut req = request(
            EffectClass::FsWrite,
            RiskTier::WorkspaceWrite,
            EffectTarget::Path(abs.clone()),
            Ulid::nil(),
        );
        req.params = json!({ "content": content });
        match ctx.emit_effect(req) {
            EffectOutcome::Executed { .. } => {
                self.work
                    .lock()
                    .unwrap()
                    .read_files
                    .insert(abs, cacheable(content.to_string()));
                Ok(ToolOutcome::text(
                    format!("wrote {path} ({} bytes)", content.len()),
                    String::new(),
                ))
            }
            EffectOutcome::Denied { reason } => Err(ToolError::Denied(reason)),
            EffectOutcome::Staged { review_id } => Ok(ToolOutcome::text(
                format!("write to {path} staged"),
                format!("review {review_id}"),
            )),
        }
    }
}

// --------------------------------------------------------------------------------------
// run_command (process.spawn; program + args) — used by autocode for the verify loop
// --------------------------------------------------------------------------------------

pub struct RunCommand {
    d: ToolDescriptor,
    e: Vec<EffectSpec>,
}
impl RunCommand {
    pub fn new() -> Self {
        Self {
            d: ToolDescriptor::new(
                "run_command",
                "Run a program in the workspace sandbox and return its exit code, stdout, and stderr. Use this to run tests. NEVER claim tests pass without running them here.",
                schema(json!({
                    "type": "object",
                    "properties": {
                        "program": { "type": "string", "description": "executable, e.g. python3" },
                        "args": { "type": "array", "items": { "type": "string" } }
                    },
                    "required": ["program"]
                })),
                empty_schema(),
                "0.1.0",
            ),
            e: vec![EffectSpec::new(
                EffectClass::ProcessSpawn,
                RiskTier::WorkspaceWrite,
                ScopeTemplate::any(),
            )],
        }
    }
}
#[async_trait]
impl Tool for RunCommand {
    fn id(&self) -> ToolId {
        ToolId("run_command".into())
    }
    fn descriptor(&self) -> &ToolDescriptor {
        &self.d
    }
    fn declared_effects(&self) -> &[EffectSpec] {
        &self.e
    }
    async fn call(&self, args: Value, ctx: &dyn ToolCtx) -> Result<ToolOutcome, ToolError> {
        let program = arg_str(&args, "program")?;
        // A malformed argv is a normal, explainable observation the model re-plans on — never a
        // silent drop (which would run the WRONG command and could fake an exit-0 test result).
        let argv: Vec<String> = match parse_command_args(&args) {
            Ok(v) => v,
            Err(e) => return Ok(ToolOutcome::error(e)),
        };
        let mut req = request(
            EffectClass::ProcessSpawn,
            RiskTier::WorkspaceWrite,
            EffectTarget::None,
            Ulid::nil(),
        );
        req.params = json!({ "program": program, "args": argv });
        run_and_format(ctx, req)
    }
}

// --------------------------------------------------------------------------------------
// bash (baseline agent's single tool: an arbitrary shell command)
// --------------------------------------------------------------------------------------

pub struct Bash {
    d: ToolDescriptor,
    e: Vec<EffectSpec>,
}
impl Bash {
    pub fn new() -> Self {
        Self {
            d: ToolDescriptor::new(
                "bash",
                "Run a bash command in the workspace and return exit code, stdout, stderr.",
                schema(json!({
                    "type": "object",
                    "properties": { "command": { "type": "string" } },
                    "required": ["command"]
                })),
                empty_schema(),
                "0.1.0",
            ),
            e: vec![EffectSpec::new(
                EffectClass::ProcessSpawn,
                RiskTier::WorkspaceWrite,
                ScopeTemplate::any(),
            )],
        }
    }
}
#[async_trait]
impl Tool for Bash {
    fn id(&self) -> ToolId {
        ToolId("bash".into())
    }
    fn descriptor(&self) -> &ToolDescriptor {
        &self.d
    }
    fn declared_effects(&self) -> &[EffectSpec] {
        &self.e
    }
    async fn call(&self, args: Value, ctx: &dyn ToolCtx) -> Result<ToolOutcome, ToolError> {
        let command = arg_str(&args, "command")?;
        let mut req = request(
            EffectClass::ProcessSpawn,
            RiskTier::WorkspaceWrite,
            EffectTarget::None,
            Ulid::nil(),
        );
        req.params = json!({ "program": "/bin/bash", "args": ["-lc", command] });
        run_and_format(ctx, req)
    }
}

fn run_and_format(ctx: &dyn ToolCtx, req: EffectRequest) -> Result<ToolOutcome, ToolError> {
    match ctx.emit_effect(req) {
        EffectOutcome::Executed { output } => {
            let exit = output.get("exit").and_then(Value::as_i64).unwrap_or(-1);
            let stdout = output.get("stdout").and_then(Value::as_str).unwrap_or("");
            let stderr = output.get("stderr").and_then(Value::as_str).unwrap_or("");
            let body = format_run_body(exit, stdout, stderr);
            let mut o = ToolOutcome::text(format!("exit {exit}"), body);
            o.is_error = exit != 0;
            Ok(o)
        }
        EffectOutcome::Denied { reason } => Err(ToolError::Denied(reason)),
        EffectOutcome::Staged { review_id } => Ok(ToolOutcome::text(
            "command staged for review",
            format!("review {review_id}"),
        )),
    }
}

/// B4: render a run_command/bash result body. A successful command that produced NO output is
/// shown explicitly as such — an empty `--- stdout ---\n\n--- stderr ---\n` block left models
/// guessing whether the command even ran. Pure over (exit, stdout, stderr) ⇒ unit-testable.
pub fn format_run_body(exit: i64, stdout: &str, stderr: &str) -> String {
    if exit == 0 && stdout.is_empty() && stderr.is_empty() {
        return "exit=0\n(command succeeded with no output)".to_string();
    }
    format!("exit={exit}\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}")
}

// --------------------------------------------------------------------------------------
// propose_plan (effect-FREE task-plan checklist — value is the tool_call event, not a write)
// --------------------------------------------------------------------------------------

pub struct ProposePlan {
    d: ToolDescriptor,
    e: Vec<EffectSpec>,
    work: Work,
}
impl ProposePlan {
    pub fn new(work: Work) -> Self {
        Self {
            d: ToolDescriptor::new(
                "propose_plan",
                "Publish or update a short task-plan checklist the user can watch. Call it BEFORE multi-step work, then again (a new higher `revision`, with step states advanced) as steps complete. Full snapshot each time: send ALL steps every call. This performs no file or command action — it only shows your plan.",
                schema(json!({
                    "type": "object",
                    "properties": {
                        "steps": {
                            "type": "array",
                            "description": "1..=20 steps, full list every call",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "label": { "type": "string", "description": "short step description (≤120 chars)" },
                                    "state": { "type": "string", "enum": ["todo", "doing", "done"], "description": "default todo" }
                                },
                                "required": ["label"]
                            }
                        },
                        "revision": { "type": "integer", "description": "monotonically increasing; bump on every update" }
                    },
                    "required": ["steps", "revision"]
                })),
                empty_schema(),
                "0.1.0",
            ),
            // Effect-FREE: the tool never touches the world; declaring no effects keeps the
            // emission gate satisfied (it emits nothing) and matches the `pure = true` manifest band.
            e: Vec::new(),
            work,
        }
    }
}
#[async_trait]
impl Tool for ProposePlan {
    fn id(&self) -> ToolId {
        ToolId("propose_plan".into())
    }
    fn descriptor(&self) -> &ToolDescriptor {
        &self.d
    }
    fn declared_effects(&self) -> &[EffectSpec] {
        &self.e
    }
    async fn call(&self, args: Value, _ctx: &dyn ToolCtx) -> Result<ToolOutcome, ToolError> {
        let prev = self.work.lock().unwrap().last_plan_revision;
        match validate_plan(&args, prev) {
            Ok(plan) => {
                let rev = plan.get("revision").and_then(Value::as_u64).unwrap_or(0);
                let n = plan
                    .get("steps")
                    .and_then(Value::as_array)
                    .map_or(0, |a| a.len());
                self.work.lock().unwrap().last_plan_revision = Some(rev);
                // The ack is intentionally terse — the rendered plan is the event, not this text.
                Ok(ToolOutcome::text(
                    format!("plan revision {rev} accepted ({n} steps)"),
                    String::new(),
                ))
            }
            // A rejected plan is a normal, explainable observation the model re-plans on — not an
            // error that ends the run, and never a rendered (trusted) plan.
            Err(e) => Ok(ToolOutcome::error(e)),
        }
    }
}

// --------------------------------------------------------------------------------------
// Tool sets per agent profile.
// --------------------------------------------------------------------------------------

/// autocode's full disciplined coding surface.
pub fn coding_tools(work: Work) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(ListFiles::new()),
        Arc::new(ReadFile::new(work.clone())),
        Arc::new(Grep::new()),
        Arc::new(EditFile::new(work.clone())),
        Arc::new(WriteFile::new(work.clone())),
        Arc::new(RunCommand::new()),
        Arc::new(ProposePlan::new(work)),
    ]
}

/// The naive competitor: a single bash tool, no discipline.
pub fn bash_tools() -> Vec<Arc<dyn Tool>> {
    vec![Arc::new(Bash::new())]
}

/// autocode's tools MINUS the edit compiler discipline: read/write whole files + bash. This
/// isolates the value of the *discipline* from the value of the *tools*.
pub fn undisciplined_tools(work: Work) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(ListFiles::new()),
        Arc::new(ReadFile::new(work.clone())),
        Arc::new(WriteFile::new(work)),
        Arc::new(Bash::new()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_args_accept_a_real_argv() {
        // Missing / null / proper array of strings all parse to an honest argv.
        assert_eq!(parse_command_args(&json!({})), Ok(vec![]));
        assert_eq!(parse_command_args(&json!({ "args": null })), Ok(vec![]));
        assert_eq!(
            parse_command_args(&json!({ "args": ["-m", "unittest", "test_solution.py"] })),
            Ok(vec![
                "-m".to_string(),
                "unittest".to_string(),
                "test_solution.py".to_string()
            ])
        );
    }

    #[test]
    fn command_args_reject_stringified_array_instead_of_silent_drop() {
        // The observed small-model failure: argv sent as ONE string that looks like an array.
        // Silently dropping it runs the bare program (`python3` REPL → exit 0 = fake pass);
        // it must instead be refused with the exact right shape in the message.
        let err =
            parse_command_args(&json!({ "args": "[-m, unittest, test_solution.py]" })).unwrap_err();
        assert!(err.contains("array of strings"), "{err}");
        assert!(
            err.contains(r#""args":["-m","unittest","test_solution.py"]"#),
            "{err}"
        );
    }

    #[test]
    fn command_args_reject_non_string_items() {
        // A non-string item must refuse the whole call — filtering it out would run a
        // DIFFERENT command than the model asked for.
        let err = parse_command_args(&json!({ "args": ["-c", 42] })).unwrap_err();
        assert!(err.contains("must be a string"), "{err}");
    }

    #[test]
    fn edit_requires_prior_read() {
        // VC-AC-3.
        assert_eq!(
            compile_edit(false, "let x = 1;", "1", "2"),
            Err(EditError::ReadBeforeEdit)
        );
    }

    #[test]
    fn edit_rejects_ambiguous_anchor() {
        // VC-AC-4: two matches ⇒ refused, never applied to the wrong site.
        assert_eq!(
            compile_edit(true, "a = 1\nb = 1\n", "1", "2"),
            Err(EditError::Ambiguous(2))
        );
    }

    #[test]
    fn edit_rejects_stale_anchor() {
        // VC-AC-5: `old` no longer present ⇒ refused.
        assert_eq!(
            compile_edit(true, "def f(): return 2", "return 1", "return 2"),
            Err(EditError::NotFound)
        );
    }

    #[test]
    fn edit_applies_unique_anchor() {
        assert_eq!(
            compile_edit(true, "def f(): return 1", "return 1", "return 2").unwrap(),
            "def f(): return 2"
        );
    }

    #[test]
    fn edit_rejects_empty_anchor() {
        assert_eq!(
            compile_edit(true, "x", "", "y"),
            Err(EditError::EmptyAnchor)
        );
    }

    #[test]
    fn diff_stat_counts_added_and_removed_lines() {
        // A one-line change reads as one insertion + one deletion (the differing line).
        assert_eq!(diff_stat("a\nb\nc\n", "a\nX\nc\n"), (1, 1));
        // Pure additions to a new/empty file are all insertions.
        assert_eq!(diff_stat("", "one\ntwo\n"), (2, 0));
        // Pure deletions (whole file emptied) are all deletions.
        assert_eq!(diff_stat("one\ntwo\n", ""), (0, 2));
        // Identical content ⇒ no change (trailing newline does not manufacture a line).
        assert_eq!(diff_stat("a\nb", "a\nb\n"), (0, 0));
        // Duplicate lines count by multiset surplus.
        assert_eq!(diff_stat("x\n", "x\nx\nx\n"), (2, 0));
    }

    #[test]
    fn diff_stat_reorder_nets_zero() {
        // Documented imprecision: a pure reorder of identical lines is neither add nor remove.
        assert_eq!(diff_stat("a\nb\n", "b\na\n"), (0, 0));
    }

    #[test]
    fn plan_accepts_valid_snapshot_and_defaults_state() {
        let args = json!({
            "revision": 1,
            "steps": [
                { "label": "read the failing test" },
                { "label": "fix the off-by-one", "state": "doing" },
                { "label": "run tests", "state": "todo" }
            ]
        });
        let plan = validate_plan(&args, None).unwrap();
        assert_eq!(plan["revision"], json!(1));
        let steps = plan["steps"].as_array().unwrap();
        assert_eq!(steps.len(), 3);
        // Omitted state defaults to todo — never invented as done.
        assert_eq!(steps[0]["state"], json!("todo"));
        assert_eq!(steps[1]["state"], json!("doing"));
    }

    #[test]
    fn plan_requires_monotonic_revision() {
        let args = json!({ "revision": 2, "steps": [ { "label": "a" } ] });
        // First plan of a run: any revision accepted.
        assert!(validate_plan(&args, None).is_ok());
        // Strictly greater than the previous ⇒ accepted.
        assert!(validate_plan(&args, Some(1)).is_ok());
        // Equal or stale ⇒ refused (idempotent-replay safety, wave-e/01 §3).
        assert!(validate_plan(&args, Some(2)).is_err());
        assert!(validate_plan(&args, Some(5)).is_err());
    }

    #[test]
    fn plan_rejects_bad_shapes() {
        // Missing revision.
        assert!(validate_plan(&json!({ "steps": [{ "label": "a" }] }), None).is_err());
        // Missing / empty / oversized steps.
        assert!(validate_plan(&json!({ "revision": 1 }), None).is_err());
        assert!(validate_plan(&json!({ "revision": 1, "steps": [] }), None).is_err());
        let many: Vec<Value> = (0..21)
            .map(|i| json!({ "label": format!("s{i}") }))
            .collect();
        assert!(validate_plan(&json!({ "revision": 1, "steps": many }), None).is_err());
        // Step without a label, empty label, >120-char label.
        assert!(validate_plan(&json!({ "revision": 1, "steps": [{}] }), None).is_err());
        assert!(
            validate_plan(&json!({ "revision": 1, "steps": [{ "label": "" }] }), None).is_err()
        );
        let long = "x".repeat(121);
        assert!(
            validate_plan(
                &json!({ "revision": 1, "steps": [{ "label": long }] }),
                None
            )
            .is_err()
        );
        // State outside the closed todo|doing|done vocabulary.
        assert!(
            validate_plan(
                &json!({ "revision": 1, "steps": [{ "label": "a", "state": "blocked" }] }),
                None
            )
            .is_err()
        );
    }

    #[test]
    fn plan_boundary_sizes_accepted() {
        // Exactly 20 steps and a 120-char label are within bounds.
        let mut steps: Vec<Value> = (0..19)
            .map(|i| json!({ "label": format!("s{i}") }))
            .collect();
        steps.push(json!({ "label": "y".repeat(120), "state": "done" }));
        assert!(validate_plan(&json!({ "revision": 1, "steps": steps }), None).is_ok());
    }

    // ---- Cluster 3: whitespace-tolerant edit fallback ----

    #[test]
    fn edit_fuzzy_matches_wrong_leading_indentation() {
        // The dominant small-model failure: the hunk is reproduced with the wrong base indent.
        // Exact match finds nothing; the fuzzy tier locates the unique line and re-indents `new`
        // by the single uniform delta, so the real 8-space indentation is preserved.
        let disk = "def f():\n        return a - b\n";
        let got = compile_edit(true, disk, "return a - b", "return a + b").unwrap();
        assert_eq!(got, "def f():\n        return a + b\n");
    }

    #[test]
    fn edit_fuzzy_tolerates_trailing_whitespace_in_hunk() {
        // Small models often emit a hunk with spurious trailing whitespace that breaks the exact
        // substring match. The fuzzy tier matches under trim() and splices `new` cleanly.
        let disk = "x = 1\nkeep = 2\n";
        let got = compile_edit(true, disk, "x = 1   ", "x = 99").unwrap();
        assert_eq!(got, "x = 99\nkeep = 2\n");
    }

    #[test]
    fn edit_fuzzy_tolerates_crlf_line_ending() {
        // Disk uses CRLF; the model reproduced the two-line hunk with plain LF, so the exact
        // substring match fails at the line boundary. Fuzzy matches the lines under trim().
        let disk = "a = 1\r\nb = 2\r\n";
        let got = compile_edit(true, disk, "a = 1\nb = 2", "a = 1\nb = 99").unwrap();
        assert_eq!(got, "a = 1\nb = 99\n");
    }

    #[test]
    fn edit_fuzzy_multiline_uniform_shift_preserves_relative_structure() {
        // A two-line block indented one level deeper on disk than in the hunk: both lines shift by
        // the same delta, and the relative indentation between them survives.
        let disk = "class C:\n    def g(self):\n        if x:\n            y = 1\n";
        let old = "if x:\n    y = 1";
        let new = "if x:\n    y = 2";
        let got = compile_edit(true, disk, old, new).unwrap();
        assert_eq!(
            got,
            "class C:\n    def g(self):\n        if x:\n            y = 2\n"
        );
    }

    #[test]
    fn edit_fuzzy_refuses_nonuniform_indentation() {
        // Lines shifted by DIFFERENT deltas is not a clean whitespace shift — refuse rather than
        // risk a corrupt splice. (disk line 1 +4, line 2 +8 relative to the hunk.)
        let disk = "    a = 1\n        b = 2\n";
        let old = "a = 1\nb = 2";
        assert_eq!(
            compile_edit(true, disk, old, "a = 1\nb = 3"),
            Err(EditError::NotFound)
        );
    }

    #[test]
    fn edit_fuzzy_refuses_ambiguous_site() {
        // Two whitespace-equal candidate sites ⇒ ambiguous, never applied to a guessed one.
        let disk = "  v = 1\n\n    v = 1\n";
        assert_eq!(
            compile_edit(true, disk, "v = 1", "v = 2"),
            Err(EditError::Ambiguous(2))
        );
    }

    #[test]
    fn edit_file_tracks_per_file_failure_count_in_workstate() {
        let work = new_work();
        let ef = EditFile::new(work.clone());
        let a = PathBuf::from("/ws/a.rs");
        assert_eq!(ef.bump_edit_failure(&a), 1);
        assert_eq!(ef.bump_edit_failure(&a), 2);
        // A different file gets its own independent counter.
        assert_eq!(ef.bump_edit_failure(&PathBuf::from("/ws/b.rs")), 1);
        assert_eq!(work.lock().unwrap().edit_failures.get(&a), Some(&2));
    }

    #[test]
    fn closest_line_hint_points_at_the_nearest_region() {
        let disk = "alpha = 1\nbeta_value = 2\ngamma = 3\n";
        let hint = closest_line_hint(disk, "beta_valeu = 9").unwrap();
        assert!(hint.contains("line is 2"), "{hint}");
        assert!(hint.contains("beta_value = 2"), "{hint}");
        // No overlap at all ⇒ no hint invented.
        assert!(closest_line_hint(disk, "zzz").is_none());
    }

    #[test]
    fn closest_line_hint_includes_verbatim_surrounding_context() {
        // Real file lines carry indentation the trimmed match line loses — the fenced context
        // window must show them verbatim (untrimmed) so the model can copy the real whitespace.
        let disk = "def f():\n    alpha = 1\n    beta_value = 2\n    gamma = 3\n";
        let hint = closest_line_hint(disk, "beta_valeu = 9").unwrap();
        // Up to 3 lines: the line before, the match, the line after.
        assert!(hint.contains("    alpha = 1"), "{hint}");
        assert!(hint.contains("    beta_value = 2"), "{hint}");
        assert!(hint.contains("    gamma = 3"), "{hint}");
        assert!(
            hint.contains("--- file content around line 3 ---"),
            "{hint}"
        );
    }

    #[test]
    fn closest_line_hint_context_window_clamps_at_file_edges() {
        // A match on the very first line has no "line before" to show — the window must clamp
        // rather than panic or underflow.
        let disk = "beta_value = 2\ngamma = 3\n";
        let hint = closest_line_hint(disk, "beta_valeu = 9").unwrap();
        assert!(hint.contains("beta_value = 2"));
        assert!(hint.contains("gamma = 3"));
    }

    #[test]
    fn whole_file_fallback_hint_fires_only_from_second_failure() {
        assert_eq!(whole_file_fallback_hint(0), "");
        assert_eq!(whole_file_fallback_hint(1), "");
        assert!(whole_file_fallback_hint(2).contains("write_file"));
        assert!(whole_file_fallback_hint(3).contains("write_file"));
    }

    // ---- Cluster 2: batched / concatenated tool-call repair ----

    // The exact observed mangled shapes, verbatim from the event logs cited in
    // NATIVE-FAILURE-ANALYSIS.md (`bugfix_export-pagination.events.jsonl` and the `record-roundtrip`
    // sweep log).
    const KNOWN: &[&str] = &[
        "list_files",
        "read_file",
        "grep",
        "edit_file",
        "write_file",
        "run_command",
        "propose_plan",
    ];

    #[test]
    fn detects_concatenated_read_file_name() {
        // 4× (export-pagination) and 5× (record-roundtrip) — both recovered as `read_file`.
        assert_eq!(
            detect_repeated_tool("read_fileread_fileread_fileread_file", KNOWN),
            Some(("read_file".to_string(), 4))
        );
        assert_eq!(
            detect_repeated_tool("read_fileread_fileread_fileread_fileread_file", KNOWN),
            Some(("read_file".to_string(), 5))
        );
        // A normal single call is never flagged.
        assert_eq!(detect_repeated_tool("read_file", KNOWN), None);
        assert_eq!(detect_repeated_tool("edit_file", KNOWN), None);
    }

    #[test]
    fn recovers_concatenated_read_file_arguments() {
        // When the concatenated argument objects survive, split into one clean call per object.
        let args = r#"{"path":"a.py"}{"path":"b.py"}{"path":"c.py"}{"path":"d.py"}"#;
        let parts = split_concatenated_args(args).unwrap();
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[0], r#"{"path":"a.py"}"#);
        assert_eq!(parts[3], r#"{"path":"d.py"}"#);
    }

    #[test]
    fn unrecoverable_batched_call_yields_structured_retry_hint() {
        // The observed effect had `params:null` — the arguments did not parse. Recovery yields
        // nothing, so the call must be rejected with an actionable, retryable instruction (NOT a
        // silent null-param read that blinds the model).
        assert!(split_concatenated_args("").is_none());
        assert!(split_concatenated_args("null").is_none());
        let hint = batched_call_hint("read_fileread_fileread_fileread_file", "read_file", 4);
        assert!(hint.contains("SEPARATE"), "{hint}");
        assert!(hint.contains("one per response"), "{hint}");
        assert!(hint.contains("read_file"), "{hint}");
    }

    #[test]
    fn detects_heterogeneous_concatenated_names() {
        // B3/Fix2: a concatenation of DIFFERENT known tools partitions cleanly.
        assert_eq!(
            detect_concatenated_tools("read_fileedit_file", KNOWN),
            Some(vec!["read_file".to_string(), "edit_file".to_string()])
        );
        assert_eq!(
            detect_concatenated_tools("read_filegrepread_file", KNOWN),
            Some(vec![
                "read_file".to_string(),
                "grep".to_string(),
                "read_file".to_string()
            ])
        );
        // Homogeneous self-repeats also partition (detect_repeated_tool is the narrow view).
        assert_eq!(
            detect_concatenated_tools("read_fileread_file", KNOWN),
            Some(vec!["read_file".to_string(), "read_file".to_string()])
        );
        // A normal single call never partitions into ≥2.
        assert_eq!(detect_concatenated_tools("read_file", KNOWN), None);
        // Residual characters no known tool accounts for → not recoverable.
        assert_eq!(detect_concatenated_tools("read_filexyz", KNOWN), None);
        assert_eq!(
            detect_concatenated_tools("read_fileedit_filejunk", KNOWN),
            None
        );
        // detect_repeated_tool stays homogeneous-only (returns None for heterogeneous).
        assert_eq!(detect_repeated_tool("read_fileedit_file", KNOWN), None);
    }

    #[test]
    fn heterogeneous_concatenation_yields_distinct_hint() {
        // B3/Fix6: the rejection names the distinct calls the model tried to fuse.
        let parts = detect_concatenated_tools("read_fileedit_file", KNOWN).unwrap();
        let hint = concatenated_call_hint("read_fileedit_file", &parts);
        assert!(hint.contains("2 tool calls"), "{hint}");
        assert!(hint.contains("read_file + edit_file"), "{hint}");
        assert!(hint.contains("SEPARATE"), "{hint}");
    }

    #[test]
    fn split_rejects_partial_parse_with_trailing_garbage() {
        // B3/Fix3: 3 valid + trailing garbage must NOT silently truncate to 3 (dropping the
        // model's intended 4th call). Strict parse returns None → caller falls through to the
        // structured retry hint instead of a partial split.
        let partial = r#"{"path":"a.py"}{"path":"b.py"}{"path":"c.py"}{garbage}"#;
        assert!(split_concatenated_args(partial).is_none());
        // Mid-stream garbage likewise rejects the whole blob.
        assert!(split_concatenated_args(r#"{"path":"a.py"}broken{"path":"b.py"}"#).is_none());
        // A clean 4-object blob still splits fine.
        assert_eq!(
            split_concatenated_args(r#"{"path":"a"}{"path":"b"}{"path":"c"}{"path":"d"}"#)
                .unwrap()
                .len(),
            4
        );
    }

    #[test]
    fn path_traversal_refused() {
        let ws = Path::new("/ws");
        assert!(resolve_in_workspace(ws, "../etc/passwd").is_err());
        assert!(resolve_in_workspace(ws, "/etc/passwd").is_err());
        assert_eq!(
            resolve_in_workspace(ws, "src/a.py").unwrap(),
            PathBuf::from("/ws/src/a.py")
        );
    }

    // ---- B4: ACI polish helpers ----

    #[test]
    fn render_line_window_whole_file_when_no_limit() {
        // No limit ⇒ identical to the legacy whole-file numbered render (backward compatible).
        let content = "alpha\nbeta\ngamma";
        let (start, end, body) = render_line_window(content, 1, None);
        assert_eq!(start, 0);
        assert_eq!(end, 3);
        assert_eq!(body, "   1  alpha\n   2  beta\n   3  gamma");
    }

    #[test]
    fn render_line_window_pages_by_offset_and_limit() {
        // B4a: a 5-line file read with offset=2, limit=2 shows lines 2-3 only and the indices
        // let the caller name offset=4 as the next page (no re-read of the whole file).
        let content = "l1\nl2\nl3\nl4\nl5";
        let (start, end, body) = render_line_window(content, 2, Some(2));
        assert_eq!(start, 1);
        assert_eq!(end, 3);
        assert_eq!(body, "   2  l2\n   3  l3");
        // offset past EOF ⇒ empty window, no panic.
        let (s, e, b) = render_line_window(content, 99, Some(5));
        assert_eq!(s, 5);
        assert_eq!(e, 5);
        assert!(b.is_empty());
    }

    #[test]
    fn cap_match_line_bounds_width_char_safe() {
        // B4b: short lines pass through trimmed; long lines cap at the limit + ellipsis.
        assert_eq!(cap_match_line("  hi  ", 200), "hi");
        let long = "x".repeat(500);
        let capped = cap_match_line(&long, 200);
        assert_eq!(capped.chars().count(), 201); // 200 + ellipsis
        assert!(capped.ends_with('…'));
        // Multi-byte safe — a cut never lands inside a multi-byte char.
        let mb = "é".repeat(300); // each é is 2 bytes
        let capped_mb = cap_match_line(&mb, 10);
        assert_eq!(capped_mb.chars().count(), 11);
    }

    #[test]
    fn format_run_body_makes_empty_success_explicit() {
        // B4c: exit 0 + no stdout/stderr → explicit message (was an empty stdout/stderr block).
        assert_eq!(
            format_run_body(0, "", ""),
            "exit=0\n(command succeeded with no output)"
        );
        // Any output, or a non-zero exit, keeps the structured stdout/stderr rendering.
        assert!(format_run_body(0, "ok", "").contains("--- stdout ---"));
        assert!(format_run_body(1, "", "boom").contains("--- stderr ---"));
        assert!(format_run_body(1, "", "boom").contains("exit=1"));
    }
}
