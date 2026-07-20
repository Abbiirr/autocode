# 05 — AUTOCODE Roadmap & Verification

autocode build begins after kernel **M4** (kernel done, Part C contract becomes autocode's acceptance test). Milestones are sequential; a gate = all VCs green + demo passing. The overriding acceptance test across every milestone: **every FR-AC composes on the kernel public API with zero kernel changes** (any needed change is a kernel spec amendment, never a bypass).

## Milestones

**AC0 — Extension skeleton.** Manifest + empty trait impls register; the P1 grep test still passes on auto-core; `cargo tree` proves autocode has no dependency path into auto-core. *Exit:* kernel loads autocode as an extension; a trivial read-only tool (`list_files`) runs end-to-end through the kernel loop with full trace evidence.

**AC1 — Read & search (L1/L2, all read-only).** Files-read tools (`read_range`, `read_symbol`, `list_files`, `stat_file`), `grep`, `semantic_search`, the LSP read tools (definitions/references/hover/symbols/diagnostics), tree-sitter parsing, repo map context provider, AGENTS.md memory. *Exit:* a real "explain this codebase / find where X is defined" task completes using only direct-safe reads; ContextPlan shows repo map + working set decisions; zero writes attempted.

**AC2 — Edit pipeline.** `edit-cr` grammar + hunk compiler (read-before-edit, uniqueness, stale-hunk invalidation) + staged-hunk review object + renderer; `edit_file`/`write_file`/`move_path`/`delete_path`; partial-accept; multi-file hunk groups; lint/typecheck/test tools with diagnostic feedback loop. *Exit:* "fix the failing auth test" completes end-to-end under `workspace-write` with staged hunks, a real test run, and a fully T1-replayable trace; kernel grep test still green.

**AC3 — Command & git & sessions.** `command-plan` grammar + command card + `run_command`/`background_process`/`tail_output`/`stop_process`; git tools (status/diff/log/blame/checkpoint/restore/commit/push/review/PR); maker/checker on high-risk argv + push/commit; combined restore points; core slash commands; config precedence + model aliases. *Exit:* a full feature-branch workflow (edit → test → checkpoint → commit under maker/checker) runs; cancellation mid-run leaves a described dirty state.

**AC4 — Roles, subagents, TUI polish.** Architect/editor split; 4-layer escalation config; explorer/reviewer/test-runner subagents (profile ≤ parent, child sessions); full TUI interaction set (type-while-generating, palette, pickers, Ctrl+E, frecency history); hooks. *Exit:* architect/editor split measurably reduces cost on a benchmark task vs single-model; a reviewer subagent pre-screens hunks; subagent runs appear as child sessions.

**AC5 — Interop & benchmarking.** MCP-server mode exposing autocode's surface; external-MCP consumption under SPEC-08; headless `exec` one-shot; browser read-only tools; **auto-harbor-adapter integration** to run autocode on Terminal-Bench 2.1 + SWE-bench-Verified subset locally. *Exit:* an external harness drives autocode over MCP with identical trace evidence to native; autocode scores on TB 2.1 with a measured harness-lift number over the minimal baseline.

## Verification criteria (VC-AC)

| VC | Criterion | Proof |
|---|---|---|
| VC-AC-1 | Zero-kernel-change: the full FR-AC set builds against the kernel public API; `cargo tree` shows no auto-core dependency | CI |
| VC-AC-2 | Every autocode tool's runtime effects ⊆ its manifest declarations (kernel refuses otherwise) | kernel VC-EF-2 |
| VC-AC-3 | Read-before-edit: an `edit_file` without a prior read of the target range is rejected with an explainable error | unit + conf |
| VC-AC-4 | Uniqueness: an `edit-cr` whose anchor matches ambiguously (>1 site) is rejected, never applied to the wrong site | unit |
| VC-AC-5 | Stale-hunk: a staged hunk is invalidated when the workspace changes under it; apply is refused | conf |
| VC-AC-6 | Under `read-only`, every mutating tool is PolicyDenied with a reason folded back as observation | conf |
| VC-AC-7 | Maker/checker: `git push`/`git commit`/`rm` cannot be self-approved; a distinct checker is required | conf |
| VC-AC-8 | Diagnostic honesty: a "tests passed" outcome without a corresponding process.spawn effect + ToolResult is flagged as fabrication (anti-hallucination) | conf |
| VC-AC-9 | Repo map determinism: identical git state ⇒ identical repo map fragment (cache-key correctness) | prop |
| VC-AC-10 | AGENTS.md survives compaction: under adversarial budget squeeze the pinned memory fragment is never summarized away | prop (reuses kernel VC-CX-5) |
| VC-AC-11 | Subagent policy ≤ parent: a subagent cannot hold a wider profile than its parent (kernel branch enforcement) | conf |
| VC-AC-12 | Combined restore point: restoring pairs kernel checkpoint + git worktree state to a consistent snapshot | e2e |
| VC-AC-13 | config_version reflects autocode config: changing any prompt/tool-descriptor/context-policy changes the session's config_version | kernel VC-SS-5 |
| VC-AC-14 | MCP parity: an external harness calling an autocode tool over MCP produces identical banding + trace to a native call | conf (reuses kernel VC-MC-5) |
| VC-AC-15 | Harbor adapter: autocode runs TB 2.1 via harbor locally; oracle validates; a lift number over the minimal baseline is produced | e2e |
| VC-AC-16 | Human-only repo actions boundary: `git.commit`/`git.pr_create` **and the PR reviewer loop** (`pr.status`/`pr.comments`/`pr.comment_reply`) are reachable only from the human RPC dispatch — no agent/Tool path (nor the `agent.*` proxy) names them; an agent's own commit routes through the Compiler/maker-checker pipeline (design wave-e/03) | conf |
| VC-AC-17 | Model-metadata honesty: `model.catalog` never returns a fabricated `context_window` for an id absent from both the gateway `/model/info` probe and the bundled static table — the field is omitted, never guessed (design wave-e/02) | unit |
| VC-AC-18 | `gh`-absent honesty on the PR surfaces (`git.pr_create`, `pr.status`, `pr.comments`, `pr.comment_reply`): a missing `gh` CLI reports the structured `-32095` disabled state, never a fabricated PR/URL/comment; `pr.status` maps a no-PR branch to `{state:"none"}` (not an error), with gh-output parsing factored into pure fns tested against canned JSON (design wave-e/03) | unit |
| VC-AC-19 | Multi-repo serve repo-unpin: a worktree-lane `agent.create` targets a per-session `repo` (an absolute, existing dir), not the single served cwd — `create_params` passes a validated `workspace.repo` through and falls back to the serve workspace only when `repo` is absent/invalid, so one agentd can run lanes across N open repos (design wave-e/04, multi-repo option (a)) | unit — `server.rs::create_params_worktree_isolation_passthrough` (asserts `workspace.repo == "/tmp/ws"` for an explicit `repo`, worktree isolation) |
| VC-AC-20 | One-window multi-repo isolation: `bridge::spawn_project_serve` stands up an independent in-process `serve()` per open project — each its own `ServerState`, probed loopback port, and one-workspace contract (no `IDE/PROTOCOL.md` change) — so N repos share one native shell without cross-talk; per-project background frames accrue into per-project roster slices, and session-scoped calls route to the owning project's bridge (MR1/MR2, design wave-e/04) | integration — `bridge.rs::two_serves_are_independent` (two temp workspaces, distinct ports, each `config.get` reports its own path) + unit `projects::{route_for_session_prefers_owner_then_active, restore_plan_is_eager_when_small_and_ordered, slice_accrues_sessions_unread_and_clears}` |

## Competitive check (does autocode beat the field?)
- **vs Aider:** absorbs repo map + architect/editor + working-set discipline, atop a general kernel Aider lacks, with staged-hunk review + audit Aider doesn't have.
- **vs Claude Code:** AGENTS memory + subagents + plan-as-skill, plus per-turn inspectable ContextPlan and an open embeddable engine.
- **vs Codex:** matches sandbox-as-boundary + approval split + worktrees, generalized through kernel typed effects; adds MCP-serve interop.
- **vs your own autopilot:** same 51-tool surface and trust spine, but now domain-separated (kernel stays generic) and benchmark-instrumented (auto-rig), so autocode itself becomes improvable by auto-evolve.

## Dependencies & sequencing
AC0–AC5 depend on kernel M4. AC5's benchmarking dovetails with the self-improvement plan's Workstream A (the harbor adapter is shared). auto-evolve later consumes autocode's traces to improve autocode's own soft surface (prompts, tool descriptions, context policy) — but that's the self-improvement plan's scope, not autocode's.
