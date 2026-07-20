# AUTOCODE — Build Plan Overview
**Scope:** `autocode`, the coding harness built as the first extension on the `auto` kernel. Architecture + HLD + feature inventory + build plan. No kernel changes permitted — if a feature needs one, it's a boundary bug fixed by kernel spec amendment (SPEC process), not a private hole. This doc set is the counterpart to the kernel build package; it consumes the kernel's public trait surface only.

## Reading order
| Doc | Title | Purpose |
|---|---|---|
| 00 | Overview (this) | Thesis, source-repo evidence, doc map, non-goals |
| 01 | Repo Audit | First-hand audit of autopilot + lowrescoder with per-feature ADOPT/ADAPT/DEFER/DROP dispositions |
| 02 | Architecture | How autocode composes on kernel primitives; trust mapping; turn walkthrough |
| 03 | Feature Inventory | The complete FR-AC feature list, grounded in the real repos, grouped and prioritized |
| 04 | Tool Surface | The concrete tool catalog (the 51-tool surface, re-homed onto kernel effects) |
| 05 | Context, Memory & Intelligence | Repo map, 4-layer deterministic-first ladder, AGENTS memory, working set |
| 06 | Roadmap & Verification | Milestones AC0–AC5, exit gates, verification criteria, competitive check |

## Thesis
autocode turns the domain-agnostic kernel into a Claude-Code / Codex-class coding harness by contributing tools (with declared effects), context providers, compilers (edit→hunk, command-plan→card), review renderers, coding prompts/skills, slash commands, and hooks — all through the kernel's extension API. The kernel never learns what a repo is (P1). Every edit is a staged hunk, every command a card, every run sandbox-scoped, the whole session one event stream.

## Source-repo evidence (what we're building from — verified 2026-07-05)
- **`autopilot` / harness-ide** — the proven coding surface to re-home. One Rust binary, several frontends over a shared engine (workspace + policy compiler + pending-hunk registry + audit log + session record). Ships a **51-tool surface** (Files 8, Search 2, Lint/typecheck 3, LSP 14, Run 5, Git 10, Browser 2, Session 7), typed content blocks (text/diff/diagnostic/symbol/command_result/listing/image/resource_link), policy compiler with read-before-edit + uniqueness enforcement, pending-hunk registry, `read-only`/`workspace-write`/`danger-full-access` profiles, approval cards, hash-chained audit, opt-in bwrap sandbox, maker/checker for high-risk actions. **This is autocode's tool surface, minus the IDE (→ autoide).** Slash commands and PLAN_01 §2–§6 guarantees (read-before-edit, uniqueness, profile+plan-mode gating, edit→apply lifecycle) are the acceptance behaviors.
- **`lowrescoder` / AutoCode** — the UX + doctrine to inherit. Rust TUI (crossterm/ratatui/tokio) + Python backend over JSON-RPC 2.0; **4-layer intelligence model** (L1 deterministic tree-sitter/LSP <50ms 0 tokens → L2 retrieval/embeddings → L3 constrained 1.5B → L4 full reasoning 8B), always tries cheapest layer first. TUI features: streaming with fixed composer, type-while-generating queue, slash autocomplete, arrow-key pickers (/model /provider /sessions), Ctrl+K palette, multi-stage cancel/steer, Ctrl+E edit-in-$EDITOR, frecency history, bracketed paste, inline default + altscreen opt-in. Config precedence: env > project `.autocode.yaml` > global `~/.autocode/config.yaml` > defaults. Model aliases (coding/fast/thinking/vision/tools/big/local). **These become autocode capabilities, never kernel assumptions.**
- **`video-editor-harness`** — proves the proposer/compiler pattern that autocode reuses for edits (the pattern is already promoted to the kernel `Compiler` primitive).
- **`harness-tester`** — becomes `auto-rig`; autocode is a primary consumer of its scenarios (coding benchmarks).

## Non-goals (autocode v0)
Desktop IDE (→ autoide), GPU editor, multi-cursor, debugger, PTY terminal panel (those are autoide/Station), browser QA beyond read-only snapshot, vector-DB RAG by default, macOS/Windows, self-improvement (→ auto-evolve consuming autocode traces).
