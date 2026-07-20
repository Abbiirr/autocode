# AUTOCODE-01 — Repo Audit & Feature Inventory (first-hand, 2026-07-05)
Both repos cloned and inspected at source level. Every feature below carries a disposition: **ADOPT** (v0, largely as-is in new form) · **ADAPT** (redesigned onto kernel primitives) · **DEFER** (v0.x/v1) · **DROP** (superseded or out of scope).

## 1. autopilot / harness-ide (Rust) — the tool-surface donor

### 1.1 The 51-tool surface (verified from README + source)
| Group | Tools | Disposition |
|---|---|---|
| Files (8) | read_range, read_symbol, list_files, stat_file, edit_file, write_file, move_path, delete_path | **ADOPT** — the token-efficiency thesis ("structural queries replace whole-file reads") is a core autocode differentiator; read_range/read_symbol become the default read path |
| Search (2) | grep (files_with_matches/content/count modes), semantic_search (local TF-IDF, no network) | **ADOPT** |
| Lint/typecheck (3) | run_typecheck, run_linter, lint_diagnostics (cargo/tsc/ruff/mypy/eslint/go auto-detected) | **ADOPT** — feeds the verification loop (doc 03 FR-AC-14) |
| LSP (14) | definition, references, hover, symbols, workspace_symbols, diagnostics, implementation, type_definition, rename, code_action, completion, inlay_hints, call_hierarchy, format — real servers (rust-analyzer/pyright/tsserver/gopls) with regex fallback | **ADOPT** — rename/code_action/format produce edit-CRs → staged hunks, not direct writes |
| Run (5) | run_command (approval-gated, captured), background_process, tail_output, stop_process, list_processes | **ADOPT** run_command v0; **DEFER** background-process quartet to AC-M3 (needs a process registry) |
| Git (10) | status, diff, log, blame, checkpoint, restore_checkpoint, commit, review, push, open_pr | **ADOPT** reads + checkpoint/restore v0; commit/push/open_pr are staged repo-CR effects (push/open_pr = external-egress tier) |
| Browser (2) | browser_navigate, browser_snapshot (read-only, untrusted content) | **DEFER** to a separate extension; keep the untrusted-content framing |
| Session (7) | get_status, get_diff, apply_hunk, discard_hunk, list_threads, request_user_input, request_subagent (read-only subagents) | **ADAPT** — apply/discard_hunk become kernel ReviewObject transitions; request_user_input → kernel ui.prompt effect; request_subagent → kernel session branch with tightened policy |

### 1.2 Non-tool assets
Typed content blocks (text/diff/diagnostic/symbol/command_result/listing/image/resource_link) → **ADAPT** as autocode's ToolOutcome vocabulary + TUI renderers. Read-before-edit guarantee, edit→apply lifecycle, profile + plan-mode gating (proven by 18 integration tests) → **ADOPT** as VC-AC invariants. REPL slash set (/diff /hunks /apply /reject /audit /profile /plan /exec /tool /checkpoint /policy /permissions /mcp) → **ADOPT** (merged set in doc 04). serve / serve-http (bearer auth) / exec headless / tool one-shot / audit tail subcommand pattern → already kernelized (MCP-server mode, headless --json); **DROP** duplicate implementation. Station IDE (activity rail, A/B compare, merge gate, plan mode) → autoide scope, **out of this plan**.

## 2. lowrescoder / AutoCode v1 (Python backend + Rust TUI) — the agent-loop donor

### 2.1 The 44-tool set (verified from agent/tools.py + friends)
Overlapping file/git/LSP/search tools → superseded by the autopilot-lineage surface above. Unique additions and their dispositions:
| Tool(s) | Disposition |
|---|---|
| todo_read, todo_write | **ADOPT** — todo state is a pinned context fragment (kernel compaction contract protects it) |
| create_task, update_task, list_tasks, add_task_dependency | **ADAPT** into the same todo/task fragment family (single task system, not two) |
| spawn/check/list/cancel_subagent | **ADAPT** onto kernel session branches; add autopilot's read-only request_subagent as the safe default |
| memory_read_topic, memory_write_topic, memory_grep_logs, memory_index_show | **ADOPT** — durable topic memory as an autocode context provider + tools (fs-backed, provenance-linked) |
| apply_patch, multi-file edit (multi_edit.py) | **ADAPT** into the edit-CR grammar (one grammar, hunk compiler handles single+multi-file changesets) |
| web_fetch | **ADOPT** as external-egress tool (staged under default profile) |
| ask_user | **ADAPT** → kernel ui.prompt |
| tool_search, clear/list_tool_results (result cache) | **ADOPT** — tool_search enables a large surface without prompt bloat; result-cache eviction integrates with context plan |
| sleep | **ADOPT** (trivial, useful for watch/poll flows) |

