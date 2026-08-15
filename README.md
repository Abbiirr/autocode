# autocode

A **Claude-Code / Codex-class coding harness** *and* a **native GPUI desktop IDE**, built as the
first extension on the [`auto`](../auto-core) kernel — a small, domain-agnostic, event-sourced
agent kernel. autocode supplies everything code-specific (tools, an edit compiler, deterministic
context, coding prompts, a Plan-Execute-Verify loop, skills, sessions, MCP, subagents, hooks) by
**composing the kernel's public trait crates** — changing the kernel not one line.

Two faces, one substrate:

- **The harness** (`src/`, `target/release/autocode`) — the headless coding engine + benchmark.
  Engineered to be genuinely good with **small local models**, not just frontier ones — the
  sharpest differentiator, and the thing the benchmark measures.
- **The IDE** (`ide-native/`, `autocode-ide`) — a native, GPU-rendered Rust/GPUI desktop app that
  drives *real* interactive coding TUIs (codex / claude-code / opencode / puku) over PTYs, with
  t3code-style multi-harness depth. Mission: **indistinguishable from the Codex desktop app +
  Cursor's Agents Window**, edge-to-edge native (no drawn/nested UI), cross-platform, every UI
  iteration screenshot-tested.

## The one command

```sh
autocode-ide            # launch the native IDE from ANY directory (roots there)
autocode-ide --web      # browser IDE surface instead (Vite + CodeMirror, secondary)
```

`autocode-ide` resolves through `$AUTOCODE_IDE` (exported in `~/.bashrc`/`~/.zshrc`) →
`bin/autocode-ide`, which **always rebuilds** (never a stale binary on PATH) and launches the
native app by default. There is no separate server to start — the IDE spawns
`autocode::server::serve()` **in-process** on a loopback port and talks to it as a WebSocket
JSON-RPC client, so the maker/checker approval boundary and the hash-chained event log stay intact.

## Architecture map

```
  ┌─ kernel (auto-core) ── EXTERNAL; autocode never touches it. Bands every effect,
  │                        sandboxes every process, hash-chains every event.
  │   ▲  public trait crates only (auto-tool/effect/context/policy/provider/session/events/ext/mcp)
  │   │
  autocode  (this repo, src/) ── tools · edit compiler · deterministic context · PEV loop
  │   │
  │   ├─ autocode serve ──── IDE bridge: JSON-RPC over WebSocket (/ws) + static IDE at /.
  │   │                      A projection of the kernel event stream. RPCs in IDE/PROTOCOL.md.
  │   │        ▲
  │   │        │ agent.* proxy (bearer token, event forwarding)
  │   │   agentd (fclawd harness) ── worktree-per-session, checkpoints, runtime modes, health
  │   │        ▲
  │   │        │ PTY
  │   │   real interactive TUIs ── codex · claude-code · opencode · puku (NOT SDKs)
  │   │
  └─ ide-native/ ── native GPUI client. Spawns serve() in-process, renders the projection.
     IDE/         ── browser IDE (Vite + TS + CodeMirror 6); the tested reference contract.
```

Enforcement stays the kernel's: **Policy decides** (every effect banded by `classify()`), **the
kernel sandboxes** (bwrap → Landlock → honest NullSandbox), **everything is an event** (blake3
hash-chained; sessions replay and `verify`). autocode only *orchestrates* and supplies the coding
domain, and has **no dependency path into `auto-core`** — CI gate `ci/no-auto-core.sh` (VC-AC-1)
proves it.

## Documentation index

| Doc | Role |
|---|---|
| `STATUS.md` | **Live progress log** (newest first) — pick up any session without re-reading history. |
| `TODO.md` | Ordered, unattended-executable checklist (Waves A–E). **OPEN ITEMS** summary at the top. |
| `TESTING.md` | Executable verification gates per wave (no git writes). |
| `PLAN.md` | The native-IDE-V3 plan of record (goal, scope, waves, decisions). |
| `design/UI-SPEC-V3.md` | **Definitive UI spec** — every element tagged [HAVE]/[WIRE]/[GAP] with its RPC. |
| `design/research/INDEX.md` | Catalog of ALL saved UI research + screenshots + live-capture artifacts (never re-search). |
| `docs/plans/wave-e/` | GAP-backend designs (TaskPlan kernel spec-amend, model metadata, commit/PR loop). |
| `ide-native/PORTING-PLAN.md` | Authoritative native build state (Waves 1–4, N2a/N2b, A–L), ground truth for [HAVE]. |
| `ide-native/CROSS-PLATFORM.md` | Linux/macOS/Windows verdicts + ranked portability fixes. |
| `.planflow/HANDOFF.md` | Compact reload point for the next unattended loop worker. |
| `00-…08-*.md`, `07-KERNEL-API-CONTRACT.md` | The original harness plan + the kernel surface autocode builds against. |

