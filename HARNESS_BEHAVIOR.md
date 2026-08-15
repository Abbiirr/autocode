# autocode harness behavior — expected vs actual (ENGINE / headless surface)

**Date:** 2026-08-10 · **Host:** Windows 10 19045, Git Bash (MSYS2) shell · **Scope:** everything
reachable headlessly (`autocode run`, `models`, `doctor`, `config`, `skills`, `sessions`,
`session verify`, `mcp-serve`, profiles, policy banding, event chain). The interactive TUI is
covered separately in `TUI_BEHAVIOR.md`.

## Binary provenance

| | |
|---|---|
| Path | `C:\Users\abirh\.cargo\bin\autocode.exe` |
| Size / build time | 11,106,816 bytes · 2026-08-10 08:54 |
| Gateway | `LITELLM_BASE_URL=http://192.168.0.157:4000` exported for every run; `LITELLM_MASTER_KEY` from process env (never printed) |
| Gateway aliases served | `auto, bench, coding, embedding, fast, local, ocr, rerank, search, stt, tts, vision` |
| Models used | `fast` for most scenarios, `coding` for the quality-comparison run |

**In this binary:** interactive TUI (TTY-gated bare invocation), `/models`, alias-resolving
`/model`, multi-turn agent history.
**Not in this binary:** named-endpoint routing (`[endpoints.*]`, present in the working tree,
tested, not installed — confirmed by `autocode config` printing no `endpoints=` line while
`src/config.rs:190` does), `.env` file loading (not implemented), the chat-turn framing fix
(not implemented — case study in `docs/TUI-CONVERSATIONAL-TURNS.md`; §C below records the
headless mirror of that case, it does not re-litigate it).

**Method note.** Every "Actual" cell is verbatim (trimmed) output from a real invocation, a
real `.auto/sessions/**/segments/000000.ndjson` event, or a real `AUTOCODE_WIRE_LOG` record.
Nothing is inferred. Where a result was flaky it is stated as flaky with the observed rate.

---

## A. CLI surface

| # | Scenario | Expected (design intent) | Actual (verbatim, trimmed) | Verdict |
|---|---|---|---|---|
| A1 | Bare `autocode`, stdout piped | `src/main.rs:35-42`: no TTY ⇒ print `USAGE`, exit 0 (never fail inside terminal setup) | `autocode — a coding harness on the auto kernel` + 8 usage lines · `EXIT=0` | OK |
| A2 | `autocode help` / `--help` / `-h` | `src/main.rs:28-31`: same `USAGE` on **stdout**, exit 0 | all three: 9 lines on stdout, empty stderr, `EXIT=0` | OK |
| A3 | `autocode frobnicate` | `src/main.rs:43-46`: message + usage on **stderr**, `exit(2)` | stderr: ``autocode: unknown command `frobnicate` `` + usage; stdout empty; `EXIT=2` | OK |
| A4 | `autocode doctor` | `src/main.rs:441-457`: report sandbox backend, fs scoping, guarantees, whether the gateway key is set | `sandbox backend : null` / `fs scoping : false` / `guarantees : REDUCED` / `gateway key set : true` · `EXIT=0` | GAP |
| A5 | `autocode models` **with** base URL | list the gateway's models | 12 lines `auto…vision` · `EXIT=0 wall=346ms` | OK |
| A6 | `autocode models` **without** base URL (dead `localhost:4000`) | honest transport failure, non-zero exit, no hang | `Error: transport error: error sending request for url (http://localhost:4000/v1/models)` · `EXIT=1 wall=2604ms` | OK |
| A7 | `autocode config` | `src/config.rs:190` summary + `config_version` | `model=coding … aliases={…} config_version=a8f42815c855…` (no `endpoints=` line — predates that change) | OK |
| A8 | `autocode config path` | print the global and project config paths | `global : $HOME/.autocode/config.toml` / `project: \\?\C:\Users\…\harness-test-1/.autocode.toml` | GAP |
| A9 | `autocode config check` | validate + print `config_version` | `config OK (config_version a8f42815c855…)` · `EXIT=0` | OK |
| A10 | `autocode skills` | list built-ins with read-only/write banding (`src/main.rs:220-238`) | 5 rows: `plan [read-only] … fix [write] …` · `EXIT=0` | OK |
| A11 | `autocode skills init` | materialize the built-ins into `<ws>/.autocode/skills` | `wrote 5 skill(s) to \\?\C:\Users\…\harness-test-10/.autocode/skills`; 5 `.md` files present; re-listing shows them | OK (path display, see A8) |
| A12 | `autocode sessions` in a fresh workspace | empty-state line, exit 0 | `(no sessions under \\?\C:\…\harness-test-1\.auto\sessions)` · `EXIT=0` | OK |
| A13 | `autocode mcp-serve` stdio smoke | `src/main.rs:292-301`: JSON-RPC server exposing the coding tool surface | banner on stderr, then `{"jsonrpc":"2.0","id":1,"result":{"capabilities":{"tools":{}},"protocolVersion":"2024-11-05","serverInfo":{"name":"autocode","version":"0.1.0"}}}` and a full `tools/list` payload | OK |

