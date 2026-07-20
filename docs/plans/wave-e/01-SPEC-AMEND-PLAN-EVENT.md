# spec-amend: TaskPlan event vocabulary

**Target:** kernel event vocabulary (SPEC-02/07), additive only. **Status:** proposal, not yet
filed upstream. **Author surface:** autocode (this cannot be built as a private reach-in per
CLAUDE.md — a kernel capability gap must become a `spec-amend:` PR).

## 1. Motivation

Cursor's task sidebar and Codex's "live task sidebar" are both **step-state lists**:
todo/in-progress/done rows the model checks off as it works, giving a supervisable checklist
over otherwise-opaque agent time (`design/UI-SPEC-V3.md` §10, Codex steal #4).

autocode's Plan rail already exists and is fed by real kernel events — but it renders
`context_plan`, which V3 §10 is explicit is the wrong data: *"HONEST SCOPE: `context_plan` is
the per-turn context-assembly plan (pinned anchors, working-set fragments, evicted+reason,
token count, headroom) — it carries **no** done/in-progress/todo step states, and the rail's
subtitle says so rather than inventing progress markers."* `temp-research/system-capabilities.md`
gap 2 confirms by full-text search of the kernel contract and both protocol docs: *"There is no
separate kernel event for agent task planning."* `07-KERNEL-API-CONTRACT.md` §5 defines
`context_plan` narrowly as a context-assembly artifact of `ContextProvider` fragments — it was
never meant to carry task-step state, and overloading it would break its one job (cache-stable
prefix accounting).

This is a real product gap, not cosmetic: `Shift Tab` "Plan mode" and the task-step rail row in
V3 §14/§10 are both filed `[GAP]` for exactly this reason. Nothing in autocode may fabricate
step states from tool-call counts (P5 honest guarantees only) — the only fix is a real event.

## 2. Proposed event(s)

Add `TaskPlan` to the closed per-turn event vocabulary emitted onto the session's hash-chained
event log, alongside `context_plan`:

```
TaskPlan {
  steps: [ { id: string, label: string, state: "todo" | "doing" | "done" } ],
  revision: u64,       // monotonically increasing per session
}
```

`state` is a **closed 3-value enum** (mirrors the effect model's own closed-vocabulary
discipline, SPEC-04 §2) — no `blocked`/`skipped` in v0; a step that's abandoned is simply
dropped from the next revision's `steps` list, which the client reads as removal, not failure.

**Emission mechanism (kernel-level, not a Tool call):** the turn loop already derives
`model_response`/`usage_cost` from the raw provider response without an intervening Tool
(§7 of the contract). `TaskPlan` follows the same pattern: when a turn's structured model output
includes a plan block (a reserved, low-ceremony field the router requests via provider config,
not a JSON-Schema tool the model must invoke correctly), the turn loop deterministically emits
one `TaskPlan` event. This is deliberately **not** built as an autocode Tool (e.g. a `TodoWrite`-
style tool) because that would fragment the shape per harness/profile and lose the audit
uniformity `context_plan` already has — the whole point is one canonical event every renderer
can trust, the same argument that already justifies `context_plan`, `review_proposed`, and
`usage_cost` living in the kernel rather than as tool side-channels.

**Why this belongs in the kernel and not autocode-only (P1 check):** a task-step plan is a
generic agentic-loop concept — any kernel extension with a multi-step turn loop benefits, not
just a coding harness. It carries no filesystem/repo/diff concepts (P1's "the kernel must never
learn what a repo is" is untouched — `label` is an opaque string). No new Effect class is
introduced; `TaskPlan` is informational, not routed through the EffectBroker, exactly like
`context_plan` today (10 effect classes stay closed, SPEC-04 unaffected).

## 3. Chain/sequencing semantics

- **Full snapshot per event, not a delta.** Each `TaskPlan` carries the complete current
  `steps` list, matching `context_plan`'s own full-snapshot-per-turn convention — avoids a
  client ever needing to reconcile partial patches out of order.
- **`revision`** is monotonically increasing per session (not per turn — a plan can be updated
  mid-turn via `model_chunk`-style incremental turns). A client discards any `TaskPlan` whose
  `revision` is ≤ the last one it applied — cheap idempotent-replay safety.
- **Ordering is inherited for free** from the envelope's kernel-assigned `seq` (hash-chained,
  append-only, SPEC-02/07) — no new ordering primitive needed; `revision` is a convenience
  guard against a client re-applying an older snapshot after a resync, not a replacement for
  `seq`.
- **Correlation:** no `correlation_id` is needed (unlike `model_chunk`↔`model_request`) because
  each `TaskPlan` is self-sufficient and full-snapshot; a client only ever needs the latest one.

## 4. Backward compatibility

- **Purely additive.** `IDE/PROTOCOL.md`'s enumerated event-type list gains one member;
  existing types (`turn_started` … `turn_completed`) are unchanged. Precedent: `model_chunk`
  was added the same way for token streaming (PROTOCOL.md "v0 ceilings," now shipped) — an
  additive event type is a proven, low-risk expansion pattern in this system.
- **Old clients degrade safely.** Every reducer in this codebase already tolerates unknown
  event types (`turn_started`/`model_request` are "not handled" by the native client today with
  no crash, per `system-capabilities.md` §D) — a client that predates this amendment simply
  never renders a `TaskPlan` row, same as today's Plan rail before this lands.
- **No effect/policy surface change.** `EffectSpec`, `Band`, `manifest.toml` schema — untouched.
  No new `requires_user_approval` decision exists because `TaskPlan` is never staged for review.
- **`config_version` impact:** if eliciting the plan requires a prompt addition (instructing the
  model how to emit plan blocks), that prompt change legitimately bumps `config_version`
  (SPEC-02/07 §7) — correct and desired, not a side effect to suppress.

## 5. How autocode consumes it (Plan rail)

The existing Plan rail (`render_plan_rail`) gains a second sub-panel, kept visually and
semantically distinct from the `context_plan` panel (never merged into one list — conflating
"what's in context" with "what's been done" is the exact honesty failure V3 §10 already warns
against): a todo/doing/done checklist keyed by `steps[].id`, cheaply diffed against the last
`revision` so unrelated re-renders don't thrash. `doing` rows get the same pulse treatment as a
running tool row (§3.1 convention) so the two "something is in flight" signals read consistently.

## 6. What stays honest when a model emits no plan

The `TaskPlan` sub-panel **does not render at all** in that case — no synthesized steps from
tool-call counts, no placeholder skeleton implying a plan exists. This is the project's stated
"0 = omit, don't fake" rule (`design/UI-SPEC-V3.md` line 17-18) applied literally. This is the
**expected common case**, not an edge case: CLAUDE.md requires testing every feature against a
~14B local model, and small local models are far less reliable at consistently emitting
structured plan blocks than a frontier model. The amendment must not make plan quality a
correctness dependency — the rest of the harness (tool cards, diffs, checkpoints) already works
with zero plan events, so eliciting a plan is a best-effort enrichment, never a requirement the
turn loop enforces or fabricates around.

## 6b. Interim compatibility: the `propose_plan` tool bridge (shipped 2026-07-13)

Until this amendment is filed and lands, autocode ships the t3code-style proposed-plan protocol as
an **effect-free extension tool**, `propose_plan` (`src/tools.rs`, declared `pure = true` in
`manifest.toml`) — deliberately NOT a kernel reach-in. It accepts exactly this document's shape
(`steps[{label, state: todo|doing|done}]` + monotonic `revision`, full snapshot per call, closed
3-state vocabulary, stale revision refused) via a pure validator, and the accepted snapshot rides
the serve bridge's enriched `tool_result` payload (`plan: {revision, steps}`) to the IDE, which
renders the Plan rail's TASK PLAN checklist from it. §6's honesty rule is kept literally: no call ⇒
no section.

**Migration when the kernel event lands is a parse-source swap, nothing else:** the IDE reducer
already carries a `task_plan` event arm reading the same `{revision, steps}` shape this document
specifies, sharing the parser and the latest-revision-wins guard with the tool_result path. The
tool (and its prompt nudge) then retire; the validator becomes the event's shape check. One
capability the tool bridge cannot deliver — and the amendment does — is **replay**: the raw kernel
chain stores only the tool_call's args digest, so `session.events` replays of tool-bridge sessions
carry no plan; the canonical event puts the snapshot on the chain itself.

## 7. Acceptance (for whichever party lands each half)

- **Kernel-side:** `revision` strictly increases within a session; a `TaskPlan` with a stale
  revision is never delivered out of order relative to a newer one already sent (property test,
  reuses the discipline of kernel VC-CX-5-style compaction proofs).
- **autocode-side (new VC-AC-16):** Plan rail renders real `TaskPlan` steps when present and
  renders nothing (not a fabricated skeleton) when absent — conformance test, extends the
  existing "0 = omit, don't fake" test family.