## Verification quickstart

The four suites plus the perf gate (all pass as of 2026-07-13):

```sh
# native IDE            → 120 tests, 0 warnings
cd ide-native && cargo build && cargo test && cargo clippy --all-targets

# autocode serve + harness bridge → 64 tests (58 lib + 1 agentd_bridge + 5 conformance)
cd ~/projects/ai/harnesses/auto-code && cargo build && cargo test && cargo clippy --all-targets

# browser IDE (reference contract) → 74/74
cd IDE && npm test

# fclawd harness (daemon + root) → 373
cd ~/projects/temp/fclawd/agent-tui-harness && npx vitest run

# perf gate → "[bench] all budgets PASS"
node bench/agent-bridge/perf.mjs --check
```

## The harness, standalone (headless CLI + benchmark)

Same tasks, same model, same LiteLLM gateway — three harness designs. Objective oracle: a real test
process that must exit 0 (autocode never trusts the model's word — a "tests pass" claim without a
real `process.spawn` event is flagged as a fabrication, VC-AC-8).

<!-- RESULTS:BEGIN -->
13 Python bug-fix tasks (10 single-line + 3 harder: two independent edits, a two-file bug, a subtle slice bug). Objective oracle = a real `python3 -m unittest` exit 0. Every run hash-chain verified.

**Weak model (`fast`) — where the thesis lives:**

| harness | pass@1 | **fabrications** | mean tokens | rounds | wall |
|---|---|---|---|---|---|
| **autocode** | **77 %** (10/13) | **0** | 6.0k | 4.8 | 20s |
| baseline-files (tools, no discipline) | 46 % (6/13) | 4 | 2.8k | 3.2 | 14s |
| baseline-bash (naive shell agent) | 23 % (3/13) | 6 | 3.3k | 3.1 | 9s |

**Strong model (`coding`) — autocode never regresses:**

| harness | pass@1 | fabrications | mean tokens |
|---|---|---|---|
| **autocode** | **100 %** (10/10) | 0 | 10.9k |
| baseline-files | 100 % | 0 | 6.4k |
| baseline-bash | 90 % | 0 | 8.3k |

**The two things that matter:**
1. **On a weak model, autocode solves 3.3× as many tasks as the naive bash agent** (77 % vs 23 %) and 1.7× the tools-without-discipline agent (77 % vs 46 %) — tools help, but the *discipline* (deterministic context + edit compiler + verify loop) helps far more. This is the small-model differentiator, measured.
2. **autocode NEVER fabricates success** (0 across all 39 weak-model runs). The baselines falsely reported "done" on **6 and 4** broken solutions — a "tests pass" claim with no real `process.spawn` is structurally impossible in autocode (VC-AC-8). A naive harness *lies*; autocode can't.

