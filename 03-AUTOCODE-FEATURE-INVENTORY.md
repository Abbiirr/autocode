# 02 — AUTOCODE Feature Inventory (FR-AC)

Complete feature list, grounded in the real repos (autopilot's 51-tool surface + PLAN_01 guarantees; lowrescoder's TUI/UX/doctrine). Each FR: id · feature · source evidence · priority (v0 = first shipping autocode; v0.x = fast-follow; v1 = later). A feature is Done when: implemented against the kernel public API, its VC (doc 05) passes, no kernel change was required.

## FR-AC-1 — Tool surface (v0 core, full list in doc 04)
File ops, structural reads, search, LSP, lint/typecheck, run, git, session tools — the 51-tool surface re-homed onto kernel effect declarations. *Source: autopilot.* Every tool declares `EffectSpec`s in the manifest; zero undeclared effects (kernel VC-EF-2 enforces).

## FR-AC-2 — Edit pipeline (v0)
Typed `edit-cr` grammar → hunk compiler → staged hunks with accept/reject/**partial-accept** → apply produces hash-linked artifact events. **Read-before-edit + uniqueness** enforced by the compiler (autopilot PLAN_01 §3; rejections explainable, never silent). Stale-hunk invalidation when workspace changed under a staged hunk. Multi-file changesets stage as one reviewable group. *Source: autopilot pending-hunk registry + video-editor-harness compiler pattern.*

## FR-AC-3 — Command pipeline (v0)
`command-plan` grammar with binary allowlist, cwd scoping, arg constraints; auto-approve list for recognized read-only/test runners (per-profile configurable); all execution inside kernel sandbox Tier 0; egress requests surface as cards under Tier 1. **Maker/checker** forced for high-risk argv (`rm`, `sudo`, `git push/commit`). *Source: autopilot approval cards + maker/checker.*

## FR-AC-4 — Context & memory (v0)
- **Repo map**: ranked structural map (symbol references + recency), incremental cache keyed on git state, budget-classed SemiStable fragment. *Source: Aider lesson, adopted.*
- **AGENTS.md / CLAUDE.md project memory**: loaded as pinned StablePrefix fragment; survives compaction by contract. Bidirectional: reads existing files, never rewrites without a staged hunk. *Source: lowrescoder AGENTS.md, autopilot.*
- **Working-set discipline**: only task-relevant files in volatile context; each addition an explicit event with a reason (visible in ContextPlan).
- **Task/todo list**: pinned fragment for long-horizon work; never summarized away.

## FR-AC-5 — Roles & routing (v0 minimal, v0.x full)
v0: single-model operation must work end to end. v0.x: architect/editor split via per-role providers; 4-layer deterministic-first escalation configured per task class; reviewer-subagent pre-screening of staged hunks. *Source: lowrescoder 4-layer model + Aider architect/editor.*

## FR-AC-6 — Subagents (v0.x)
Explorer (read-only recon), reviewer (judges staged hunks), test-runner. Isolated contexts; policy profile **strictly ≤ parent** (kernel enforces via branch + tightened ResolvedPolicy); results fold back as observations; each subagent run is a child session in the tree. *Source: autopilot `request_subagent` (read-only sub-agents), lowrescoder subagents.*

## FR-AC-7 — Sessions & recovery (v0)
Kernel checkpoints paired with git worktree state = **combined restore points**; session-tree forks for exploring alternative approaches; cancellation always leaves workspace in a described state (CancellationExit includes dirty-file list). *Source: autopilot `git_checkpoint`/`git_restore_checkpoint`, kernel checkpoints.*

## FR-AC-8 — TUI & interaction (v0, autocode-contributed surfaces on kernel TUI)
Streaming transcript with **fixed composer**; **type-while-generating** queue; **slash commands** with autocomplete dropdown; arrow-key pickers (`/model` `/provider` `/sessions`); **Ctrl+K palette**; **multi-stage cancel/steer** (Ctrl+C); **Ctrl+E** edit composer in `$EDITOR`; frecency-ranked history; bracketed paste; inline default + altscreen opt-in; `!cmd` inline shell. Review rail: hunks / audit / threads with expandable rows. *Source: lowrescoder TUI + autopilot REPL. Note: the kernel TUI provides transcript/cards/pressure/steering; autocode adds coding slash commands + review-rail renderers only — it cannot restyle permission surfaces.*

## FR-AC-9 — Slash commands (v0)
Core coding set (from autopilot REPL): `/help /diff /hunks /apply /reject /status /audit /profile /plan /exec /tool /checkpoint /model /provider /sessions /policy /permissions /mcp /clear /quit`. Plus lowrescoder's `/model /provider /sessions` pickers. Contributed via kernel `SlashCommand` extension point.

## FR-AC-10 — Hooks (v0.x)
Pre/post tool-call, session start/end hooks (lowrescoder lineage) — manifest-declared, effect-classified like everything else (kernel treats hooks as effects).

## FR-AC-11 — Config (v0)
Precedence env > project `.autocode.yaml` > global `~/.autocode/config.yaml` > defaults (lowrescoder model). Model aliases (coding/fast/thinking/vision/tools/big/local) mapped onto kernel provider/role bindings. `config` subcommands: show / check / path. **All config that affects behavior feeds the kernel's `config_version` content-hash** (the auto-evolve tax — FR-AC obligation).

## FR-AC-12 — Interop (v0.x)
Exposes autocode's tool surface through the kernel's MCP-server mode (policy-granted) — any external harness (Claude Code, Codex, OpenCode) can drive it, exactly as autopilot's `serve` does today. Consumes external MCP servers under kernel SPEC-08 rules. Headless `exec`-style one-shot runs for CI. *Source: autopilot `serve`/`serve-http`/`exec`.*

## FR-AC-13 — Browser (v0.x, read-only)
`browser_navigate`, `browser_snapshot` — read-only, content marked untrusted, never merged into system authority. *Source: autopilot browser tools.* (Full Browser-QA is autoide territory.)

## FR-AC-14 — Plan-Execute-Verify loop (v0, headline feature)
lowrescoder's `pev.py`/`auto_verify.py`/`verification_profiles.py` pattern, adopted as a first-class autocode loop: after an edit changeset applies, **auto-run typecheck/lint/tests per a verification profile**; failures parse into structured `diagnostic` content blocks and fold back as observations, so the model self-corrects without whole-file re-reads. Verification profiles (which checks run for which change class) are config, feeding config_version. This keeps the deterministic layer (compilers/linters/tests) as the source of truth for correctness rather than the model's self-assessment — and structurally blocks the DGM "faked test log" failure mode: a "tests passed" claim without a corresponding `process.spawn` effect + `ToolResult` event is a detected fabrication. *Source: lowrescoder PEV loop + autopilot lint/typecheck feedback + typed content blocks.*

## Priority summary
- **v0 (AC1–AC3 milestone):** FR-AC-1 (core tools), 2, 3, 4, 7, 8, 9, 11, 14
- **v0.x:** FR-AC-5 (full roles), 6, 10, 12, 13
- **v1:** deeper subagent orchestration, custom compilers for other languages, RAG package

## Competitive absorption map
| Source | Absorbed | Lands in |
|---|---|---|
| Aider | repo map, architect/editor, working-set discipline, cache-aware prompts | FR-AC-4, 5 |
| Claude Code | AGENTS/CLAUDE.md memory, subagent isolation, plan-then-act (as optional skill) | FR-AC-4, 6 |
| Codex | sandbox-as-boundary + approval split, worktrees, review pane | FR-AC-2/3/7 via kernel |
| autopilot (yours) | the entire 51-tool surface, hunk registry, maker/checker, audit, MCP serve | FR-AC-1/2/3/12 |
| lowrescoder (yours) | 4-layer ladder, TUI UX, slash commands, config precedence, model aliases | FR-AC-5/8/9/11 |