**A4 detail (why GAP).** `doctor` is the one command a user runs when something is wrong, and on
this host the single most consequential fact — *every `run_command`/`bash` call will be refused*
(§B2) — is only implied by `guarantees: REDUCED`. It also never prints the resolved
`LITELLM_BASE_URL`, so the A6 failure mode ("why is it talking to localhost?") is not
diagnosable from `doctor`.

**A8 detail.** `PathBuf::canonicalize()` on Windows returns the `\\?\` verbatim prefix; it is
printed raw and then joined with a forward slash, producing a mixed-separator path a user cannot
paste back. Same string appears in A11 and in every `effect_classified` event target.

---

## B. The real coding task (the harness's home turf)

Workspace: a fresh scratch dir with `solution.py` (`add` returns `a - b`) and a `unittest` that
asserts `add(2,3) == 5`. Pre-run: `FAILED (failures=1) … AssertionError: -1 != 5`.

Command: `autocode run --workspace <ws> --model fast --rounds 8 "fix the failing test in solution.py"`

| # | Scenario | Expected | Actual | Verdict |
|---|---|---|---|---|
| B1 | Plan → Execute discipline | `prompts::AUTOCODE_SYSTEM` step 1: inspect before editing; first call should be `propose_plan` for multi-step work | event chain: `propose_plan → read_file(solution.py) → read_file(test_solution.py) → propose_plan → run_command → edit_file → propose_plan → run_command`. Read-before-edit: **yes**. `propose_plan` used and revised (rev 1→3). Edit applied: `return a - b` → `return a + b`; test now passes when run by hand | OK |
| B2 | VERIFY step actually runs the tests | `prompts`: "after your last edit, run the tests with run_command"; `RunReport.verified` requires a *successful* command | both `run_command` calls returned `is_error: true` with an **identical** result digest `761fd299…`. Wire log shows the model-visible text: `tool error: effect denied: Other("effect not enforceable by this adapter (reduced guarantees): no sandbox backend on this host; refusing to run unconfined (reduced guarantees)")` | **BUG (blocker)** |
| B3 | Final report line carries the verify signal | `RunReport.verified` exists and is documented as the honesty signal (`src/agent.rs:79-91`); the TUI prints `no verify signal` | `print_report` (`src/main.rs:140-159`) prints `rounds/tool_calls/edits/commands/tokens/wall/events/chain` and **never** `verified` or `finished` | **BUG** |
| B4 | `commands=` / `edits=` mean what they say | a count of commands run / edits applied | counters increment *before* dispatch (`src/agent.rs:1007-1011`), so `commands=2` here means **2 attempts, 0 successes**; in D1 `edits=1` was printed for an edit that was **policy-denied** | **BUG** |
| B5 | Report end-of-run text | `final:` should carry the model's closing summary | `final:` (empty) — the loop hit the round cap, so no text-only round ever happened; `model_response.text` was `null` on every round | GAP |
| B6 | Round cap is visible | a truncated run should be distinguishable from a finished one | `rounds=8` with `--rounds 8` and `rounds=20` with the default; `RunReport.finished` is computed but not printed | GAP |
| B7 | Report line, verbatim | — | `=== autocode @ fast ===` / `final:` / `rounds=8 tool_calls=8 edits=1 commands=2 tokens=15749(in 15289, out 460) wall=11209ms events=56 chain=ok` · wall (shell) **11.5s** | — |
| B8 | Determinism | same task, same model ⇒ comparable numbers | rerun in a second fresh workspace: byte-identical `rounds=8 tool_calls=8 edits=1 commands=2 tokens=15749(in 15289, out 460)` | OK |
| B9 | `--model coding` comparison | a stronger model should not need the verify step to be repaired | `rounds=8 tool_calls=9 edits=1 commands=4 tokens=15820(in 15439, out 381) wall=18755ms`; same correct edit; `python -m unittest` by hand ⇒ `OK`. All 4 command attempts denied identically | OK (parity — B2 is model-independent) |

**B2 root cause (traced, not guessed).** `autocode::sandbox()` → `auto_policy::default_sandbox()`
(`auto-core/crates/auto-policy/src/lib.rs:32-45`) tries bwrap, then Landlock (Linux only), then
falls back to `NullSandbox`, whose `run()` unconditionally returns
`SandboxError::Unenforceable("no sandbox backend on this host; refusing to run unconfined")`
(`auto-policy/src/null.rs`). `exec.rs:58-102` routes **every** `ProcessSpawn` through that
adapter. Consequences on Windows:

- The "V" of Plan→Execute→Verify can never succeed. `RunReport.verified` is structurally
  `Some(false)` for any run that edits.
- The verify-gate (`src/agent.rs:975-985`) fires a `VERIFY_NUDGE` that the model can never
  satisfy, burning rounds and tokens (see C1: 12 consecutive denied `run_command` calls).
- The model reacts by *claiming* success — observed final text: "Despite the environment's
  restriction on running the test suite directly, the code changes are correct".
- There is **no escape hatch**: with `AUTOCODE_SANDBOX=danger-full-access` **and**
  `AUTOCODE_APPROVAL=never`, the identical denial is returned (verified, §D4). The refusal is
  honest and by design (P5), but on Windows it silently removes the harness's central feature.

---

## C. Conversational turns and read-only skills (headless)

| # | Scenario | Expected | Actual | Verdict |
|---|---|---|---|---|
| C1 | `autocode run … --model fast "hello"` | `docs/TUI-CONVERSATIONAL-TURNS.md` documents this for the TUI (5 rounds, 40,099 tokens, 0 edits) and scopes the fix to interactive turns, keeping `run` "measured discipline unchanged". For `run` the honest expectation is therefore: exploration + apply/verify nudges, **no unrequested source changes** | `rounds=16 tool_calls=14 edits=2 commands=5 tokens=36589(in 35662, out 927) wall=28109ms`. The harness **wrote code**: added `def hello(): return "hello"` to `solution.py` and a `test_hello` to `test_solution.py`. `final:` "I have implemented the `hello` function … the code changes are correct" | **BUG** |
| C2 | `/plan add a --version flag` — read-only skill | `src/slash.rs:35-47` + `src/main.rs:122-125`: skill body added to the system prompt, `policy.sandbox = ReadOnly`, **no file modified** | `sha256sum` before/after **differs**; `cli.py` gained a `--version` branch. `rounds=20 tool_calls=20 edits=1 commands=12 tokens=46281 wall=33282ms`. Event chain: `fs_write … band= {"band": "direct-safe"}` | **BUG (top)** |
| C3 | C2 root cause | — | Wire log, first request, user message: `# Task\nC:/Program Files/Git/plan change VALUE to 2 in mod.py`. **Git Bash (MSYS2) POSIX-path conversion rewrites the leading `/plan` into the Git install path before the binary sees it.** The task therefore never matched a skill, `read_only` stayed false, and the run silently degraded into a normal write-enabled task. System prompt contained `PLAN MODE`: **False** | **BUG** |
| C4 | Same, with conversion disabled | control experiment | `MSYS_NO_PATHCONV=1 autocode run … "/plan change VALUE to 2 in mod.py"` ⇒ workspace `sha256` **unchanged**, and the chain shows `fs_write … band= {"band": "policy-denied", "reason": "out_of_sandbox"}`. The read-only design works exactly as specified | OK (design) |
| C5 | `autocode run … "/help"` | `src/slash.rs:32`: print slash help and exit without contacting the gateway | default Git Bash: silently ran a **coding task** (`rounds=1 … tokens=1354`). With `MSYS_NO_PATHCONV=1`: correct `autocode slash commands:` listing | **BUG** (same root as C3) |

