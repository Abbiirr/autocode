# Case study: "40,099 tokens for a hello" — conversational turns in a coding harness

**Date:** 2026-08-10 · **Component:** interactive TUI (`src/tui/`) driving the coding agent
(`src/agent.rs`) · **Status:** fix queued (see "Resolution"), gate mechanisms working as designed.

## The observed transcript

Bare `autocode` launched from the user's **home directory** (`C:\Users\abirh`), model alias
`coding`, prompt: `hello`.

```
› hello
  ● list_files  [4000 lines]
Hello! How can I help you today?
  · retry (ModelFault): apply-gate: turn ended with no applied edit — nudging to apply (1/2)
  ● list_files  [4000 lines]
The task requires no code change.
  · retry (ModelFault): apply-gate: turn ended with no applied edit — nudging to apply (2/2)
The task requires no code change.
  · 12.6s · 5 rounds · 2 tool calls · 0 edits · 40099 tokens · no verify signal
```

Gateway, streaming, tool execution, accounting: all correct. The waste is real, and it is a
*framing* problem, not a component defect.

## Root-cause chain (three mechanisms, each correct in isolation)

1. **The system prompt mandates exploration.** `prompts::AUTOCODE_SYSTEM` step 1 is literally
   "PLAN: inspect the repo with list_files / grep / read_file until you know the exact fix."
   Every TUI turn is framed as a coding task, so the model *obediently* listed the repo for a
   greeting. The model was not being dumb; it was following instructions.
2. **The apply-gate treats a no-edit turn as a stall.** The PEV loop's apply-gate
   (`agent.rs`, `APPLY_NUDGE`) exists because weak models routinely *say* "done" without
   applying an edit — nudging them to apply is measured benchmark lift. For a turn where no
   edit was ever intended, it re-ran the task twice ("no applied edit → retry"), and each
   retry re-explored: a second 4,000-line listing.
3. **The workspace was a home directory.** `list_files` returned the 4,000-line cap (the cap
   *worked*), but 4,000 lines of `AppData` noise became the model's context — twice — and
   each of the 5 rounds re-sends the growing transcript. Token accounting sums honest
   per-round `usage`: ≈2k → ≈12k → ≈12k → ≈14k ⇒ **40,099**.

## Why the harness does not "just know" the listing was unnecessary

The kernel bands tool calls for **safety** (classify → direct/staged/denied), never for
*usefulness* — second-guessing which tool calls a model "really needs" would be the harness
silently editorializing the run, the exact opposite of the honesty contract (every event on
the chain is what actually happened, and the model's calls are its own). The efficiency levers
the harness *does* own all functioned: the listing cap, tool-observation eviction, the bounded
repo map, honest usage accounting. What misfired is that **the TUI reused task framing for
turns that are not tasks.**

## Resolution

Interactive-session turns get chat-appropriate framing; `autocode run` and the bench keep the
measured discipline unchanged:

- **No apply/verify nudges for conversational turns** — the TUI marks its turns so a turn
  ending in prose with zero proposed edits is an *answer*, not a `ModelFault` (agent-side
  flag; the gate stays fully armed for `run`/bench).
- **A TUI-only system addendum** (via the existing `augment_system` machinery, so the
  benchmarked `AUTOCODE_SYSTEM` text is untouched): if the user's message is conversational
  or answerable without repo changes, answer directly without tools.

Expected effect on the same input: 1 round, 0 tool calls, a few hundred tokens.

## Workarounds until the fix ships

- Launch from a real project (`cd <repo> && autocode`), not a home directory — the first-turn
  context becomes a bounded repo map instead of 4,000 lines of profile noise.
- Give it tasks, not greetings; the machinery is priced for tasks.

## What this scenario is evidence *for*

Every number above came off the hash-chained event log — rounds, tool calls, per-round usage,
the absent verify signal. A harness that could not account for its own waste would just feel
"slow"; this one hands you the itemized bill. That property is why the diagnosis took minutes.