### 2.2 Agent subsystems (from src/autocode/agent/, 50+ modules) — the valuable IP
| Subsystem | What it is | Disposition |
|---|---|---|
| pev.py, auto_verify.py, verification.py, verification_profiles.py | Plan-Execute-Verify loop: after edits, auto-run typecheck/lint/tests per profile; failures fold back | **ADOPT** — becomes autocode's Verification Loop (doc 03 FR-AC-14), a headline feature |
| edit_strategy.py, conflict.py, git_aware_staging.py, drift.py | Edit strategies, conflict detection, staging aware of git state, workspace-drift detection | **ADAPT** into the hunk compiler: stale-hunk invalidation + conflict detection on apply |
| plan_artifact.py, /plan, /architect | Plan mode producing a reviewable plan artifact | **ADOPT** — plan = read-only profile + PlanArtifact review object |
| hooks.py | pre/post tool-call + lifecycle hooks | **ADOPT** (manifest-declared, effect-classified — kernel already specs this) |
| recipes.py + recipes/, sop_runner.py, skills.py, strategy_overlays.py | Reusable procedures/instruction packs/strategy overlays | **ADAPT** into one concept: **skills** (prompt packs + optional scripted steps), Goose-recipe-equivalent |
| ralph_loop.py, /loop, watch.py | Continuous autonomous loop; file-watch triggers | **DEFER** to AC-M3 (loop mode with budget ceilings); watch v1 |
| memory.py, memory_fs, durable memory, remote_compaction.py | Durable memory + compaction offload | **ADAPT**: memory→topic provider; remote_compaction **DROP** (kernel compactor role covers it) |
| prompt_cache_keepalive.py | KV-cache prefix stability hack | **DROP** — kernel stable-prefix is the real fix |
| vcr.py, event_recorder.py | Record/replay of runs | **DROP** — kernel replay tiers supersede |
| permission_mode.py, permission_rules.py, approval.py, sandbox.py, policy_router.py, policy_context.py | Approval modes, permission rules, sandboxing | **DROP** implementations, **ADOPT** the mode UX (/mode) mapped onto kernel profiles |
| token_tracker.py, cost_dashboard.py, profiler.py | Cost/latency tracking + dashboard | **ADAPT** → kernel UsageCost events + /cost view |
| entropy.py | Context-quality/entropy signal | **DEFER** — v0.x context-health signal feeding ContextPlan |
| orchestrator.py, delegation.py, team.py | Multi-agent orchestration | **DROP** (P9: sparse subagents only) |
| worktree.py | Git worktree management | **ADOPT** — restore points = kernel checkpoint + worktree pair |
| proactive.py | Proactive suggestions | **DEFER** v1 |
| llmloop.py, loop.py, bus.py, middleware.py, factory.py, identity.py, message_store.py, completion.py | Loop plumbing | **DROP** — kernel Engine supersedes |
| refactor.py, scratch.py, artifact_collector.py | Refactor helpers, scratchpad, artifact collection | scratch **ADOPT** (scratchpad fragment); refactor **ADAPT** into LSP code_action path; artifact_collector **DROP** (kernel artifact store) |

### 2.3 Slash commands (41, verified from app/commands.py)
agents · architect · build · checkpoint · clear · compact · copy · cost · diff · editor · exit · export · fork · freeze · help · index · init · kairos · loop · marketplace · memory · mode · model · new · plan · provider · recipe · repomap · research · resume · review · rollback · sessions · shell · tasks · thinking · tree · tui · undo · verify · watch
→ Merged, deduplicated command set in doc 04 + doc 03 FR-AC-9. **DROP**: marketplace, kairos, tui, editor (TUI concerns now kernel-side), copy/export (kernel session tooling). **DEFER**: research, watch, loop, freeze, index.

### 2.4 Platform assets
Rust TUI UX (queue-while-generating, Ctrl+K palette, multi-stage cancel/steer, frecency history, $EDITOR composer, --attach remote) → queue/steer/palette/history are kernel-TUI features (already specced or trivial adds); **--attach remote backend** validates the kernel App-Server transport (v0.x). Gateway with 9-provider failover + model aliases (coding/fast/thinking/vision/local…) → **ADAPT**: aliases become per-role routing presets in autocode config. Config precedence env>project>global>defaults → matches kernel config layering. 4-layer deterministic-first doctrine → **ADOPT** as routing policy (kernel P6).

## 3. harness-tester & video-editor-harness
Out of autocode scope (auto-rig seed and autoclip seed respectively) — except: harness-tester's coding-scenario corpus **ADOPT** as autocode's first rig suites, and the video harness's closed-grammar discipline is already the kernel Compiler primitive autocode's edit-CR follows.

## 4. Audit summary
The two repos are complementary with almost no wasted overlap: autopilot supplies the **surface** (what the model can touch and how edits stage), lowrescoder supplies the **loop intelligence** (how the agent plans, verifies, remembers, and recovers). autocode v0 = autopilot's surface + lowrescoder's loop, both re-expressed as kernel-native declarations. Nothing in either repo requires a kernel change — confirming the Blueprint Part C boundary.
