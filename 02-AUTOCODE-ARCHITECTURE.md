# 01 — AUTOCODE Architecture

## 1. Composition on the kernel

```mermaid
flowchart TB
    subgraph autocode
        T[Tools<br/>files·search·lsp·lint·run·git·browser·session]
        CP[Context providers<br/>repo map · AGENTS memory · working set · todo]
        CO[Compilers<br/>edit→hunk · command-plan→card · repo-op→card]
        RO[Review renderers<br/>hunk · command card · egress card]
        PS[Prompts/skills<br/>coding system prompts · slash commands · subagent roles]
        HK[Hooks<br/>pre/post tool · session lifecycle]
    end
    subgraph kernel [auto kernel — public trait surface only]
        E[Tool · Compiler · ReviewObject · ContextProvider · Provider · Extension traits]
        EF[EffectBroker + PolicyEngine + SandboxAdapter]
        EV[EventSink · SessionStore · Assembler · Router]
    end
    autocode -- manifest declares --> E
    E --> EF
    E --> EV
    EF -. authority, banding, sandbox .-> autocode
```

autocode ships as one extension package (manifest + trait impls). It links `auto-ext` + the trait crates, never `auto-core` internals (CI-enforced, VC-XT-4).

## 2. Trust mapping — the proposer/compiler pattern applied to code

The model never writes files or runs shell directly. It emits typed proposals; compilers validate; policy bands; review objects gate.

| Coding action | Typed proposal (closed grammar) | Compiler / validator | Review object | Band under `workspace-write` |
|---|---|---|---|---|
| File edit | `edit-cr` (path, anchor, old→new) | hunk compiler: read-before-edit + uniqueness + encoding/range check | **staged hunk** | staged |
| Multi-file change | `edit-cr[]` | hunk compiler, grouped | **hunk group** (one review) | staged |
| Shell command | `command-plan` (argv, cwd) | command validator: binary allowlist, cwd scope, arg constraints | **command card** | staged; direct-safe for allowlisted read-only/test runners |
| Repo mutation (commit, branch, worktree, push, PR) | `repo-op` | repo compiler | **repo card** | staged; push/commit force maker/checker |
| Read/grep/symbol/semantic search | tool call | — | — | direct-safe (workspace scope) |
| Test/lint/typecheck | `command-plan` | validator (known runners) | auto-approvable card | direct-safe by profile config |
| Package install / network fetch | `egress-request` | — | **egress card** | staged (Tier-1 allowlist) |
| Browser navigate/snapshot | tool call (read-only) | content marked untrusted | — | direct-safe read; content never system-authority |

Under `read-only`, every mutating action is `PolicyDenied` with a reason folded back as an observation. Under `danger-full-access`, staging collapses to direct execution — still fully traced. This is the kernel's three-band model (SPEC-03/04); autocode only supplies the grammars, compilers, and renderers.

## 3. The four intelligence layers as routing policy (P6, from lowrescoder)

autocode configures the kernel's per-role Router + context routing to realize lowrescoder's escalation ladder as **policy, not architecture**:

| Layer | Mechanism in autocode | Cost | When |
|---|---|---|---|
| L1 Deterministic | tree-sitter + LSP tools as **direct-safe reads**; symbols/refs/diagnostics served with 0 tokens | <50ms, 0 tok | always first |
| L2 Retrieval | repo map + `semantic_search` (TF-IDF, no network) as context providers | 100-500ms, 0 tok | before model reasoning |
| L3 Constrained | optional small-model role for structured edits (grammar-constrained proposals) | 500ms-2s | when a typed proposal suffices |
| L4 Reasoning | frontier/planner role for real reasoning | 5-30s | escalate only when needed |

The kernel's ContextPlan event makes each turn's layer decisions inspectable — a strict upgrade over lowrescoder, where the ladder was implicit.

## 4. Architect/editor split (Aider lesson) via kernel roles
`planner` role (reasoning-strong) produces the plan and reads evidence via L1/L2 tools; `executor`/`editor` role (cheaper/faster) emits typed `edit-cr` proposals. Pure Router configuration — no kernel change. `judge`/reviewer role optionally pre-screens staged hunks before human review.

## 5. One coding turn, end to end
1. "fix the failing auth test" → input event.
2. ContextPlan: AGENTS.md pinned, repo map semi-stable, failing test + auth module pulled into working set (each addition an event with a reason).
3. Planner role plans; L1 tools (`lsp_references`, tree-sitter symbols, `grep`) gather evidence as direct-safe reads.
4. Editor role emits `edit-cr` → hunk compiler validates (read-before-edit, uniqueness) → **staged hunks** render in TUI.
5. Model proposes `command-plan: pytest tests/auth` → validator recognizes a known runner → auto-approvable card executes in sandbox → result folds back.
6. Human (or reviewer subagent) accepts hunks → apply events (hash-linked artifacts) → checkpoint (kernel checkpoint + git worktree state = combined restore point).
7. Trace replays T1 whole, T2 for LSP+compiler steps, T3 for model steps.

## 6. What autocode must NOT do
No kernel edits, no private-API reach-ins, no policy grants, no bespoke session storage, no separate audit trail, no separate trust logic. Needing a missing capability ⇒ kernel spec amendment, never a bypass.
