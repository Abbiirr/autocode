# 04 — AUTOCODE Context, Memory & Intelligence

## 1. Repo map (context provider, SemiStable)
Compact ranked structural map of the repo. Ranking: symbol reference count + recency of edit. Incrementally cached, cache key = git state (HEAD + dirty set), so refresh is cheap. Budget-classed so it never crowds the working set. Emitted as a kernel `Fragment{source: Extension(autocode), cache_stability: SemiStable, budget_class: Elastic}`. *Aider-validated technique.*

## 2. AGENTS.md / CLAUDE.md project memory (context provider, StablePrefix, Pin)
Loaded as a pinned stable-prefix fragment so project conventions survive compaction by contract (kernel compaction guarantees pins are never summarized away, SPEC-06). Bidirectional compatibility: autocode reads existing AGENTS.md/CLAUDE.md, and never rewrites them except through a staged hunk the user approves. *lowrescoder + Claude Code lineage.*

## 3. Working-set discipline (context provider, Volatile)
Only task-relevant files enter volatile context. Each addition/removal is an explicit event with a stated reason, surfaced in the kernel's per-turn ContextPlan event — making the working set inspectable, a strict upgrade over implicit context management. *Aider lesson.*

## 4. Task/todo state (context provider, Pin)
Long-horizon tasks maintain a todo list as a pinned fragment; never summarized away; updated via events. Enables multi-session coherence on large tasks (e.g. your ICCMS-scale work).

## 5. The four-layer deterministic-first ladder (routing policy, P6)
lowrescoder's core doctrine, realized as kernel routing configuration rather than hard architecture:

| Layer | autocode realization | Tokens | Latency |
|---|---|---|---|
| L1 Deterministic | tree-sitter parse + LSP tools (14) as direct-safe reads; symbols/refs/diagnostics | 0 | <50ms |
| L2 Retrieval | repo map + `semantic_search` (TF-IDF, no network) as context providers | 0 | 100-500ms |
| L3 Constrained | optional small-model role emitting grammar-constrained `edit-cr` proposals | 500-2000 | 500ms-2s |
| L4 Reasoning | planner/frontier role for genuine reasoning | 2000-8000 | 5-30s |

**Always try the cheapest layer first, escalate only when needed.** The kernel Router (per-role providers) + context routing express this as policy. Every layer decision lands in the ContextPlan event — inspectable, unlike lowrescoder where the ladder was implicit.

## 6. Architect/editor split
Planner role (reasoning-strong) plans and consumes L1/L2 evidence; editor role (cheap/fast) emits typed `edit-cr`. Optional judge/reviewer role pre-screens staged hunks. All per-role Router config — no kernel change. *Aider architect/editor, validated.*

## 7. Diagnostics feedback loop
Lint/typecheck/test output parsed into structured `diagnostic` content blocks and folded back as observations. The model self-corrects from structured diagnostics without whole-file re-reads — token-efficient, and it keeps the deterministic layer (compilers/linters) as the source of truth for correctness, not the model's self-assessment (this also structurally blocks the DGM "faked test log" failure — a "tests passed" claim without a corresponding process.spawn effect + ToolResult is a detected fabrication).

## 8. Model aliases (lowrescoder)
`coding` (default) / `fast` / `thinking` / `vision` / `tools` / `big` / `local` — mapped onto kernel provider + role bindings, so `/model thinking` rebinds the planner role to a reasoning model, `/model fast` to a low-latency one. Config-driven, feeds config_version.