_(The `qwen3.6-local` backend was offline during the matrix — all 30 of its jobs 503'd on infrastructure, excluded as non-signal. Chain integrity: 100 % of completed runs verified.)_
<!-- RESULTS:END -->

```sh
# Install the `autocode` command globally. Keep `autocode` and `auto-core` as sibling checkouts.
cargo install --path . --locked --force

# Then run it from any directory; the current directory is the default workspace.
autocode doctor
export LITELLM_MASTER_KEY=sk-...                 # required for the default LiteLLM gateway; named keyless endpoints omit it
export LITELLM_BASE_URL=http://localhost:4000    # optional (default)

autocode                                         # interactive session in the current directory
autocode run --model coding "fix the failing auth test"
autocode run --workspace ./myrepo --model coding "fix the failing auth test"
```

`doctor` prints the gateway base URL it resolved and which layer set it (process env, `./.env`,
`~/.autocode/.env`, or the built-in default) — the key's presence and source, never its value.
`--workspace` must name an existing directory: an explicit path that does not exist is an error
(exit 2), not a silent fallback to the current directory. Omit it and the cwd is used.

**Git Bash users.** MSYS2 rewrites an argument that looks like an absolute POSIX path before
`autocode` sees it, so `autocode run "/plan …"` arrives as `C:/Program Files/Git/plan …` — which
used to run the *write-enabled* agent for a command you typed because it is read-only. autocode now
recognizes that specific shape and recovers the command, printing a one-line note when it does.
Set `MSYS_NO_PATHCONV=1` (per command, or exported) to stop the rewrite at the source:

```sh
MSYS_NO_PATHCONV=1 autocode run --workspace ./myrepo "/plan add a --version flag"
```

### Interactive session

Running `autocode` with no subcommand opens a terminal session — the default way to use it.
One kernel session backs the whole sitting, so follow-up prompts continue the conversation and
the event chain reads as a single transcript.

Output is streamed as it is produced. Tool lines show the real target and the kernel's classify
verdict (`direct` / `staged` / `denied (…)`) taken straight off the `EffectClassified` event, so
the screen reports the decision the kernel actually made rather than a UI-side guess.

| Key | Action |
|---|---|
| `Enter` | Send the prompt |
| `Alt+Enter` / `Ctrl-J` | Newline (multi-line input) |
| `Tab` | Complete the selected slash command; `Up`/`Down` select while the palette is open |
| `Esc` | Interrupt the running turn; on an idle prompt, clear the draft |
| `↑` / `↓` | Recall previous prompts |
| `PgUp` / `PgDn` | Scroll the transcript |
| `F1` | Toggle the key/command hint |
| `Ctrl-C`, `Ctrl-D`, `/quit` | Exit |

Slash commands resolve through the same dispatcher as the CLI, so skills behave identically in
both: `/help`, `/skills`, `/config`, `/plan <task>`, `/review <target>`, `/<skill> <task>`. The
session itself adds `/models` (list configured aliases + what the gateway serves), `/model
<id or alias>`, `/clear`, and `/quit`. Typing `/` opens a filtered command-and-skill palette.
A read-only skill such as `/plan`
narrows that one turn only, and never past the sandbox your config already sets.

The TUI also exposes local orchestration:

- `/agent <explorer|reviewer|test-runner> <task>` starts a policy-tightened child-session worker in
  the background and returns a stable ID immediately. `/agents` lists running/completed workers;
  `/agents cancel <id>` stops active work. Results surface automatically and enter main history
  exactly once. Attaching to a worker's live transcript and thread switching are not yet exposed.
- `/wake <10s|5m|2h> <prompt>` schedules one idle-time turn; `/loop <duration> <prompt>` repeats
  without catch-up bursts while this TUI remains open. `/tasks` lists jobs and
  `/tasks cancel <id>` stops one. These jobs are session-scoped and do not survive exit.
- Every TUI registers an append-only mailbox under `.auto/stations`. `/station [name]`,
  `/stations`, `/send <station> <message>`, and `/inbox` provide inspectable cross-process
  messaging; incoming messages appear automatically while the receiver is idle.
- `/computer` exposes emergency-stop and resume controls for the local Windows computer-use MCP
  provider. The stable provider surface is observation-only: allowlisted app discovery,
  structured UI Automation inspection, and bounded window screenshots. UI mutation is disabled
  until approval moves out of model-writable workspace state and into a guarded broker. See
  [docs/COMPUTER-USE.md](docs/COMPUTER-USE.md) for guardrails and browser limitations.

**Local endpoints.** A model server that is not behind the gateway — llama.cpp, LM Studio, vLLM,
any plain OpenAI-compatible `/v1/chat/completions` — is reached by naming it in config:

```toml
[endpoints.localhub]
base_url = "http://127.0.0.1:39876"
# api_key optional; absent or empty means the request carries NO Authorization header, which is
# what local servers expect — the gateway's key is never handed to a third-party process.
```

A model id of the form `<endpoint>/<model>` then routes there: `/model
localhub/qwen3-30b-a3b` sends chat, streaming and the routability probe to that base URL with the
`localhub/` prefix stripped off the wire. Only the prefix before the first `/` is consulted, and
only when it names a configured endpoint, so gateway ids that legitimately contain a slash
(`openai/gpt-4o`) are still passed through whole. `/models` lists each endpoint's own catalog under
its prefix, or one line saying why it could not be reached.

With stdout or stdin redirected there is no terminal to drive, so `autocode` prints usage
instead — pipelines and scripts are unaffected.

| Command | What it does |
|---|---|
| `autocode` | **Interactive session** (streaming, interrupt, multi-turn) in the current directory. |
| `autocode run --workspace DIR [--model M] [--profile autocode\|bash\|files] [--mode architect] "task"` | Run a single coding task headlessly. `--mode architect` = reasoning model plans, cheaper model executes. |
| `autocode bench --models a,b --profiles autocode,bash,files [--limit N]` | Run the benchmark matrix; print the metrics table. |
| `autocode serve --workspace DIR [--port N]` | Run the **IDE bridge** (WebSocket JSON-RPC + static IDE). See `IDE/PROTOCOL.md`. |
| `autocode mcp-serve --workspace DIR` | Expose the tool surface over MCP (JSON-RPC/stdio) with identical banding + trace. |
| `autocode sessions` / `autocode session verify <dir>` | List persisted sessions / verify a session's hash chain. |
| `autocode config [show\|check\|path]` | Resolved config + `config_version`. |

## Source map (harness)

```
auto-code/
├─ manifest.toml       # SPEC-05 claim sheet: every tool's declared effects (kernel refuses undeclared)
├─ ci/no-auto-core.sh  # VC-AC-1 gate
└─ src/
   ├─ gateway.rs   # OpenAI-compatible client that advertises tools (the one kernel gap) + SSE streaming
   ├─ exec.rs      # AutoCtx: emission gate → kernel classify → kernel sandbox → kernel events
   ├─ tools.rs     # list_files/read_file/grep/edit_file/write_file/run_command + edit compiler + diff_stat
   ├─ context.rs   # repo map, AGENTS.md memory, per-turn ContextPlan (inspectable)
   ├─ agent.rs     # the Plan-Execute-Verify loop + the 3 competing profiles + per-tool stat side-map
   ├─ sessions.rs  # list/verify/branch/checkpoint + combined git restore points
   ├─ review.rs    # maker/checker: destructive commands need a distinct checker (VC-AC-7)
   ├─ server.rs    # the IDE bridge (WebSocket JSON-RPC), a projection of the event stream
   └─ bench.rs     # the objective benchmark (+ --materialize for external harnesses)
├─ IDE/            # browser IDE (Vite + TS + CodeMirror 6): the tested reference contract
├─ ide-native/    # the native GPUI product IDE (autocode-ide) — see ide-native/README.md
└─ harbor/        # Harbor/Terminal-Bench adapter (VC-AC-15)
```

## Conformance (VC-AC)

`cargo test` + `bash ci/no-auto-core.sh`. Covered: VC-AC-1 (no auto-core dep), VC-AC-2 (manifest ⇔
runtime effects), VC-AC-3/4/5 (edit compiler), VC-AC-6 (read-only denies mutations), VC-AC-7
(maker/checker), VC-AC-8 (fabrication detection), VC-AC-11 (subagent ≤ parent), VC-AC-12
(branch/restore), VC-AC-13 (config_version), VC-AC-14 (MCP banding parity), VC-AC-16 (human-only
git RPCs unreachable from any agent loop), VC-AC-17 (honest omission of unknown model metadata).

## Current state (honest)

The native IDE substrate + shell read as the product — edge-to-edge navy glass, real token
streaming, permission-tier dots, cost + context-% meters, worktree lanes, a genuine review rail
with human-gated commit/PR, per-tool cards with real byte/diff-stat numbers, per-harness
colour-coded feed, descriptive settings. The scoped 2026-07-13 re-judgment against the Cursor/Codex
bar returned **first-run: YES; thread + per-tool stats: YES on substance; active + settings:
MOSTLY** — the residual tells are content-density that only populates against a descriptor-rich
cloud catalog, never a missing frame. Nothing per-tool is fabricated: the mock's illustrative "12.4k
tokens" is replaced by a truthful byte size or omitted when unknowable.

What remains is **externally gated, not unbuilt**: the TaskPlan kernel spec-amend
(`docs/plans/wave-e/01`, awaits the user's upstream decision), the PR-reviewer feedback loop (gh
comment RPCs), and a few **gpui-capability-bound** polish items (drag-resizable rails, pane
drag-swap, shared tool tab-row). See `TODO.md` → **OPEN ITEMS**. Test counts: native 120 / serve 64
/ webapp 74 / harness 373, all green; perf gate all budgets pass. No git writes are made by tooling
— changes land in the working tree for the user to commit.
</content>
</invoke>
