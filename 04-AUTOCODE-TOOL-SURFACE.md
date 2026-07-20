# 03 — AUTOCODE Tool Surface

The 51-tool surface from autopilot, re-homed onto kernel effect declarations. Token-efficient by design: structural queries replace whole-file reads. Each tool declares its `EffectSpec` (class, tier, scope) in the manifest; the kernel EffectBroker enforces at emission. Typed content blocks (`text`, `diff`, `diagnostic`, `symbol`, `command_result`, `listing`, `image`, `resource_link`) render in MCP and TUI identically.

## Files (8)
| Tool | Effect | Tier | Notes |
|---|---|---|---|
| `read_range` | fs.read | read-only | line-range read |
| `read_symbol` | fs.read | read-only | symbol-scoped read (structural) |
| `list_files` | fs.read | read-only | listing block |
| `stat_file` | fs.read | read-only | metadata |
| `edit_file` | fs.write | workspace-write | **via edit-cr compiler → staged hunk**; read-before-edit + uniqueness |
| `write_file` | fs.write | workspace-write | full-file write via hunk (new files) |
| `move_path` | fs.write | workspace-write | staged |
| `delete_path` | fs.write | workspace-write | staged; maker/checker if outside safe set |

## Search (2)
| Tool | Effect | Tier | Notes |
|---|---|---|---|
| `grep` | fs.read | read-only | `files_with_matches` / `content` / `count` modes |
| `semantic_search` | fs.read | read-only | TF-IDF keyword-overlap, **no network** |

## Lint / typecheck (3, analysis-only, auto-detected)
`run_typecheck`, `run_linter`, `lint_diagnostics` — cargo/tsc/ruff/mypy/eslint/go. Effect process.spawn @ read-only (analysis, no mutation); results as `diagnostic` blocks (FR-AC-14 feedback loop).

## LSP (14, real servers: rust-analyzer / pyright / tsserver / gopls, regex fallback)
`lsp_definition`, `lsp_references`, `lsp_hover`, `lsp_symbols`, `lsp_workspace_symbols`, `lsp_diagnostics`, `lsp_implementation`, `lsp_type_definition`, `lsp_rename`, `lsp_code_action`, `lsp_completion`, `lsp_inlay_hints`, `lsp_call_hierarchy`, `lsp_format`. All fs.read @ read-only except `lsp_rename`/`lsp_format`/`lsp_code_action` which emit edits **via the hunk compiler** (fs.write, staged). These are the **L1 deterministic layer** — 0 tokens, served before any model call.

## Run (5)
| Tool | Effect | Tier | Notes |
|---|---|---|---|
| `run_command` | process.spawn | workspace-write | **via command-plan compiler → command card**, approval-gated, captured, sandboxed |
| `background_process` | process.spawn | workspace-write | long-running; card-gated |
| `tail_output` | fs.read | read-only | stream a running process's output |
| `stop_process` | process.spawn | workspace-write | |
| `list_processes` | fs.read | read-only | |

## Git (10)
`git_status`, `git_diff`, `git_log`, `git_blame` (fs.read @ read-only) · `git_checkpoint`, `git_restore_checkpoint` (fs.write @ workspace-write, combined restore points FR-AC-7) · `git_commit`, `git_push` (**maker/checker forced**, system-mutate/external-egress) · `git_review`, `open_pr` (network.egress @ external-egress, egress card). All mutations via the repo-op compiler → repo card.

## Browser (2, read-only, untrusted content)
`browser_navigate`, `browser_snapshot` — content marked Untrusted, never system authority. v0.x (FR-AC-13).

## Session (7)
`get_status`, `get_diff`, `apply_hunk`, `discard_hunk`, `list_threads`, `request_user_input`, `request_subagent` (read-only sub-agents, FR-AC-6). These map onto kernel review-object lifecycle + session-tree operations — mostly session.mutate @ workspace-write, gated by review-object transitions.

## Effect-declaration principle
No tool is registered with undeclared effects (kernel refuses at emission, VC-EF-2). Effect + tier + scope for every tool lives in the autocode manifest `[[tools]]` block. The manifest is a claim sheet the kernel policy compiler audits — autocode declares, the kernel decides (SPEC-05).

## Grammars owned by autocode (kernel never sees these — D8)
- `autocode.edit.v1` — edit change-request grammar (path, anchor, old→new, encoding)
- `autocode.command.v1` — command plan grammar (argv, cwd, env-allowlist)
- `autocode.repo.v1` — repo-op grammar (commit/branch/worktree/push/PR)

The kernel knows only the `Compiler` trait; the hunk/command/repo grammars are autocode-internal, satisfying P1.
