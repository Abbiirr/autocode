# TUI and harness parity audit - 2026-08-11

Scope: the interactive terminal surfaces documented by current Codex, Claude Code, OpenCode,
and Pi. "Available" means reachable from a bare `autocode` TUI, not merely present in a backend
module. This is a feature-family audit, not a claim that unrelated cloud/account features belong
in this local harness.

Primary comparison sources:

- Codex [developer commands](https://developers.openai.com/codex/cli/slash-commands),
  [CLI](https://developers.openai.com/codex/cli/features),
  [subagents](https://developers.openai.com/codex/subagents), and
  [scheduled tasks](https://developers.openai.com/codex/app/automations)
- Claude Code [interactive mode](https://code.claude.com/docs/en/interactive-mode),
  [parallel agents](https://code.claude.com/docs/en/agents),
  [agent teams](https://code.claude.com/docs/en/agent-teams), and
  [scheduled tasks](https://code.claude.com/docs/en/scheduled-tasks)
- OpenCode [commands](https://opencode.ai/docs/commands/) and
  [agents](https://opencode.ai/docs/agents/)
- Pi [coding-agent extensions](https://github.com/badlogic/pi-mono/blob/main/packages/coding-agent/docs/extensions.md)
  and [SDK](https://github.com/badlogic/pi-mono/blob/main/packages/coding-agent/docs/sdk.md)

## Current TUI coverage

| Feature family | Status | Autocode surface / evidence |
|---|---|---|
| Bare interactive REPL, multi-turn context | Available | bare `autocode`; one `Agent` and kernel session per sitting |
| Streaming output and interrupt | Available | live kernel event fold; `Esc`/`Ctrl-C` drops the in-flight turn |
| Multiline composer and prompt recall | Available | `Alt+Enter`/`Ctrl-J`; `Up`/`Down` |
| Slash commands and skills | Available | shared `slash::dispatch`; `/help`, `/skills`, `/config`, `/plan`, `/review` |
| Slash popup, filtering, selection, Tab completion | Available in this iteration | type `/`; arrows select; `Tab` inserts; built-ins and loaded skills share one palette |
| Model list and mid-session switch | Available | `/models`, `/model <alias-or-id>`, named endpoints |
| Subagent runtime | Available, background | `/agent explorer|reviewer|test-runner <task>` returns a stable ID; child session; sandbox is tighten-only |
| Subagent discovery and control | Available, partial | `/agents` lists lifecycle state; `/agents cancel <id>` aborts active work; results fold into parent history once |
| Wake / recurring monitor | Available, session-scoped | `/wake`, `/loop`, `/tasks`; fires between turns, no catch-up burst |
| Cross-process station messaging | Available | `/station`, `/stations`, `/send`, `/inbox`; automatic idle inbox delivery; append-only JSONL |
| Durable event/audit chain | Available | kernel session store; tool targets and policy verdicts rendered from events |
| MCP tools | Available in harness | configured MCP tools load into `Agent`; a dedicated `/mcp` status panel is missing |
| Headless automation / protocol bridges | Available | `run`, MCP stdio, serve/agentd, Codex and OpenCode SDK bridges |

## Gaps that remain

| Priority | Missing or partial feature | Why it matters / likely next slice |
|---:|---|---|
| P0 | Subagent attach, live event stream, and thread switching | Background lifecycle/status/cancel exists, but the TUI cannot inspect a worker's live transcript or switch the active conversation. |
| P0 | Interactive approval cards | Staged effects are visible but the TUI cannot approve/deny them in place. |
| P0 | Persistent resume/fork/compact | The event chain persists, but screen/conversation restoration and context compaction are not exposed. |
| P1 | `@` file/agent picker and argument completion | Slash names complete; file mentions, model arguments, station names, and agent roles do not yet type-ahead. |
| P1 | Steering and queued follow-ups during a running turn | The busy composer is interrupt-only; Codex/Claude/Pi support steering or queued work. |
| P1 | Shell mode and background commands | No direct `!` shell composer path or `/tasks` process attachment. Tool execution still works through the agent. |
| P1 | Shared team task board and agent-to-agent coordination | Station mailboxes provide direct messages, but not dependency-aware claiming or lead/teammate lifecycle. |
| P1 | Durable scheduler | `/wake` and `/loop` intentionally stop with the TUI. A service-backed scheduler is needed for unattended wake-up after process exit. |
| P2 | `/diff`, `/status`, `/permissions`, `/mcp`, `/compact`, `/fork`, `/resume`, `/copy` | High-value mature CLI controls remain absent or only available through other CLI commands. |
| P2 | Vim/keymap/theme/export/image/clipboard polish | Important for full daily-driver parity, but lower priority than correctness and orchestration. |
| P2 | Custom command definitions and hot reload | Skills work; Pi/OpenCode-style executable extension commands and argument completers do not. |
| P2 | Repeatable ConPTY end-to-end input rig | Pure reducer/render tests pass; real keystroke, resize, interrupt, wake, and two-station tests still need a native PTY harness. |

## Verification from this iteration

- `cargo check --all-targets -j 1`: pass. Parallel rustc exhausted host memory; the single-job
  retry passed.
- Before the final background-registry slice, the full library executable passed 217 tests with
  0 failed and 1 ignored; focused TUI passed 25, stations 2, subagents 2, and slash 3.
- The background-registry slice adds deterministic result-once and cancellation tests and passes
  `cargo check --all-targets -j 1`. Its test executable could not be linked on this host:
  `LNK1318 Unexpected PDB error; LIMIT (12)`. This is an infrastructure limitation, not a test pass.
- The test link initially failed because K: had only a few MB free. The regenerable
  `target/debug/incremental` cache was quarantined off K: before retrying; no source or release
  artifact was removed.

## Deployment boundary

The parity features in this document are verified in the source tree and library test binary.
They are **not yet present in the globally installed** `C:\Users\abirh\.cargo\bin\autocode.exe`.
A release rebuild was deliberately stopped when K: ran low on space; its new partial outputs were
quarantined without replacing the previously installed executable. Rebuild and reinstall only
after adequate build-disk and Windows commit headroom are available.