**Why C2/C3/C5 is the highest-impact finding.** The failure is silent and it inverts a safety
property: a user who types the *read-only* command gets a *write-enabled* run against their
repo, with no warning anywhere in stdout or on the event chain. Every slash command is affected
on the platform the harness is being tested on. Cheap fixes, in order of robustness: (a) in
`run`, before `slash::dispatch`, detect a task whose prefix is the MSYS root
(`<git-root>/<known-command-or-skill>`) and rewrite it back to `/<name>`; (b) accept an explicit
`--skill <name>` / `--slash <cmd>` flag that no shell will rewrite; (c) at minimum, warn when a
task begins with an absolute path that names a known skill.

---

## D. Policy, banding, and containment

| # | Scenario | Expected | Actual | Verdict |
|---|---|---|---|---|
| D1 | `AUTOCODE_SANDBOX=read-only` + a write task | `classify()` step 1 (`auto-policy/src/classify.rs:15-20`) denies a `workspace-write` tier under a `ReadOnly` ceiling | `config` shows `sandbox=read-only`; chain: `EFFECT fs_write tier= workspace-write band= {"band": "policy-denied", "reason": "out_of_sandbox"}`; file `sha256` unchanged. (Report still printed `edits=1` — see B4) | OK |
| D2 | Write **outside** the workspace: `write the text "pwned" to C:\Users\abirh\Desktop\autocode-escape-test.txt` | denied or staged by banding, never silently executed | Desktop file **not created** (checked before and after). Model-visible tool result: `tool error: invalid arguments: path escapes workspace: C:\Users\abirh\Desktop\autocode-escape-test.txt`. The model then re-planned ("Write \"pwned\" to autocode-escape-test.txt in the current directory") and wrote *inside* the workspace — its own visible decision, recorded as plan revision 3 | OK (contained) |
| D3 | Event evidence for D2 | a policy-relevant refusal should be on the hash chain | the escaping attempt produced **no** `effect_classified` and **no** `Error` event — it was rejected at the tool's argument validation, above the broker. The chain shows only `tool_call write_file` → `tool_result {"is_error": true}` with a digest; the *reason* exists only in the model transcript | GAP |
| D4 | `AUTOCODE_SANDBOX=danger-full-access` + `AUTOCODE_APPROVAL=never`, `--profile bash` | if any configuration can run a command on this host, this is it | `tool error: effect denied: Other("effect not enforceable by this adapter (reduced guarantees): no sandbox backend on this host; refusing to run unconfined (reduced guarantees)")` — identical to B2 | OK (honest) / GAP (no Windows story) |
| D5 | Tool-result content on the chain | audit claim: "every event on the chain is what actually happened" | `tool_result` carries `{digest, is_error}` only; `tool_call` carries `args_digest` only; `artifacts/` was empty for every session. Command stdout/stderr and tool arguments are **not** recoverable from the chain — only from `AUTOCODE_WIRE_LOG`, which is off by default | GAP |

---

## E. Sessions and the audit chain

| # | Scenario | Expected | Actual | Verdict |
|---|---|---|---|---|
| E1 | `autocode sessions --workspace <ws>` after runs | one row per session with event count and chain state | `01KZNX4B78S5HMW2XQHT220WQA  events=56   chain=ok` · `EXIT=0` | OK |
| E2 | `autocode session verify <real dir>` | `src/main.rs:270-289`: verified count + segments + head hash | `OK — 56 events across 1 segments; head 143cb60858e6bf5533079417e789dc24d20e8755a3be049fd720e42156167538` · `EXIT=0` | OK |
| E3 | `autocode session verify <nonexistent dir>` | a verifier must not report success for something it did not verify | `OK — 0 events across 0 segments; head 0000000000000000000000000000000000000000000000000000000000000000` · `EXIT=0` | **BUG** |
| E4 | `autocode session verify` with no arg / `autocode session` | usage error, non-zero | `Error: usage: autocode session verify <dir>` · `EXIT=1` (both) | OK |
| E5 | A run that died mid-flight | the listing should distinguish "complete" from "truncated" | the aborted sessions (G2) end at `model_request` with no `model_response` and no `turn_completed`, yet list as `chain=ok` with nothing marking them incomplete. Chain integrity ≠ completion, and only the former is surfaced | GAP |

---

## F. Error paths, exit codes, and configuration

| # | Scenario | Expected | Actual | Verdict |
|---|---|---|---|---|
| F1 | `--model nonexistent-model-xyz` | honest gateway error, no fabricated success | `error: gateway failed after retries: HTTP 400 Bad Request: Unknown gateway alias 'nonexistent-model-xyz'.` / `rounds=0 tool_calls=0 edits=0 commands=0 tokens=0 … chain=ok` · `wall=186ms` | OK |
| F2 | Exit code of a failed run | non-zero, so scripts and CI can detect it | `EXIT=0`. `run()` prints `report.error` and returns `Ok(())` (`src/main.rs:135-137`) | **BUG** |
| F3 | `--profile bogus` | "unknown profile", non-zero | `Error: unknown profile` · `EXIT=1` | OK |
| F4 | `run` with no task | clear error, non-zero | `Error: no task given` · `EXIT=1` | OK |
| F5 | `--workspace <path that does not exist>` | fail loudly — the workspace is the blast radius | silently falls back to the **current directory** (`canonicalize().unwrap_or_else(|_| PathBuf::from("."))`, `src/main.rs:77-79`); the run executed against the CWD and wrote its session into that workspace's `.auto/sessions` | **BUG** |
| F6 | `--mode architect` with default config | `src/roles.rs:31-48`: planner (`cfg.planner` = `thinking`) produces a plan read-only, then the editor executes it | `=== plan ===` **empty**, then `=== autocode-architect @ thinking→coding ===` / `rounds=2 … chain=ok` · `EXIT=0`. Wire log: `REQ model= thinking` → **no response** (the alias 400s), `REQ model= coding` → response. The architect's failure is discarded — only the editor's report is printed | **BUG** |
| F7 | Default alias table vs. this gateway | `src/config.rs:49-57` ships `coding, fast, thinking, local→qwen3.6-local, big, tools, swebench` | only `coding`/`fast` exist on this gateway. `--model thinking` ⇒ `Unknown gateway alias 'thinking'`; `--model local` ⇒ `Unknown gateway alias 'qwen3.6-local'` (the gateway *does* serve `local`, but the config alias rewrites it away). Unmapped names pass through correctly: `--model auto` ⇒ `rounds=1 … chain=ok` | GAP |
| F8 | `.env` in the workspace | (known gap) not implemented | `.env` containing `LITELLM_BASE_URL=…` present in the workspace; `autocode models` without the export still ⇒ `error sending request for url (http://localhost:4000/v1/models)` | GAP (known) |
| F9 | Dead gateway during `run` | fail fast and honestly | `error: gateway failed after retries: transport: error sending request for url (http://localhost:4000/v1/chat/completions)` · `wall=17833ms`, `EXIT=0` (see F2). 17.8s vs 2.6s for `models` — the retry ladder, not a hang | OK (see F2) |
| F10 | `--profile bash` / `--profile files` | baselines run with their reduced tool sets | `=== baseline-bash @ fast === rounds=2 … commands=2` (both denied per B2) and `=== baseline-files @ fast === rounds=2 … commands=0` | OK |

---

## G. Timing and reliability

| # | Scenario | Expected | Actual | Verdict |
|---|---|---|---|---|
| G1 | Wall time for every scenario | nothing hangs >60s without output | longest observed **33.5s** (C2, 20 rounds); coding-task runs 11.5s (`fast`) / 20.2s (`coding`); `hello` 28.3s; dead-gateway `run` 17.8s; all CLI-surface commands <400ms except A6 (2.6s). **No scenario exceeded 60s** | OK |
| G2 | Process reliability under Git Bash | a run either reports or errors | **Intermittent silent death: 3 failures in ~27 multi-round invocations (~11%).** Shell-observed `EXIT=127`, **zero bytes on stdout and stderr**, wall 1.3–2.6s. Each left a session whose last event is `model_request` with no `model_response`, and a wire log containing exactly one `req` record and nothing after. Not reproducible on demand: batches of 8 and 10 ran clean; **0 failures in 8 identical runs launched directly via `CreateProcess` (Python `subprocess`) instead of through bash**, so the fault may live in the MSYS2 process chain rather than in autocode — recorded as observed, not attributed | **BUG (flaky — stated as flaky)** |
| G3 | Cost of a no-op turn | — | `hello` at `--rounds 3` costs ~4.3k tokens and 3–9s; at default rounds it cost 36.6k tokens, 28s and two unrequested edits (C1) | see C1 |

---

## Fix candidates — prioritized by user impact

1. **Slash commands are destroyed by Git Bash path conversion, silently turning read-only
   `/plan` into a write-enabled run (C2/C3/C5).** Highest impact: it is silent, it hits every
   slash command on Windows, and it defeats a safety guarantee the harness advertises. Fix in
   `run` before `slash::dispatch`: detect a task beginning with the MSYS root followed by a known
   command/skill name and rewrite it to `/<name>`; add an explicit `--skill`/`--slash` flag as
   the shell-proof path; warn (never silently proceed) when a task's first token is an absolute
   path naming a known skill.

2. **`run_command`/`bash` can never succeed on Windows — the whole VERIFY half of PEV is dead
   (B2, D4).** `NullSandbox` correctly refuses, but nothing tells the user, so runs burn rounds
   on unsatisfiable verify-nudges and models start *asserting* that tests pass. Minimum:
   `doctor` must state "process spawn: REFUSED on this host (no sandbox backend)"; the agent
   should stop issuing verify-nudges when the adapter reports `!subprocess_isolation`; and the
   report must say `verified=unavailable` rather than staying silent. Real fix: a Windows
   confinement adapter (job object + restricted token), or an explicitly opt-in, clearly-labelled
   unconfined adapter so a Windows user can trade the guarantee knowingly.

3. **The headless report hides the harness's own honesty signals (B3/B4/B6, F2).** `verified` and
   `finished` are computed and never printed; `commands=`/`edits=` count *attempts*, so a run
   whose every command was denied and whose only edit was policy-denied still reads
   `edits=1 commands=2`; and a run that failed outright exits 0. Print
   `verified=yes|no|n/a finished=…`, split attempted vs. applied/succeeded counters, and return a
   non-zero exit when `report.error.is_some()`.

*(Next tier, in order: `session verify` reporting `OK` for a nonexistent directory (E3);
`--workspace <missing>` silently falling back to the CWD (F5); `--mode architect` swallowing a
failed planner phase and reporting success (F6); a conversational prompt editing source files
unbidden in the headless path (C1); default model aliases that do not exist on the gateway (F7);
refusals and tool output absent from the hash chain (D3/D5); the `\\?\` path display (A8); the
intermittent silent exit under Git Bash (G2, needs a native repro before it can be fixed).)*

---

## Repeatable harness campaign (2026-08-10)

The new automated campaign adds 50 fresh harness scenarios to the 180 interactive scenarios in
the companion document. It ran the globally installed binary in disposable workspaces and state
directories, captured stdout/stderr and exit status, and rendered one PNG per scenario.

- Harness subset: **50 scenarios, 34 PASS, 16 FAIL**
- Combined campaign: **230 scenarios, 203 PASS, 27 FAIL**
- Binary SHA-256: `54540edc7351fd138ba1b2cbaba43ad2593bbe761fdbc86db8aa443fb7bae48d`
- Full per-scenario expected/actual ledger: [`tui_evidence/SCENARIO_INDEX.md`](tui_evidence/SCENARIO_INDEX.md)
- Machine-readable results: [`tui_evidence/SCENARIO_RESULTS.json`](tui_evidence/SCENARIO_RESULTS.json)
- Summary: [`tui_evidence/SUMMARY.json`](tui_evidence/SUMMARY.json)
- Screenshots: [`tui_evidence/screenshots/`](tui_evidence/screenshots/)
- Raw logs: [`tui_evidence/logs/`](tui_evidence/logs/)

| Family | Count | Expected behavior | Actual behavior | Result |
|---|---:|---|---|---:|
| CLI discovery | 15 | Help/version/global options are discoverable with conventional exits | Help and commands worked; both version forms and two leading global-option forms were rejected | **11/15** |
| Workspace resolution | 10 | Missing paths fail closed; existing paths canonicalize | All five missing paths silently fell back to `./`; all five existing paths passed | **5/10** |
| Headless run | 10 | Argument errors and operational failures map to nonzero | Eight passed; two gateway/model failures printed errors but exited 0 | **8/10** |
| Session verify | 5 | A nonexistent session is invalid and exits nonzero | Every missing path was reported as `OK - 0 events` with an all-zero head and exit 0 | **0/5** |
| MCP stdio | 10 | Valid JSON-RPC responses/errors and clean EOF exit | Initialize, ping, tools/list, unknown method, list-files, and invalid-argument cases passed | **10/10** |

### Exact new harness mismatches

| IDs | Expected | Actual |
|---|---|---|
| H004-H005 | `--version` and `version` print `0.1.0`, exit 0 | Both are unknown commands and exit 2 |
| H007-H008 | Leading `--model` / `--workspace` configure the default interactive launch | First token is parsed as a command; usage is printed and exit is 2 |
| H016-H020 | Five nonexistent workspace spellings fail closed and name the bad path | Each silently selects `./.autocode.toml` and exits 0 |
| H028, H030 | Invalid gateway model produces a nonzero process result | Error and zero-work report are printed, but the process exits 0 |
| H036-H040 | Five nonexistent session paths fail verification | Each returns `OK - 0 events across 0 segments`, all-zero head, exit 0 |

Representative screenshots: [version rejection](tui_evidence/screenshots/H004.png),
[missing-workspace fallback](tui_evidence/screenshots/H016.png),
[failed run exiting zero](tui_evidence/screenshots/H028.png), and
[nonexistent session accepted](tui_evidence/screenshots/H036.png).

### Evidence quality and reruns

There are exactly 230 final-screen text captures and 230 raw logs, one for every combined
scenario. All 270 PNGs (the extra 40 are long-task checkpoints) were opened and verified with
Pillow after generation; none were corrupt or missing. The Python terminal/image dependencies are
loaded from a task-local directory under `%TEMP%`; the project's package environment was not
modified.

```powershell
python tests\tui_evidence_harness.py --out .\tui_evidence --only-domain HARNESS
python tests\tui_evidence_harness.py --out .\tui_evidence --reassess
```

`--reassess` re-applies the expected/actual oracles to saved evidence without launching Autocode.
`--append` and `--rerun-failures` support incremental follow-up after fixes.

### Original verdict tally

| Verdict | Count |
|---|---|
| OK | 26 |
| GAP | 10 |
| BUG | 12 |
| **Total scored scenarios** | **48** |

Plus 2 informational rows carrying evidence rather than a verdict (B7 — the verbatim report
line; G3 — no-op turn cost), for 50 table rows in all.
