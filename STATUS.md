# STATUS — live progress log (newest first)

Running log of the autocode IDE mission so any session/agent can pick up
without re-reading history. Mission: **native GPUI IDE indistinguishable from
the Cursor/Codex app feel, with t3code's multi-harness support; edge-to-edge
native (no drawn/nested UI); full native rust; cross-platform; every UI
iteration screenshot-tested.** Loops: cron `f9485f38` hourly :11 (mission
re-entry) + cron `7529f1ad` hourly :53 (progress check). Plan of record:
`PLAN.md` → `TODO.md` (Waves A–E) → `TESTING.md`; spec: `design/UI-SPEC-V3.md`;
research corpus: `design/research/INDEX.md`. New entries go directly BELOW
this header block.

---

## 2026-08-15 - WINDOWS COMPUTER MUTATION FAIL-CLOSED CORRECTION

- Review found that the earlier two-phase approval used pending JSON and approval markers under
  the model-writable workspace. A command could forge a marker or alter a request after review, so
  that mechanism was not a trustworthy human-approval boundary.
- The stable Windows MCP surface is now observation-only: status, allowlisted app discovery,
  bounded UI Automation inspection, and application-window screenshots. Prepare/execute mutation
  tools are neither advertised nor dispatched, and Autocode no longer trusts server-side approval
  for this provider.
- Invoke, Value, click, keyboard, restricted-YOLO, and approval/resume execution remain blocked
  until a guarded out-of-band broker binds approval to the exact action without model-writable
  files. The 2026-08-11 entry below is retained as history and is superseded by this correction.

## 2026-08-11 - SAFE WINDOWS COMPUTER USE FOUNDATION LANDED

- Registered the installed Playwright MCP in isolated, structured-snapshot mode and added a local
  Windows stdio MCP provider with six tools for status, app discovery, UI Automation inspection,
  bounded window screenshots, and two-phase Invoke/Value actions with element-scoped mouse and
  plain-text keyboard fallbacks.
- Added a fail-closed application allowlist, CAPTCHA/credential/payment-code hard denials,
  confirmation for sensitive actions, redacted expiring requests, restricted YOLO, one-shot
  approvals, emergency stop/resume, and append-only JSONL auditing.
- Human controls are available in the TUI through `/computer requests|approve|deny|stop|resume`;
  the model cannot create its own approval marker.
- Live safe acceptance: disposable Notepad was discovered, inspected, and captured to a 1438x673
  PNG; no click/type occurred and the exact process was closed. Windows MCP contract and focused
  Rust approval/config/TUI tests pass; `cargo check --all-targets -j 1` passes.
- Browser mutation remains intentionally staged: Playwright documents that origin options are not
  a security boundary and do not cover redirects. No hard website-allowlist parity is claimed yet.

## 2026-08-11 - TUI harness parity slice: completion, background agents, wake jobs, stations

- Audited the interactive surface against current official Codex, Claude Code, OpenCode, and Pi
  documentation; the claim-bounded matrix is `docs/TUI-HARNESS-PARITY-2026-08-11.md`.
- Added a slash command palette with filtering, arrow selection, and Tab insertion.
- Added background policy-tightened child agents: `/agent ...`, `/agents`, and
  `/agents cancel <id>`. Stable lifecycle state is visible and results enter parent history once.
- Added session-scoped `/wake`, `/loop`, and `/tasks`, plus durable append-only station messaging
  through `/station`, `/stations`, `/send`, `/inbox`, and automatic idle polling.
- Current source passes `cargo check --all-targets -j 1`. The pre-registry library executable
  passed 217 tests (0 failed, 1 ignored); the final focused test link is blocked by Windows
  `LNK1318 Unexpected PDB error; LIMIT (12)` under current resource pressure.
- Deployment boundary: the globally installed executable remains the older build. A release build
  was stopped when K: ran low on space and partial outputs were quarantined without replacing it.

## 2026-08-10 ~22:0x — fix round LANDED + INSTALLED: Windows spawn, chat framing, honesty, demangle, .env

- **All fixes from the behavior docs' top candidates are in the installed binary (21:50)**,
  full suite 235 green. Live-verified post-install:
  - **VERIFY lives on Windows**: new `src/sandbox_win.rs` (`windows-process (no OS
    confinement)`, honest reduced-guarantees, env-allowlisted children, tree-kill timeout,
    PATH×PATHEXT). Proven end-to-end: `run_command("python",["--version"])` →
    `is_error:false` → model observed `Python 3.12.4`. Old NullSandbox refusal is gone.
  - **Report honesty**: `verified=/finished=` printed, `edits_attempted=` labels, non-zero
    exit on hard error, `--workspace <missing>` = exit 2 (was: silent cwd fallback).
  - **Git Bash demangle**: `/plan …` recovered with a printed note + MSYS_NO_PATHCONV hint
    (live-verified from Git Bash).
  - **.env detection** (`src/envfile.rs` facade: env > ./.env > ~/.autocode/.env) wired into
    gateway + doctor + models; doctor now prints gateway base + source.
  - **Chat framing** (TUI-only `chat_mode` + system addendum; run/bench byte-identical) —
    unit-tested; live TUI confirmation pending a real terminal session.
  - Endpoint routing (`[endpoints.*]`, `name/model`) also ships in this binary.
- **New (pre-existing) bug isolated by the fix**: the `bash` baseline profile hardcodes
  `/bin/bash -c` — unusable on Windows; now fails with an actionable not-found instead of a
  generic denial. LAN gateway's `fast`/`coding` are small local models — plan-loop/empty
  final_text on multi-step tasks is model quality, not harness regression.
- `docs/SESSION-HANDOFF-2026-08-10.md` NEXT STEPS 1-5 complete; 6 partially (this entry);
  7 open (behavior-doc verdict flips, ConPTY e2e rig, doc-expansion resume, Windows
  zip/installer + CI).

## 2026-08-10 ~09:xx — bare `autocode` = interactive TUI; gateway env fixed; chat-turn cost case study

- **Interactive terminal session shipped** (`src/tui/{state,render,app}.rs`, ~1.6k lines + 20
  unit tests): bare `autocode` (TTY-gated; piped I/O still prints usage) opens a streaming
  session — one kernel session/event chain for the whole sitting, multi-turn history on
  `Agent` (bounded, repo-map sent once), Esc interrupt (drop-the-future cancel), ↑/↓ prompt
  recall, Alt+Enter multiline, `/models` (aliases + live gateway list), alias-resolving
  `/model`, `/clear`, skills via the shared `slash::dispatch`. Screen state is a pure fold of
  kernel events (tool lines show plaintext target + classify band off `EffectClassified`).
  VC-AC-1 re-verified (`cargo tree`: no `auto-core` package). 203 tests green; fixed a
  pre-existing frame-ordering race in `tests/agentd_bridge.rs` (assertions unchanged).
- **Gateway misconfig root-caused**: user env had `LITELLM_URL` (a name nothing reads, with a
  stray `/v1`) while the code default `localhost:4000` pointed at a dead port. Set
  `LITELLM_BASE_URL=http://192.168.0.157:4000` (User scope, via setx); `autocode models` now
  lists the LAN gateway's 12 aliases. Note: new terminals only — Windows Terminal tabs
  inherit the app process env.
- **"40,099 tokens for a hello"** — full case study in `docs/TUI-CONVERSATIONAL-TURNS.md`:
  AUTOCODE_SYSTEM mandates repo inspection + apply-gate retries ×2 + home-dir workspace
  (4,000-line `list_files` cap, twice, transcript re-sent per round) ⇒ 5 rounds/40k tokens
  for a greeting. Fix queued: TUI-only chat framing (skip apply/verify nudges on
  conversational turns + `augment_system` addendum); `run`/bench discipline untouched.
- In flight: named-endpoint routing (`[endpoints.*]` config → `name/model` ids, dormant
  unless configured) and workspace `.env` detection (read-side facade; `unsafe_code=deny`
  rules out `set_var`).

## 2026-07-13 ~21:3x — 62-min soak: sustained-use stability PASS (all 3 procs), leak fixes hold

- **Scope**: no source changes. Private stack (agentd :41330, standalone serve :41331, native
  GPUI IDE w/ embedded bridge :36039), scratchpad fixture repo, isolated HOME. Phase 1: 49 min
  WS churn vs serve — [create fake-agent worktree lane → attach → 2 turns → terminate] ×348,
  every 5th cycle + native chat turn (qwen3.6-local) + git.status/agent.health burst; **348/348
  cycles, 69/69 chats, 0 errors**. Phase 2: 13 min of the same churn pointed at the IDE's own
  embedded bridge — **93/93 cycles, 18/18 chats** — so the GPUI process itself carried load.
  Per-minute RSS/fd/threads CSVs for all 3 procs + lane count.
- **Verdicts** (full tables: `temp-research/soak-results.md`): **ide PASS** — bit-flat idle
  (180.6 MB/35fd/47thr over 49 min); +3.6 MB plateau under direct churn, fd/thr return to
  baseline (pending-map/queue fixes HOLD). **agentd PASS** — V8 sawtooth, two full GCs both
  returned to the same ~108 MB floor (not a leak; registry disposes sessions). **serve PASS** —
  ~24 MB plateau, +1.4 MB/30 min decelerating creep under churn (watch-note, re-check on a
  multi-hour soak). Worktree lanes never accumulate (max 1, end 0). **Zero panics** anywhere.
- **Teardown verified**: all run PIDs gone, 3 ports free, fixture pristine (441 lane branches
  pruned = every cycle accounted for), /tmp/agentd-* identical to pre-run baseline.
- **Follow-ups**: (low) cap agentd heap (`--max-old-space-size`) if co-hosted with the local
  model; (info) lane branches accrue without bound by design — consider opt-in delete-on-clean-
  terminate. Screenshot: `ide-native/soak-mid.png`.

## 2026-07-13 ~19:5x — Capture pass: `verified ✓` chip live-proven; taskplan rail re-check (honest gap)

- **Scope**: light capture pass only, no source changes. One long-lived native IDE instance,
  `~/.local/bin/autocode-ide` against a scratchpad fixture git repo, `AUTOCODE_IDE_AUTOCHAT`.
- **`tools` alias is currently broken** on the shared LiteLLM gateway: `chat/completions` 400s with
  `Invalid model name passed in model=tools_local` (a dangling `coding_pool`/`ocr_pool` fallback
  target with no `model_name: tools_local` entry — infra-side, outside this repo, already known per
  `tests/live-agent/unavailable-scenarios.json` in the fclawd harness). Restarted once with
  `AUTOCODE_IDE_AUTOMODEL=qwen3.6-local` instead (confirmed healthy + tool-calling via a direct
  `/v1/chat/completions` probe first) — one clean kill+relaunch, not repeated churn.
  `ide-native/verify-chip.png` recaptured: native `chat` "create add.py with an add function and run
  python3 -c to check it works" → **4 tool calls · 1 edits · 1 commands · chain ✓ · verified ✓** in
  the run Summary strip (`report.verified = Some(true)`, real `run_command` exit 0). Label: **verified**
  (not the unverified fallback — the model ran the check command on its own).
- **Taskplan rail**: no `propose_plan` call in this run (Plan rail showed only the context-assembly
  "Sources · N" panel, no "TASK PLAN" section) — honest skip per the capture brief;
  `ide-native/taskplan-rail.png` (captured at build time, 18:00 today) stands as-is.
- **Verification**: log grepped for `panic` — zero matches. `cargo test` at repo root: 87 passed
  (81 lib + 1 `agentd_bridge` + 5 conformance). `ide-native/cargo test`: 147 passed. Torn down after
  (IDE + agentd killed by pid, name-scoped; `mutter-x11-frames` pid 5304 untouched throughout).

## 2026-07-13 ~20:0x — FM-5 follow-up: honest `report.verified` signal (never forced)

- Closes the follow-up filed at the end of `temp-research/small-model-quality.md` (§5): a run
  can end `finished=true` with edits but zero verification commands run (`running_max`,
  `factorial`). This does NOT force loop behavior (no "refuse finish" gate) — it just tells the
  truth about what happened, same spirit as the existing ✅/⚠ testing bullets.
- **`src/agent.rs`**: `RunReport` gains `verified: Option<bool>` — `Some(true)` when the run made
  edits AND a `run_command`/`bash` call came back non-error (exit 0, the same `is_error = exit !=
  0` classification `run_and_format` already uses in `tools.rs`); `Some(false)` when edits
  happened but no command ran successfully; `None` when the run made no edits (nothing to
  verify). Factored into a pure `verified_from(edits, successful_command)` classifier with unit
  tests, computed from the real per-call `ToolResult` (`is_error`), never from the model's claim.
  Threaded into `report_json` (`src/server.rs`) as `"verified"`.
- **`IDE/PROTOCOL.md`**: documented `report.verified` in the `on_run_state` report shape.
- **`ide-native/src/app.rs`**: `RunSummary` carries `verified: Option<bool>` straight from
  `report.verified`; the Summary strip renders it next to the `chain ✓` chip via a pure
  `verified_chip` mapper — `Some(true)` → "verified ✓" (ok tint), `Some(false)` → "unverified ⚠"
  (warn tint), `None` → nothing rendered. +1 unit test on the mapper.
- **Gates**: serve `cargo test` 87 green (was 86, +1 `verified_from` test), conformance still
  5/5 (fabrication gate VC-AC-8 untouched — this only ADDS an honesty signal), clippy clean,
  native `cargo test` 147 green (was 146, +1 `verified_chip` test).

## 2026-07-13 ~19:1x — SMALL-MODEL path: failure-mode catalog + two targeted fixes (qwen3.6-local)

- **Alias ground truth**: `qwen3.6-local` is the healthy local alias (echoes its own id, clean
  function-calling). `qwen3.6-27b` SILENTLY falls back to cloud `tools_stable` — never use it
  for local claims. Prior "0/10 local" bench rows were 30× HTTP 503 (model down), not quality.
- **Baseline (today, model up)**: harness bench 8/8 PASS (`--limit 8 --rounds 18`); transcript
  probe (faithful loop replica) 6/6 on create-file / plan-build / multi-edit / subtle / multi-file.
  Catalog from real transcripts + `.auto/sessions` event chains, in
  `temp-research/small-model-quality.md`: FM-1 argv-as-one-string (`"args":"[-m, unittest, …]"`,
  6/41 rounds); FM-2 identical-failing-call retry loops; FM-3 propose_plan called 0/6 tasks even
  on an explicit multi-step task; FM-4 redundant re-reads; FM-5 finish-without-test-run
  (factorial: finished, commands=0).
- **Fix 1 — anti-fabrication hole closed (`src/tools.rs`)**: `RunCommand` did
  `as_array().unwrap_or_default()` — a stringified argv was silently DROPPED, running bare
  `python3`, which exits 0 → fake "tests passed" signal (VC-AC-8 hazard; plausible root cause of
  the live non-convergence loops). New pure `parse_command_args` rejects non-array argv and
  non-string items with the exact right shape in the message. +3 unit tests.
- **Fix 2 — small-model-hardened `AUTOCODE_SYSTEM` (`src/prompts.rs`)**: plan nudge imperative
  and positional ("FIRST tool call must be propose_plan" for multi-step); RIGHT/WRONG run_command
  argv example + compact edit_file example; anti-retry-loop and anti-re-read hard rules.
  config_version rotates automatically (CF2).
- **After (same sets)**: probe 6/6 PASS; `add` 8→4 rounds (0 tool errors, was 3), `two_bugs`
  10→6; **plan_build now calls propose_plan** (3 revisions, states advanced; a stale revision
  resend correctly rejected). Harness re-bench PARTIAL (stopped at 3/8 to time-box the GPU):
  add/is_even/max_of all PASS, is_even called propose_plan — first sighting in the real harness.
  Honest regressions: plan_build 5→14 rounds (mostly intended plan bookkeeping + persistent argv
  habit), running_max 7→10 (wrong-indent guess + two already-applied-edit resends, all correctly
  rejected; it finished without a verified test run — old code would have faked exit 0 there).
- **Model-side limits (can't prompt away)**: argv-string habit reduced not eliminated;
  occasional resend of applied edits (edit compiler is the guard); habitual re-reads. Follow-up
  filed in the doc: deterministic "no finish until verify ran exit-0" (cfg.verify exists) would
  close FM-5 harness-side.
- **Gates**: cargo test 86 green (was 83; +3), conformance 5/5, clippy clean, VC-AC-1 OK.
  Bench artifacts + full transcripts in scratchpad (`baseline.json`, `logs/*.log`).

## 2026-07-13 ~18:1x — task-plan checklist WITHOUT the kernel amend (TODO E4 interim)

- Shipped the t3code-style proposed-plan protocol as an EXTENSION tool — no kernel change:
  `propose_plan {steps: [{label, state: todo|doing|done}], revision}` in `src/tools.rs`, pure
  validator (`validate_plan`: 1..=20 steps, labels 1..=120 chars, closed 3-state vocabulary,
  strictly-monotonic revision per run), effect-FREE (`pure = true` in `manifest.toml`; declares
  zero effects, emits zero effects). Rejected plans return an explainable tool error, never render.
- Serve: `result_stats` attaches the ACCEPTED snapshot as `plan: {revision, steps}` on the
  enriched `tool_result` envelope (same honest side-map as bytes/diff-stat). Planner prompt gained
  a 4-line nudge (propose before multi-step work, bump revision as steps complete) — advisory only.
- Native: `TaskPlanState` + strict `parse_task_plan` (any malformed field ⇒ None) + shared
  `task_plan_supersedes` guard (latest strictly-greater revision wins, wave-e/01 §3); Plan rail
  gained a "TASK PLAN" checklist section (○ todo / ◐ doing / ✓ done + rev counter) ABOVE the
  context-assembly section; absent ⇒ section absent; reset on open_thread/new-run. A `task_plan`
  event arm is pre-wired for the canonical kernel event — migration is a parse-source swap.
- Gates: serve 83 (was 79; +4 validator tests), native 146 (was 143; +3 parser/guard tests),
  conformance 5/5 (fabrication gate intact — plan states only from real tool_call events),
  0 warnings both crates.
- LIVE: CLI `coding` run called propose_plan 3x (revisions on the hash chain). Native IDE:
  qwen3.6-local did the task but never called it — rail honestly showed context-assembly only
  (the expected small-model absence, wave-e/01 §6). `coding` via IDE hit a LiteLLM-side fallback
  400 (`coding_pool`→`tools_local` invalid — proxy config, not ours). `tools` alias: 2 live
  propose_plan calls → **`ide-native/taskplan-rail.png`** (TASK PLAN · rev 2, 3 ✓ steps, CONTEXT
  below). All IDE/agent processes torn down after.
- Docs: PROTOCOL.md (plan payload on tool_result + replay caveat), PATTERNS.md #22
  ([GAP]→[HAVE-via-tool]), TODO E4 (interim shipped; box stays open for the kernel amend),
  wave-e/01 §6b compatibility paragraph, PORTING-PLAN N2b residual superseded.

## 2026-07-13 ~16:5x — era-final judgment GREEN; flaky test fixed; converged

- Judgment: 4 YES + 1 MOSTLY per-screen; overall "indistinguishable at a
  glance"; all suites green (native 143 / serve 79 / webapp 74 / harness 373
  / perf ALL PASS); zero panics. Residuals = the known externally-gated set
  only (kernel TaskPlan amend; gh-auth live PR paths; gpui drag primitives;
  clipboard paste; small-model edit convergence). Evidence judge2-*.png.
- Flaky theme test fixed inline (OVERRIDE_LOCK mutex serializing the two
  THEME_OVERRIDE-touching tests; 6x reruns + full suite green).
- STATE: every buildable item in the mission is built, tested, screenshot-
  judged, and documented. Iteration continues only on new user input,
  external unlocks (gh auth, kernel amend approval), or new design drops.

## 2026-07-13 ~16:4x — ERA-FINAL JUDGMENT: cross-repo sweep GREEN + fresh multi-repo screenshot suite + verdict

- **Regression sweep — ALL GREEN (bench LAST, ports free):**
  - ide-native `cargo test` **143** (0 failed) · clippy 11 cosmetic style lints only
    (useless-conversion / complex-type / assert_eq-bool-literal / div_ceil — no correctness).
  - serve `cargo test` **79** (lib 73 + agentd 1 + conf 5) · clippy **clean (0)**.
  - webapp IDE `npm test` **74/74** · fclawd root `vitest` **373/373** (41 files).
  - `bench/agent-bridge/perf.mjs --check` **ALL budgets PASS** — bridge tax p95 **0.733ms**,
    input p95 **13.085ms**, create→attached p95 **0.598ms**, throughput **10.158 MB/s** (0 gaps,
    bytes match), concurrency-8 p95 **89.187ms**. Zero panics across every launch log.
  - **NB (one flaky test, NOT a regression):** ide-native `theme::tests::theme_pack_round_trips`
    fails intermittently under the parallel runner — a shared-global race on `THEME_OVERRIDE`
    (`set_theme_override_replaces_live_pack_without_restart` sets acc `#123456ff` mid-test while
    `theme_pack_round_trips` reads `ThemePack::current()`, which consults that same global). Passes
    single-threaded and 143/143 on 5 cold reruns. Product code is fine; the test needs a serial
    guard (`#[serial]`/mutex) or `current()` to not read the live override during tests. Report-only,
    left for the owner.

- **Fresh screenshot suite** (two scratchpad fixture git repos `repo-alpha`/`repo-beta` — each with
  a baseline commit, a feature branch, staged + unstaged + untracked changes; persistent agentd
  `AGENTD_REPO=$HARNESS`; native run on the live LiteLLM `:4000` gateway model `cerebras_free`;
  AUTO* hooks incl. AUTOADDPROJECT/AUTOSESSION/AUTOSCREEN/AUTOCHAT/AUTOEXPAND). Captured
  `ide-native/scratchpad`: `judge2-{home,active,review,thread,session1,turndiffs}.png`.
  - **home** — PROJECTS tree shows BOTH repos (repo-alpha active w/ green dot + repo-beta, each an
    expandable subtree, `+` add-project affordance) + composer `@`-attach injection + agent picker +
    Worktree toggle + `⑂ main · repo-alpha` status bar. Matches t3code hero structurally (sparser: 2
    fixtures, no thread history).
  - **active** — TWO cross-project git cards (`repo-alpha`/`repo-beta`, each `⑂ main · 3 files · +6 −0`,
    View diff) + a 2-session fake-agent roster (`⑂ agent/fake-agent/41ec…`, Stop/Open) + filter chips
    (All harnesses / fake-agent) + cross-agent Activity feed (empty — fake-agent emits no tool events).
  - **review** — the Review rail: Working-tree/Branch-range switch, checkboxed file list
    (`M src/ledger.rs`, `M src/lib.rs`, `? src/notes_ledger.rs`, +6 −0), Lane diff, Checkpoints
    (`#1 691090da turn 1`), Commit-message box + Suggest message, **Commit staged (3)**, greyed
    **Open PR**, and the honest **Pull request → "gh CLI not installed"** (gh-gated, never faked). The
    main pane also carries the t3-style **TURNS** per-turn card (`Turn 1 · (no file changes) · +0 −0`).
  - **thread** — a live native streaming run: user bubble, `Working for 0:46`, a real tool-call card
    (`◎ Read src/lib.rs · 138 B`), Permissions strip, Plan/Sources context rail (`Sources · 4`:
    system pinned / repo_map / obs0 / task, `~369 tok · headroom 63631`), Chat/Editor/Files tabs,
    `● Agent running · cerebras_free`.
  - **session1** — a fake-agent worktree session terminal (`model: alpha`, `mode: auto_accept_edits`,
    `FAKE READY`, breadcrumb + Files/Replay/Review/Terminate + roster) — proves worktree lane + mode
    injection over the PTY.
  - **turndiffs** — a POPULATED per-turn changed-files card was NOT reachable live: the local
    ~14B-class free model (`cerebras_free`) read the files but never converged on a clean edit-cr
    within the capture window (looped past 1:19). The per-turn card *structure* is proven by the
    review capture's TURNS section + `turn_card_diffs`/`agent.checkpoint_diff` unit tests. Honest gap:
    small-model edit-convergence, not the UI.

- **Per-screen verdicts** (vs "a Cursor/Codex/t3code user couldn't tell it apart"):
  home **YES** · active **YES** · review **YES** (best-in-suite; commit box + PR honest state +
  turn card) · thread **MOSTLY** (streaming + tool card + Plan rail all real; still Chat + context-rail,
  not Cursor's simultaneous Chat+Editor 3-pane) · session **YES**. Overall **MOSTLY-YES**: the
  multi-repo shell, cross-project git/roster, review rail and streaming thread are indistinguishable
  at a glance; what still gives it away is CONTENT RICHNESS on a bare 2-fixture workspace + a few
  externally-gated rungs, not the frame.

- **Residual gaps (all externally-gated / predicted; nothing NEW):**
  (a) TaskPlan `plan_step` kernel spec-amend (E4) — awaits user's decision to file upstream;
  (b) PR Address/Reply reviewer-loop UI — backend RPCs shipped, live path needs a real `gh` + PR
  (gh absent here, so verified only to the honest "gh CLI not installed" state);
  (c) gpui drag primitives (D1 resizable rails / D2 pane drag / D3 shared tab-row);
  (d) clipboard-image paste (E12); (e) small-model edit-convergence (product-adjacent, not UI).

- Teardown clean: no autocode-ide/agentd/fake-tui procs, ports 41230/41231 free, `mutter-x11-frames`
  never touched, no Xvfb/xmessage spawned.

## 2026-07-13 ~16:0x — PR reviewer-loop backend LANDED + latent gh bug fixed

- pr.status / pr.comments / pr.comment_reply shipped (gh-gated -32095,
  pure-fn parsers on canned JSON, pr_reply audit line, VC-AC-16 scan
  extended to all three; 79 serve tests, clippy clean). Reviewer-loop UI
  waits on ide-native (MR2 owns it).
- The new agent caught a LATENT bug: git.pr_create invoked `gh -C <ws>` but
  gh has no -C flag (would fail once gh is installed) — fixed inline by
  orchestrator to current_dir(workspace); suites re-verified green.

## 2026-07-13 — serve: PR reviewer loop LANDED (wave-e/03 §reviewer-loop)

- Three new `serve` RPCs on the human-only dispatch, closing the DESIGN-DELTA-1635
  `prState` lifecycle (null → creating → open) past `git.pr_create`:
  - `pr.status {branch?}` → `{state:"none"|"open"|"merged"|"closed", number?, url?,
    title?, review_decision?, comments_count?}` — `gh pr view --json …`; no PR →
    `{state:"none"}` (not an error).
  - `pr.comments {number}` → `{comments:[{id, author, body, path?, line?, created_at,
    resolved?}]}` — merges REST review- + issue-comments, newest 100, honest omission
    (issue comments lack path/line; `resolved` never faked — REST has no such field).
  - `pr.comment_reply {number, comment_id?, body}` → `{url}` — human-only WRITE, same
    trust+audit as `git.commit`: appends `op:"pr_reply"` to `.auto/repo-ops.jsonl`.
    comment_id ⇒ review-comment reply, else issue comment.
- gh absent → structured `-32095` on all three (never a fabricated PR/comment, VC-AC-18);
  gh-output parsing factored into pure fns (`pr_status_from_gh`, `parse_pr_comments`,
  `extract_html_url`) tested against canned JSON.
- VC-AC-16 conformance scan extended to all three methods (agent path can't reach them).
- Docs: PROTOCOL.md rows + `-32095` note; VC-AC-16/18 rows in 06-ROADMAP.
- Tests: 79 total (lib 73 = prior 67 + 6 new; agentd 1; conf 5), clippy clean. gh is
  absent on this box → the live gh paths are structurally verified only (pure-fn +
  presence-detection + arg/shape + audit-append tests; no network, no real gh calls).

## 2026-07-13 ~15:31 — mission tick: multi-repo option (a) wave MR1 dispatched

- The last major t3 pattern begins: project model (projects.rs), N in-process
  serves (bridge multi-instance), per-project RPC conns, Open Folder ADDS a
  project (kills the re-exec), sidebar PROJECTS lists all open projects.
  Stepwise anti-stall brief. MR2 (roster merging, per-project git cards,
  routing polish) follows.

## 2026-07-13 ~15:0x — multi-repo design ready + option-c unpin LANDED

- Design 04 recommends option (a): N serve instances managed by the native
  app (mirrors t3code's per-project workspaceRoot; avoids protocol-wide
  workspace_id churn); VC-AC-19..22 specified; risks listed. Key finding:
  today's "multi-repo" literally re-execs into a new OS window.
- Option (c) unpin landed NOW by orchestrator: agent.create accepts explicit
  `repo` for worktree lanes (absolute existing dir, else fallback; agentd
  validates). serve 73→? tests: 67 unit +1 bridge +5 conformance green,
  clippy clean. PROTOCOL row updated. External agents can now lane into ANY
  local repo from one window — native chat/git stay workspace-bound until
  option (a).

## 2026-07-13 — one-window multi-repo design (PATTERNS.md #23 / TODO.md E9)

Drafted `docs/plans/wave-e/04-MULTI-REPO-DESIGN.md`, design-only (no code). Grounded in the actual
contract: `IDE/PROTOCOL.md` is one-`serve`-per-workspace, `ServerState` (`src/server.rs`) holds a
single `workspace: PathBuf`, and today's "multi-repo" (`open_folder_at`, `ide-native/src/app.rs`)
just re-execs the binary into a second OS window — confirming PATTERNS.md #23's "multi-repo =
multiple app windows" framing is exactly what's shipped. Also found the daemon-layer capability is
already there but pinned off: `agent_dispatch`'s `create_params` hardcodes the agentd `workspace
{repo}` to serve's own root even though the agentd wire protocol accepts an arbitrary `repo` per
session. Analyzed three options — (a) N `serve` instances managed by the native app (roster becomes
a t3code-style two-level PROJECTS tree, per `ui-research/t3code/CODE-REUSE.md` reuse #1 —
`OrchestrationProject` schema copy-direct, `Sidebar.tsx` behavior translated to GPUI), (b) serve
learns multi-workspace natively (protocol change touching ~15 RPCs), (c) status-quo native +
external-only multi-repo (one-line `create_params` unpin, partial). Recommended **(a)**, with (c)'s
unpin landed first as a free immediate step it later subsumes — (a) reuses the existing
one-workspace contract N times rather than adding a scoping dimension to every RPC, and matches
t3code's actual shape (per-project `workspaceRoot`, not one server juggling N roots). Wave plan:
one serve-side line (`agent.create` gains optional `repo`), the rest is native-only (`bridge.rs`
Bridge-per-project, `rpc.rs` one client per Bridge, PROJECTS tree, session/git/config.get/
model.catalog routing keyed by `project_id`). Four new VC-AC tests scoped (19-22: repo unpin,
dual-bridge spawn, cross-project event isolation, bridge teardown). Honest risks flagged: port
probe TOCTOU at higher N, per-project Tokio-runtime resource cost (unmeasured, needs a bench),
native-side event-stream backpressure under N concurrent producers, and agentd multi-repo session
accounting being unexercised. No `ide-native`/`src/server.rs` code touched — design doc only.

Shipped `attachment.save {session_id?, name, data_base64}` → `{path, bytes}` on the serve bridge
(`src/server.rs`), the composer-paste backend flagged as the cleanest copy-direct target in
`ui-research/t3code/CODE-REUSE.md` (reuse #2). Ported from t3code's `attachmentStore.ts` (109 LOC)
+ `attachmentPaths.ts` (28 LOC): the safe-extension allowlist and traversal-safe path handling
carry over; adapted (not copied verbatim) because t3code always writes under a server-minted UUID
and only reads the caller's filename for its extension, while this slice keeps the human-supplied
name for the composer's `@{path}` reference — so the sanitizer reduces a name to its last path
segment (t3code's `a/../b.png` → `b.png` normalize-then-keep choice, same outcome) rather than
reusing `resolveAttachmentPathById`'s UUID-keyed lookup. `fs.write` trust category: no
maker/checker, no kernel events, refuses on an unwritable workspace. Decoded-size cap 8 MiB,
allowlist `png/jpg/jpeg/gif/webp/pdf/txt/md`, collisions get t3code-style `-1`/`-2` suffixes.
`base64 = "0.22"` added as a direct dependency (was already resolved transitively in
`Cargo.lock`, so no new crate fetch). `IDE/PROTOCOL.md` row added. 9 new tests (allowlist reject,
traversal-name sanitize, collision dedupe, size cap at/over, garbage base64, shared-scope default,
unwritable-workspace refusal, segment-sanitizer unit test): `cargo test` 64 → 73 passed, `cargo
clippy --all-targets --all-features -- -D warnings` clean. Did not touch `ide-native/` (owned by
another agent) or `manifest.toml` — like `git.commit`/`git.pr_create`, this is a human-only RPC
surface, not an agent-invokable kernel tool, so it carries no manifest effect declaration.

## 2026-07-13 ~14:0x — ui-research corpus image top-up (t3code + Codex pixels folded in)

Folded three post-build inputs into `ui-research/`. **(1) t3code visuals:** copied 4 real frames
into `ui-research/t3code/images/` (hero multi-repo workspace, engine/model two-pane picker, session
roster + tool-calls, + the marketing-mock commit card w/ its "not a raw screenshot" caveat) and
rewrote the t3code README's visual sections from `temp-research/t3code-ui.md` — real surfaces now,
plus a pointer to `CODE-REUSE.md` and the source-checkout path it names
(`/home/bs01763/projects/ai/autocode-full/research-components/t3code`). **(2) Codex visuals:** copied
the 17 new `codex-*` frames (11 video + 6 first-party docs) into `ui-research/codex-app/images/` (18
total w/ the sketchnote) and updated the README from the Visual addendum, incl. every [visual
correction]: permissions = 3 Settings toggles (not a below-composer 4-way radio), below-composer =
`Local|Worktree|Cloud` locality + env/branch, Extra High effort tier, glyph-based thread status,
Computer Use + full in-app browser + multi-agent subagent tabs. **(3) PATTERNS.md:** corrected the
permission-ladder entry (#4 — ours keeps the real-`flag_sets` mapping, but the Codex source
attribution is now a 3-toggle Settings variant) and the context-meter entry (#10 — we do NOT lead:
t3code's composer *shows* a ring `85` in the hero, yet the March checkout's web app had zero UI
consumer of the token-usage event — both cited honestly); added 4 new patterns: **#23 one-window
multi-repo** (GAP, what-would-change scoped), **#24 inline per-turn diffs** (WIRE —
`checkpoint_diff`/`turn_label` already carry it), **#25 subagent orchestration** (GAP — no subagent
primitive), **#26 image paste** (GAP w/ `attachmentStore.ts` ~137 LOC copy-direct target). Corrected
`t3code-features.md`'s multi-repo row (under-researched → confirmed real, one-window, cited). Refreshed
`design/research/INDEX.md` (new t3code + Codex image sections, 26-pattern count) + the ui-research
README/at-a-glance counts. **Final per-app image counts: cursor 22 · codex-app 18 · t3code 4 ·
our-app 26.** COPY only (originals untouched in `design/research/images/`); no git writes.

## 2026-07-13 ~13:53 — probe: codex pixel capture delivering

- 10+ real Codex app images landed (doc screenshots: review panel, multitask
  projects, computer-use approval, in-app browser; video frames: settings/
  permissions, multi-agent subagents). Addendum in progress. After it lands:
  ui-research/ top-up (t3code images + UI companion + CODE-REUSE pointers +
  PATTERNS.md corrections incl. multi-repo + inline per-turn diffs).

## 2026-07-13 ~13:0x — t3code source checkout hunted down; CODE-REUSE.md built

Hunted for a local t3code source checkout so we could stop guessing from the fclawd analysis docs.
Found it fast: `/home/bs01763/projects/ai/autocode-full/research-components/t3code` — a real clone
of `pingdotgg/t3code` (origin verified), but **shallow, single-commit, dated 2026-03-21** — predates
T3 Connect (per our own `t3code-features.md`, that shipped in July 2026 nightlies), so remote-pairing
source isn't actually on this machine. Wrote `ui-research/t3code/CODE-REUSE.md`: full repo structure
map + a reuse table for all 8 open items (plan/build mode, event-log/afterSequence, remote pairing,
multi-repo, image paste, custom models, context meter, session sharing), each verified against actual
source (not just the analysis docs) with file paths + LOC + copy-direct-vs-translate calls. Biggest
finding: **multi-repo (E9) is NOT under-researched** — t3code's `OrchestrationProject` schema +
Sidebar already support N repos per server instance; our TODO.md's "under-researched" flag was wrong.
Also confirmed context-meter has a backend event (`ThreadTokenUsageUpdated`) but **zero UI consumer**
anywhere in the web app, and session sharing is a confirmed mutual gap (nothing to reuse). Terminal
subsystem (~1.6K LOC) and provider/driver-registry (~6.8K LOC, mostly `ClaudeAdapter.ts`/`CodexAdapter.ts`)
both compared against fclawd's existing substrate/profile-engine code — registry confirmed as a
deliberately-rejected pattern (SDK-session-to-event mapping), not a reuse target. No git writes.

## 2026-07-13 ~12:5x — ui-research/ look-feel corpus built

Built the self-contained **`ui-research/`** folder so a fresh session reading only it
understands all three source apps' look/feel + how each adopted pattern maps onto our system.
Structure: top `README.md` (mission + contents map), **`PATTERNS.md`** (the heart — 22 patterns
each as source app + image/section ref · how it looks there · our component/RPC/event names +
file pointers · shipped/partial/open status; covers roster/spine, steer-vs-queue, permission
ladder, worktree lanes, checkpoints, Best-of-N, review rail + inbox, cost/context meters,
streaming, tool cards, activity feed, fleet view, palette, collapsed rail, theming,
notifications, titles, session restore, plan rail + a rejected-for-v0 ledger), and per-app
READMEs under `cursor/` · `codex-app/` · `t3code/` · `our-app/`. **Images COPIED (originals
untouched):** cursor 22, codex-app 1 (sketchnote), t3code 0 (`images/` empty + honest "no public
pixels; visual companion incoming" note — `temp-research/t3code-ui.md` still not landed at build
time), our-app 26 (14 `mock-*.png` design renders + 12 freshest native captures: `judge-*` /
`dense-thread` / `depth-firstrun`) + `mock-computed.json` (tokens). Distilled from `cursor-ui.md`,
`codex-app-ui.md`, `t3code-features.md`, `system-capabilities.md`, and the `UI-SPEC-V3.md`
synthesis. `design/research/INDEX.md` gained a pointer to the new folder. No git writes.

## 2026-07-13 ~12:4x — reference-corpus completeness pass

- User asked: do we have the FULL look/feel reference for all three sources?
  Answer: descriptions complete for all three; visuals uneven (Cursor strong
  22 imgs; Codex app 1 sketchnote; t3code zero). Dispatched two capture
  agents: codex-app pixels (video frame extraction + screenshot sweep, AI-
  illustration filtering) and t3code visual companion (temp-research/
  t3code-ui.md + t3code-* images + visual-deltas-vs-our-IDE list).

## 2026-07-13 ~11:5x — Docs consolidated; handoff ready (mission wrap)

Consolidation pass over the whole doc set so any future session picks up cleanly. No code touched;
no git writes. Changes: **README.md** rewritten to the dual reality (harness extension + native
GPUI IDE), the one command, the kernel←serve←agentd←TUIs / ide-native-in-process architecture map,
a doc index, the four-suite + perf verification quickstart, and an honest current-state paragraph.
**TODO.md** gained an **OPEN ITEMS** block at the very top (externally-gated: TaskPlan kernel
spec-amend `docs/plans/wave-e/01` awaiting user decision, PR-reviewer loop `design 03` remainder,
per-tool token fields closed as honest-omission · gpui-bound: drag rails / pane swap / shared tool
tab-row · nice-to-have: X11 capture hygiene, remaining t3 GAP backends); the stale D6 "clipboard not
implemented" note corrected (Wave L shipped it). **TESTING.md**/**PLAN.md** reconciled to reality
(native 120 / serve 64 / webapp 74 / harness 373; Waves A–E gate status dated). **ide-native/README.md**
rewritten dev-facing (build/run/test, the full AUTO* hook catalog, the capture recipe + X11 hazards,
the `src/` module map). **design/research/INDEX.md** gained the later-wave capture sets
(judge-/dense-/depth-/mh-/wave*-/tooling-*). **docs/plans/wave-e/README.md** added as a small index.

**Re-judgment verdicts (2026-07-13, vs `design/parity/mock-*.png`):** first-run **YES**; thread +
per-tool stats **YES on substance** (numbers verified at the WS wire, not just pixels); active
**MOSTLY** (single real harness → single card, tier chips honestly absent for a descriptor-poor
catalog); settings **MOSTLY** (effort subtitles/segmented render only against a catalog that ships
effort descriptors — honest omission, path unit-tested). Residual tells are content-density that
only populates against a descriptor-rich cloud catalog, never a missing frame; nothing per-tool is
fabricated. **Gates all green:** native 120 / serve 64 / webapp 74 / harness 373; perf all budgets
pass. **Externally-gated backlog stands** (TaskPlan kernel amend, gh-gated PR-reviewer loop,
gpui-bound drag polish). This is the reload point — see `.planflow/HANDOFF.md` + `TODO.md` OPEN ITEMS.

## 2026-07-13 ~11:3x — Scoped re-judgment: 4 changed screens (density/stats/settings/first-run)

Re-judged ONLY the four screens the density/enrichment/settings-depth/first-run
waves touched, against the bar "a Cursor/Codex user couldn't tell it apart".
Live pass on `DISPLAY=:0` from scratchpad fixtures (empty `firstrun-repo`;
`fixture-repo` = 2 commits + 1 uncommitted `src/main.rs` edit); PRIVATE agentd
on 42021 (own process group, `AGENTD_REPO`=harness); torn down fully after.

**Verdicts (vs `design/parity/mock-*.png`):**
1. **First-run — YES.** `rejudge-firstrun.png` captured LIVE (fresh empty
   workspace). "Get started" onboarding card with three REAL actions (Create
   first thread / Open a folder / Browse agents) + Ctrl+P hint, replacing the
   bare RECENT empty state; Threads 0, "No threads yet", single navy-glass
   titlebar edge-to-edge. The mock never depicts a true-empty state, so ours is
   a purposeful superset — reads like Cursor's empty state.
2. **Thread (per-tool cards + stats) — MOSTLY→YES on substance.** 3-pane
   Chat|Editor|Plan, expanded per-tool groups, Plan/Sources rail with real
   anchors, status-bar `{tok} · {ctx}%`. Tool-card stats verified at the WIRE
   (see below), not just pixels.
3. **Active — MOSTLY.** Harness-COLOUR-coded live feed (AUTOCODE blue / FAKE
   AGENT pink, tinted left-borders + uppercase tags + `tool·read_file` verbs),
   filter chips, git card (`master · 2 files · +2 −0 · View diff`), fleet card
   with phase + Waiting + Stop/Open. Tell: with one real harness the grid is a
   single card (mock = 2×2), and AC-1 tier chips / per-card progress are
   honestly ABSENT (fake-agent's catalog ships no tier/effort descriptors; the
   no-fake-progress rule holds). Populates to the mock only against a
   descriptor-rich cloud catalog.
4. **Settings — MOSTLY.** `depth-settings.png`: descriptive model radio-row
   list (beta ✓), default-harness chip, three PERMISSION preset cards
   (Read-only / Balanced DEFAULT / Full access 🔒-gated), Allow-Full-access
   toggle, RUN CONFIG. Dark/Light flip proven (`judge-settings-light.png` =
   clean light theme). Tell: model-row effort SUBTITLES + Low/Med/High
   segmented render only when the catalog advertises effort levels — honestly
   absent for fake-agent (path unit-tested). Double titlebar on X11 SSD persists
   (unavoidable here; fine on Wayland/macOS/Windows).

**What actually renders on tool cards (the "12.4k tokens" honest fix):** WS
probe of the serve bridge running a real groq_free tool loop
(`scratchpad/wsprobe2.py`) captured the enriched `tool_result` envelopes on the
wire: read→`bytes:32,lines:3` and `bytes:254,lines:12`; edit_file→
`insertions:1,deletions:0`; run_command→`bytes:53,exit_code:0`; run done→
`tool_calls=4 edits=1 commands=1 in=4477 out=348`. So the native card renders
(code-verified `tool_stat_els`/`parse_tool_result_stats`): reads/list/grep →
real `fmt_bytes` output size (NO token estimate — the mock's fabricated "12.4k
tokens" is replaced by a truthful byte size, or omitted when unknowable);
edits → real `+A −R`; commands → real exit-code. Aggregate model tokens render
in the status bar / Plan rail where they're actually known. Every number is
real; nothing per-tool is fabricated.

**Gates:** ide-native `cargo test` **120** / autocode serve **64** (58 lib + 1
agentd_bridge + 5 conformance), 0 failed, zero panics in any run log.

**NEW finding (ranked #1, ENVIRONMENTAL — not an autocode regression):**
mid-session, `mutter-x11-frames` (pid 6542) EXITED on its own and gnome-shell
did not respawn it — after which the X11 compositor stopped mapping ANY new
top-level window (confirmed generically: even a plain `xmessage` opens
`IsUnMapped`). This is the documented "X degrades over a session" hazard, now
shown to be a global new-window MAPPING wedge (SSD frames can't be allocated),
not just xdotool-injection rot. It blocked fresh live captures of
thread/active/settings after `rejudge-firstrun.png`; those three were judged
from the most-recent same-build captures (`dense-thread` 08:08 shows the Wave-J
enriched cards, `dense-active` 08:08, `depth-settings` 08:58) + the wire probe +
source. I never signalled pid 6542 (my kills were name-scoped to
autocode/Xvfb/xmessage); its death was independent. Mitigation for future
capture passes: one long-lived IDE instance, minimal launch/kill churn, capture
early. Otherwise **no new product findings — the externally-gated backlog
stands** (TaskPlan kernel amend, gh-gated PR reviewer loop, gpui drag polish).

## 2026-07-13 ~11:2x — the 'zombie' Wave D agent completed (6.1h run)

- The Wave D agent declared stalled at ~04:40 was actually alive at extreme
  slowness; it completed after 6.1h, merging cleanly around all concurrent
  work ("kept all their edits"). Bonus: D2 done more elegantly (Esc
  MINIMIZES a running Best-of group to an ACTIVE NOW chip). waved-stream.png
  PASS (mid-stream caret), waved-hints.png PASS. Tree verified green after
  the merge: native 120 / serve suites green. NOTE: it killed the agentd on
  41631 during teardown (its brief predated that port's protection) — that
  daemon was test infrastructure; no impact.
- Scoped re-judgment (4 changed screens) still running against the merged
  build.

## 2026-07-13 ~10:53 — steady state: all green, queue empty

- Consolidated re-check: native 120 / serve 64 / webapp 74 — all green.
  Autonomous queue EMPTY. Awaiting user: TaskPlan kernel amend proposal,
  gh-gated PR reviewer loop, gpui-bound drag polish. Loops idle-armed.

## 2026-07-13 ~09:5x — Wave L: judgment residuals — overlay headless-capture tooling + theme clipboard DONE + live pass

- **Overlay headless-capture tooling.** Root-caused why a state-injected overlay never appeared in a
  headless screenshot (GUI key/mouse injection is dead on the capture X env, so a real Ctrl+P click
  isn't available — state injection via `AUTOCODE_IDE_AUTOSCREEN` is the only lever). It was NOT a
  repaint/scheduling problem — `render()` was already re-running repeatedly (RPC-cascade
  `cx.notify()`) and its returned element tree already included the overlay every pass, confirmed via
  targeted instrumentation (since removed). The real bug: the overlay backdrops'
  `div().absolute().size_full()` resolved to zero size on the first frame they were conditionally
  introduced without a real click/resize behind them; an unconditional or resize-triggered
  `.size_full()` div painted fine, the identical div behind `.when(state, …)` opened via a windowless
  mutation did not. `.inset_0()` (edge-anchored, not measured) fixed it immediately, same frame.
  Applied to every conditionally-opened full-bleed overlay backdrop (`render_palette`,
  `render_shortcuts_sheet`, `render_best_of_modal`, `render_replay_overlay`,
  `render_open_folder_modal`, `render_project_picker`, `render_agent_picker_popover`) — matching the
  pattern the titlebar-menu/notif-popover backdrops already used successfully. `AUTOSCREEN` gained
  `palette`/`shortcuts` targets (state stashed at connect, applied through the real
  `open_palette`/`show_shortcuts` path on the next windowed `render`, since the connect handler has no
  `Window`); `AUTOBESTOF=select:<prompt>` opens the Best-of-N Select modal without launching or
  auto-picking.
- **Theme clipboard variant.** Settings' Portable theme row gained "Copy theme JSON" (clipboard write
  of `ThemePack::current()`) and "Paste theme" (clipboard read → the same schema-versioned
  `ThemePack::parse` the file loader uses; invalid = toast + ignore). A valid paste applies live (no
  restart, via a new `theme::set_theme_override` — `THEME_OVERRIDE` moved from a bare
  `OnceLock<Option<ThemePack>>` to `OnceLock<RwLock<Option<ThemePack>>>` since a live re-paste needs
  more than one `OnceLock::set`) and persists to `theme.json`. File export/import unchanged.
- **Gates:** ide-native `cargo build` **0 warnings**, `cargo test` **120** (119 + 1 new:
  `set_theme_override_replaces_live_pack_without_restart`).
- **LIVE pass** (`DISPLAY=:0`, scratchpad `tooling-fixture` git repo; PRIVATE agentd on 42010 in its
  own process group, pointed at the real harness repo so claude-code/codex show as installed):
  `ide-native/tooling-palette.png` (`AUTOSCREEN=palette` → the rendered command palette over a dimmed
  Home), `ide-native/tooling-bestof.png` (`AUTOBESTOF=select:…` → the Best-of-N Select modal, 2 of 5
  combos pre-checked, "Launch 2 lanes", Select phase only — nothing launched). Also re-confirmed
  `AUTOSCREEN=settings` still works (unaffected — a top-level screen swap, not an overlay) and now
  additionally shows the new Copy theme JSON / Paste theme buttons. Torn down fully; mutter pid 6542
  and the concurrent session's agentd on 41631 left untouched. Details: `ide-native/PORTING-PLAN.md`
  Wave L; TODO.md ticked.

## 2026-07-13 ~09:0x — Wave K: judgment residuals #7 (settings depth) + #9 (first-run) DONE + live pass

- **#7 settings depth (ide-native):** MODEL & HARNESS is now a descriptive model radio-row list for
  the default agent (id + effort/speed tag + context-window subtitle when the catalog knows them,
  honest absence otherwise; ✓ on the selected row) reusing the picker's `pick_model` path; a
  reasoning-effort segmented control that renders only when the catalog carries ≥2 effort levels
  (`effort_choices`); a default-harness chip that opens the picker; and PERMISSIONS as the three
  preset cards (Read-only/Balanced/Full access) mapped 1:1 onto the runtime-mode ladder
  (`PERMISSION_PRESETS`/`mode_preset`→`set_mode`, per-agent persisted; Full access respects the opt-in
  gate → 🔒 until unlocked). Mode-less native agent → honest note, no fabricated cards. PERMISSIONS
  reordered above RUN CONFIG to match the mock. Every control drives a real path — no fake toggles.
- **#9 lived-in first-run (ide-native):** a fresh workspace with zero sessions shows a compact "Get
  started" onboarding card on Home in place of the bare RECENT empty state — real actions only
  (Create your first thread → focus composer; Open a folder → the modal; Browse agents → picker) + a
  Ctrl+P/Ctrl+Shift+P hint. Suggestion chips unchanged.
- **New pure logic (agents_state.rs), unit-tested:** `PERMISSION_PRESETS`+`mode_preset`,
  `effort_choices`+`effort_rank`, `fmt_context_window` (+`ModelOption.context_window`, tolerant
  parse). ide-native `cargo test` **119** (116 + 3 new); `cargo build` **0 warnings**. Kernel
  invariants untouched (client re-presentation of existing agentd catalogs/modes only).
- **LIVE pass** (`DISPLAY=:0`, isolated scratchpad repo with copied `profiles/` so the fake-agent
  profile loads; PRIVATE agentd on 41941, own process group): `ide-native/depth-settings.png`
  (fake-agent default → alpha/beta radio list w/ beta ✓, fake-agent default-harness chip, three preset
  cards with Balanced active + DEFAULT badge and Full access locked 🔒; effort segmented + context
  window honestly absent — fake-agent's synthetic catalog carries no descriptors),
  `ide-native/depth-firstrun.png` (empty scratchpad → the onboarding card + three actions + hint).
  Verdict vs `design/parity/mock-settings.png` + `mock-fresh-home.png`: preset-card language +
  onboarding actions match; the mock's effort subtitles + Low/Med/High segmented need a catalog that
  ships effort descriptors (path unit-tested; honest omission live). Torn down fully — mutter pid 6542
  and the concurrent session's agentd on 41631 left untouched.

## 2026-07-13 — serve-side tool_result stat enrichment (landed)

- Shipped the serve/agent half of the per-tool card numbers. autocode's own
  tool layer now publishes honest, computed-from-real-output stats per
  `tool_result`; the IDE's existing tolerant `parse_tool_result_stats` reads
  them. No kernel change (the `ToolResult` event still carries only a digest —
  the agent keeps a `call_id → stats` side-map that the serve bridge merges
  onto the forwarded `kind` payload as additive top-level fields).
- Fields per tool (honest only, absent when not knowable): read_file →
  `{bytes,lines}` from the raw cached content; list_files/grep →
  `{bytes,lines}` from the result body; run_command/bash → `{bytes,exit_code}`
  (exit parsed from autocode's own `exit {N}` summary, omitted when staged);
  edit_file/write_file → `{insertions,deletions}` via a documented multiset
  line diff (`tools::diff_stat`), omitted on a no-op/rejected edit. No `tokens`
  field — model-side, not knowable, never faked.
- Touched src/tools.rs (pure `diff_stat` + tests), src/agent.rs (stats
  computation + `tool_stats()` side-map, `dispatch` now returns the outcome),
  src/server.rs (`merge_into_kind` in the on_event tap). Backward compatible;
  chain/digest untouched (enrichment is on the wire copy only).
- Gates: cargo test 64 (was 58; +2 diff_stat, +4 agent stat-shaping),
  conformance 5/5 green, clippy clean. IDE/PROTOCOL.md envelope notes updated.

## 2026-07-13 ~09:11 — mission tick: residuals #7/#9 + tool_result enrichment

- CORRECTION: per-tool card numbers do NOT need kernel fields — tool_result
  payloads come from autocode's own src/tools.rs. Dispatched serve-side
  enrichment (bytes/lines/exit_code/diff_stat, honest-only, no fake tokens).
- In parallel (ide-native): judgment residual #7 settings depth (descriptive
  model radio-list + effort segmented + permission preset cards, all driving
  real behavior) and #9 lived-in first-run (onboarding card, real actions).
- Remaining after these: plan checklist (kernel amend, drafted, awaits
  user), PR reviewer loop (gh RPCs), gpui-bound drag polish, overlay
  capture tooling.

## 2026-07-13 ~08:10 — Wave J: judgment-density closeout (gaps #2–#6) DONE + live pass

- The final-judgment pass ruled the shell "indistinguishable at a glance" — the tells were CONTENT
  density. This wave closes the data-already-flowing gaps:
  - **J1 rich per-tool cards** — `ToolRow` grew `result_tokens`/`result_bytes`/`diff_stat`, folded
    from the `tool_result` payload (`parse_tool_result_stats`, tolerant of several honest spellings;
    content length → output size). `tool_stat_els` renders an edit diff-stat `+A −R` + a real
    token/size label on both the light read-line and the bordered card — present ONLY when the
    payload carried it (no estimates; native groq_free reads carried none → honestly omitted live).
  - **J2 3-pane thread** — Chat|Editor|Plan already renders when the editor pane is open + a plan
    exists; fixed the long thread title bleeding across panes (clip + ellipsis).
  - **J3 composer ladder** — the THREAD composer now carries the ladder (permission-mode rung with
    its LABEL, worktree pill, agent·model picker with the model's `⚡` reasoning-effort chip) that
    previously only lived on Home.
  - **J4 fleet reasoning-tier chip** — `fleet_card` gained a `tier` param (`⚡ tag` when the profile
    catalog advertises one; honest omission; no-progress-bar rule kept; 2-col grid already existed).
  - **J5 per-harness feed colour-coding** — activity rows tinted (coloured left-border) + a
    colour-tagged uppercase harness label (`harness_tag` off `harness_palette_index`).
- **Screenshot affordance:** `AUTOCODE_IDE_AUTOEXPAND=1` (inert unless set) expands tool groups +
  opens the editor pane at run-done for a headless dense capture. No product-behaviour change.
- **Gates:** cargo build **0 warnings**; ide-native **116** tests (113 + 3 new pure tests:
  `tool_result_stats`, `fmt_bytes`, `harness_tag`). Kernel invariants untouched.
- **LIVE pass** (`DISPLAY=:0`, scratchpad `dense-fixture` git repo, native serve + fake-agent,
  groq_free; PRIVATE agentd on port 41930): `ide-native/dense-thread.png` = three expanded per-tool
  groups + clean Chat|Editor|Plan 3-pane + Plan/Sources rail + composer ladder (Worktree pill +
  `autocode · groq_free` picker); `ide-native/dense-active.png` = per-harness colour-coded activity
  feed (AUTOCODE blue + FAKE AGENT pink, tinted borders + uppercase tags). Verdict vs
  `design/parity/mock-thread.png` + `mock-active.png`: structure + colour-coding match; the mock's
  literal `12.4k tokens` / `+18 −6` cards need a payload that carries those fields (kernel-side) —
  honest omission tonight, path unit-tested. Torn down after; mutter pid 6542 + the concurrent
  session's agentd on 41631 left untouched.

## 2026-07-13 ~08:53 — probe: density wave on track

- 116 tests green (113 -> 116 mid-run). Per-tool cards / 3-pane / ladder /
  fleet grid / feed colors landing.

## 2026-07-13 ~08:xx — FINAL JUDGMENT PASS: full sweep GREEN + fresh screenshot suite + verdict

- **NB:** the wrap+wiring agent's completion entry landed in `ide-native/STATUS.md`
  (2026-07-13 ~07:00 — Wave D finish + W1–W3 native wiring + S1–S2 stream fixes), NOT
  here. Referenced; its claims re-verified below.

- **Regression sweep — ALL GREEN:** ide-native `cargo test` **113** · serve `cargo test`
  **52** (+5 conformance +1 bridge = 58) + clippy clean · webapp IDE npm **74/74** ·
  fclawd root vitest **373/373** (41 files) · `bench/agent-bridge/perf.mjs --check` **ALL
  budgets PASS** (bridge tax p95 −0.089 ms, input p95 12.1 ms, throughput 10.4 MB/s, 0
  sequence gaps, concurrency-8 p95 90 ms). Bench ran LAST, ports free. Zero panics across
  all launch logs.

- **Fresh screenshot suite** via `~/.local/bin/autocode-ide` (scratchpad `judge-fixture`
  git repo + one uncommitted change; groq_free alias — the `tools`/local backend was down,
  same as prior nights): `ide-native/judge-{home,thread,thread-streaming,session,active,
  review,settings-dark,settings-light,collapsed-rail}.png`. All LIVE-driven via the AUTO*
  hooks. `judge-thread` (done-state) shows permission dots + cost meter + `1% ctx` ring +
  Summary strip + chain ✓ + Sources rail; `judge-thread-streaming` froze a real mid-stream
  frame. `judge-session` proves worktree lane `⑂ agent/fake-agent/…` + injected `mode:
  auto_accept_edits`. `judge-active` = filter chips + interleaved feed + `+5 −0` diff stats.
  `judge-review` = Working-tree/Branch-range switch + real `src/ledger.rs` diff + Checkpoints
  (`#1 8686961b turn 1`) + Commit-message box + `Commit staged (2)` + `Open PR`.
  `judge-palette` = the verified interactive command-palette capture (`final-ours-palette-cmd`,
  pre-A0 frame) — a headless connect-time overlay does NOT re-present on the idle Home surface
  in this X env (same class as the known dead GUI key-injection); shortcuts sheet + Best-of-N
  likewise judged from existing verified artifacts (KEYMAP unit-tested; `ide-e2e-6-modal.png`
  select phase). Fresh AUTOBESTOF skipped honestly (the hook auto-launches AND auto-picks — no
  select-only mode).

- **Code touched (screenshot-capture affordance only, inert unless env set, 113 tests still
  green, 0 warnings):** one `AUTOCODE_IDE_AUTOSCREEN=settings` branch in the `Connected`
  handler (`ide-native/src/app.rs`) so the Settings screen is headlessly capturable without
  key injection. No product-behaviour change.

- **VERDICT (harsh):** substrate + shell are indistinguishable from Cursor/Codex at a glance
  — edge-to-edge navy glass, real streaming, permission dots, cost/ctx meters, worktree lanes,
  a genuine review rail with commit/PR. What still gives it away is CONTENT RICHNESS and a few
  missing rungs, not the frame: (1) no simultaneous Chat+Editor+Plan 3-pane (mock-thread is
  3-pane; ours defaults to Chat + context-sources rail); (2) the "Plan" rail is context-
  assembly, not a task-plan checklist with `2/5` progress (E4 `plan_step` GAP); (3) tool cards
  are a collapsed "N tool calls" vs the mock's per-tool cards with token counts / pass-fail /
  `+18 −6` + inline Allow/Deny; (4) fleet cards are a list without progress bars / per-card
  reasoning-tier chips, feed rows not colour-coded per harness; (5) composer ladder missing the
  reasoning-tier ("AC-1 High") + permission-mode ("Full access") + Web/Cached chips the mock
  shows by default; (6) Settings model chooser is terse rows vs the mock's descriptive radio
  list + reasoning-effort segmented + permission-preset cards; (7) empty fresh-fixture state
  reads sparse vs the mock's lived-in populated home/roster. Ranked residual list + effort
  estimates in the final report.

## 2026-07-13 ~07:4x — streaming review: 2 real defects; 1 fixed inline

- Codex streaming verdict: SSE tool-fragment equivalence + emission ordering
  CLEAR; two real defects: (1) clean-EOF-without-[DONE] accepted as success
  (partial tool JSON could reach dispatch) — FIXED inline by orchestrator
  (truncation guard: error unless [DONE] or finish_reason seen; gateway
  tests + clippy green); (2) late-event cross-thread bleed (accept-all
  filter when run_session None) + replay's unfinished Streaming row — routed
  to the wrap+wiring agent as S1-S2.

## 2026-07-13 ~07:11 — mission tick: codex on the streaming pipeline

- Wrap+wiring agent owns ide-native (audit -> finish -> wire). Codex
  reviewing the streaming pipeline end-to-end (SSE equivalence, mid-stream
  disconnect, ModelChunk/ModelResponse duplication, native reconcile/replay
  double-render, cross-thread bleed).

## 2026-07-13 ~07:0x — Wave D zombie declared; fresh wrap+wiring agent

- The nudge didn't revive Wave D (zero tool activity ~2h). Landed D0-D6 work
  is safe (112 tests). Fresh agent dispatched: audit-then-tick what's in,
  finish D7/D8 + partials, then native wiring W1 context ring
  (model.catalog), W2 commit/PR in the review rail (gh-absent disabled
  state), W3 effective-git-identity fix (serve). Time-boxed one-shot
  screenshot discipline.

## 2026-07-13 ~06:53 — probe: Wave D wedged, nudged to wrap up

- No new artifacts ~90min, tests static 112, no app process. Sent a wrap-up
  directive: report landed items, ONE time-boxed screenshot attempt (10min
  cap), tick docs, honest gaps. Landed work is safe in the tree.

## 2026-07-13 — Wave E serve RPCs shipped: model.catalog + human-gated commit/PR

- **`model.catalog`** (`IDE/PROTOCOL.md`, design 02): `{}` → `{models:[{id,
  context_window?, input_price?, output_price?, source:"gateway"|"static"}]}`.
  Probes the gateway's `/model/info` (real `max_input_tokens`/per-token cost,
  4s timeout) + `/v1/models` for ids; falls back to bundled
  `src/model-catalog.json` (well-known id-substring → context_window, prices
  omitted); honest omission for unknown ids (no guessed field, VC-AC-17).
  Spawned like `title.generate`; memoized ~10 min on `ServerState.catalog`.
- **`git.commit {message, paths?}` / `git.pr_create {title, body?, branch?}`**
  (design 03 option a): human-only serve RPCs (`fs.write` trust category, no
  maker/checker). commit stages named paths (or `-A`) and commits with neutral
  `autocode-ide <ide@local>` identity when the repo has none (no AI attribution);
  pr_create is `gh`-presence-detected → structured `-32095` disabled state when
  absent. Both refuse non-repo / empty message-title.
- **Audit trail:** each successful call appends `{ts, actor:"human:ide", op,
  sha?|pr_number?|url?}` to `<ws>/.auto/repo-ops.jsonl` (minimal audit file, P3).
- **Boundary (VC-AC-16):** conformance source-scan proves the two RPCs are
  unreachable from any agent-loop module or the `agent.*` proxy.
- Tests: 51 → **58** green (server unit 52, conformance 5 incl. new VC-AC-16,
  bridge 1); clippy clean. PROTOCOL.md + 06-ROADMAP VC rows updated.

## 2026-07-13 ~06:53 — probe: Wave D verifying

- 112 tests green (109 -> 112); waved-hints.png captured — Wave D in its
  exit verification. Wave E impl (model.catalog; commit/PR loop) queued.

## 2026-07-13 ~05:2x — Wave E designs ready

- docs/plans/wave-e/: (1) TaskPlan kernel spec-amend drafted (additive event,
  full-snapshot revisions, 0=omit for planless models) — ready to propose
  upstream; (2) model metadata: NO kernel change — serve-side model.catalog
  RPC (gateway probe + static fallback + honest omission) recommended;
  (3) commit/PR: human-clicked commit = human action (no maker to check,
  fs.write precedent) via new human-only git.commit/git.pr_create RPCs w/
  gh-detection + audit events; agent repo-ops stay banded (VC-AC-7); adds
  VC-AC-16..19. NEXT after Wave D: implement designs 2+3 (non-kernel).

## 2026-07-13 ~05:11 — mission tick: Wave D resumed; Wave E design docs drafting

- Wave D resumed after a stall at D7 (D0-D6 landed; 109 tests green
  mid-run); finishing D7 keyboard map + sheet, D8 density, then verify pass.
- Wave E unblocking the RIGHT way: sonnet drafting docs/plans/wave-e/
  spec-amend proposals (kernel task-plan event; model metadata — or the
  smaller autocode-side path) + the maker/checker-honest commit/PR design.
  No Wave E code before these docs per CLAUDE.md invariants.

## 2026-07-13 ~05:53 — progress probe: Wave D on track

- ide-native 109 tests green (107 -> 109 mid-run). D-items landing.

## 2026-07-13 ~04:5x — multi-harness proof PASS; Wave D dispatched

- Multi-harness live test: PASS 1-4,6,8 / PARTIAL 5 (steer proven live;
  queue contract unit-proven, GUI key injection dead in this env). REAL
  agents: claude-code (Sonnet 5, Claude Max) + puku (Sonnet 4.6) in isolated
  lanes, zero cross-leakage, 2-harness chips/feed/filter, cross-vendor
  Best-of-N with retained loser lane. Review-rail staleness found + FIXED
  in-run. HARSH VERDICT: substrate first-class ("architecturally ahead"),
  dashboard lags — no kbd session switch, pick flow too fast for humans,
  steer/queue invisible. Evidence mh-*.png. 107 tests green after fix.
- Wave D dispatched (feel-gap first): D0 native streaming render (serve
  side landed 51 tests + live 23-chunk proof), D1 Ctrl+1..9 switching, D2
  pick-flow persistence, D3 steer/queue discoverability, D4 bell polish,
  D5 fade-up motion, D6 theme export, D7 keyboard map + sheet, D8 density.

## 2026-07-13 ~04:5x — Wave E: token streaming LIVE end-to-end (serve path)

- Shipped SSE token streaming through the existing event pipeline. `gateway.rs`
  gains `chat_stream` (stream:true + stream_options.include_usage) with a pure,
  byte-oriented SSE accumulator (`StreamState`) that survives lines/multi-byte
  chars split across reads, handles `[DONE]` + terminal usage frame, and returns
  a `ChatResult` byte-identical to the non-streaming path (downstream unchanged).
- `agent.rs`: opt-in `set_stream(true)` (serve path only; bench stays
  non-streaming for honest usage). Planner turns emit one `ModelChunk{Text}` per
  delta on the SAME correlated EmitCtx as `ModelResponse`, so the hash chain
  stays valid and events reach the IDE via `on_event` before `on_run_state done`.
- SCOPE HONESTY: only assistant TEXT deltas stream as model_chunk. Tool-call arg
  fragments accumulate silently (kernel `ChunkDelta::ToolCall.id` is a Ulid, but
  provider tool-call ids are opaque strings) — a deliberate v0 boundary, correctness
  preserved on tool turns.
- PROTOCOL.md updated: v0-ceiling flipped to "streaming live (scoped)"; model_chunk
  added to the reducer-projection list with its envelope shape.
- TESTS: +4 SSE-parser unit tests (one-read, byte-split incl. café multi-byte,
  tool-call fragment accumulation, finish inference). Full suite 51 green (was 47),
  clippy clean.
- LIVE PROOF (ephemeral-port WS probe, real gateway /health=200): 23 distinct
  model_chunk events, each parsed from a separate SSE frame, all delivered BEFORE
  on_run_state done (2ms gap). Cadence caveat, verified by direct curl: THIS LiteLLM
  gateway BUFFERS upstream generation and flushes SSE frames in a ~15-30ms burst
  (bench_large: 49 frames in ONE tcp read; openrouter_free: 403 frames within 15ms)
  — so wall-clock spread is small here; the identical code spreads the same events
  over time on a token-flushing gateway. Streaming path is correct + chain-safe.

## 2026-07-13 ~04:11 — mission tick: token streaming (serve side) dispatched

- Multi-harness live test still running (owns the app). In parallel: the #1
  remaining FEEL gap — live token streaming — dispatched on the serve side
  (gateway SSE -> live ModelChunk events through on_event; chain-safe; scope
  honesty required). Native incremental-render arm goes into Wave D once
  ide-native frees up.

## 2026-07-13 ~04:0x — Wave C LANDED; multi-harness live test dispatched

- Wave C complete: C0 overflow wrap, C1 pin, C2 env badges, C3 fleet
  cost+diff-stats, C4 Sources panel, C5 run-config inspector, C6 Ctrl+T
  symbols palette, + codex R6 (replay duplicate-free, tested) + R7 (Tab =
  queue only busy+non-empty; focus-nav restored). 107 tests, 0 warnings,
  3 screenshot gates PASS (wavec-home/active/plan.png).
- NOW: multi-harness live feel test — claude-code + puku REAL sessions
  concurrently as worktree lanes, isolation proof via per-lane agent.diff,
  2-harness filter chips + interleaved feed, Best-of-N across real agents
  w/ pick-winner, steer/queue on a live turn, review rail on a real lane,
  harsh feel verdict vs t3code/cursor research. (t3 multi-harness proof.)
- Remaining after: Wave D (motion/drag polish), Wave E (GAP backends).

## 2026-07-13 ~03:1x — Wave C LANDED (C0–C6 + codex R6–R7) & verified

- Wave C shipped in ide-native: C0 composer control-row `flex_wrap` (no
  overflow at 1280px), C1 PROJECTS pin (ui-prefs `pinned`, stable pinned-first
  sort, Pin/Unpin menu + 📌 glyph), C2 env badges (`env_glyph` 🗀/⑂ on every
  roster row), C3 fleet per-card diff-stat (`agent.diff`→`fleet_diffs`, badge on
  every Active card) + native card cost/diff enrichment, C4 Plan-rail "Sources"
  sub-panel from `context_plan.loaded[]`, C5 dedicated RUN CONFIG Settings card
  (planner/editor/sandbox/approval/rounds from real `config.get`), C6 symbols
  palette mode (Ctrl+T over `ide.symbols`, Enter → file:line jump).
- Folded a follow-up codex review: R6 ReviewInbox replay idempotency (`resolve`
  is a full no-op on resolved cards + `clear_session` before a session.events
  replay → duplicate-free audit trail) and R7 session-composer Tab (queues ONLY
  while busy AND non-empty via `compose_action(busy,key,has_text)->Option`, else
  falls through to focus nav; send stays Enter-only).
- cargo build **0 warnings**, cargo test **107 passed** (was 104; +3 unit tests),
  no new clippy. Live self-check on `DISPLAY=:0` (fclawd agentd + scratchpad
  fixture git repo, native `chat` on `tools` alias + `fake-agent,worktree`
  auto-session): `ide-native/wavec-home.png` (pinned 📌 + 🗀 env badges + full
  4-rung ladder composer on one row), `wavec-active.png` (BOTH fleet cards with
  diff-stats: native `+4 −1 · 7 files` + fake-agent lane "no lane changes yet";
  git card `⎇ master · 7 files · +4 −1`; 1 running · 2 harnesses + filter chips),
  `wavec-plan.png` ("Sources · 3" sub-panel — system/repo_map/task from
  `context_plan.loaded[]`, honest context-assembly label). Honest: native cost
  pill shares the status-bar `usage_cost` meter which lands at turn-end on this
  gateway (diff-stat shown live); the 1280 resize was verified structurally (820
  column + flex_wrap) since the maximizing X11 WM won't shrink the GPUI window.
  Torn down; port freed; mutter pid 6542 untouched.


## 2026-07-13 ~03:53 — progress probe: Wave C on track

- ide-native 106 tests green (104 -> 106 mid-run). C-items + R6-R7 landing.

## 2026-07-13 ~03:4x — codex round 2: two real defects -> folded into Wave C

- Codex (narrowed retry after a timeout): R1-R5 hold EXCEPT replay trail
  idempotence (resolve appends to resolved items; session.events replays
  into a populated inbox -> duplicated trail), and the composer Tab
  intercept eats focus-nav when idle/empty (idle Tab even mapped to Send).
  Both routed into the running Wave C agent as R6-R7 (priority over C6).

## 2026-07-13 ~03:11 — mission tick: Wave C running + codex review of Wave B

- Wave C (C0 overflow fix, spine pin/badges, fleet cost+diff, sources panel,
  config inspector, symbols palette) mid-flight. Codex reviewing Wave B logic
  (steer/queue intercept, mentions UTF-8, reasoning rows, ladder gating,
  R1-R5 verification). QUEUED after Wave C: the multi-harness live feel test
  (claude-code + puku concurrently, filter chips, Best-of-N across real
  agents) - the t3 proof.

## 2026-07-13 ~02:53 — progress probe: Wave B on track

- ide-native 104 tests green (91 -> 104 mid-run). B/P/R items landing
  incrementally; ticks pending at completion. No stalls.

## 2026-07-13 ~02:2x — codex review of Wave A: inbox lifecycle defects → folded into Wave B

- Codex validated the positional tool/effect correlation (sound for this
  kernel's serialized loop) but found the ReviewInbox lifecycle broken: (1)
  "staged" transitions resolve proposals instantly as accepted, (2) badges
  use pending not unread, (3) approval echoes duplicate the audit trail;
  + 2 hardening (hook-origin effect guard, sub-cent cost display).
- Fixes queued INTO the running Wave B agent as items R1-R5 (priority over
  B8's fclawd side if time is tight).

## 2026-07-13 ~02:11 — mission tick: Wave B running + codex review of Wave A

- Wave B (B1-B8 + platform P1-P3) mid-flight. In parallel: codex adversarial
  review of Wave A's risky logic (positional tool/effect correlation,
  ReviewInbox dedup/replay, CostMeter reset/overflow, replay double-count).

## 2026-07-13 ~02:00 — Wave A WIRE items A1–A10 LANDED & verified

- All 10 Wave A signals wired: A1 cost meter, A2 tier badges, A3 permission
  timeline, A4 cross-session review inbox (w/ audit trail + all/unread), A5
  run-summary strip, A6 evidence-based testing bullets, A7 chain_ok shield,
  A8 branch-range diff switch, A9 labeled checkpoint scrubber, A10 updates nav
  badge. Pure logic + unit tests in `agents_state.rs` + new `review.rs`
  (ReviewInbox, 6 tests). cargo build 0 warnings, **91 tests** (81 → 91), no
  new clippy.
- ROOT-CAUSE fix: this kernel emits `tool_call` and `effect_classified` with
  DIFFERENT call_ids (only ms-prefix shared) while `tool_call`/`tool_result`
  SHARE theirs — tier/approval now correlate positionally + a stored
  `effect_call_id`; `call_id` left for tool_result (A6 intact). Confirmed via
  a raw WS probe of the live event stream.
- Live verified `DISPLAY=:0` (fclawd agentd + scratchpad fixture repo, native
  chat on the `tools` gateway alias — qwen3.6-local backend was 503):
  `ide-native/wavea-thread.png` (A1 `3.1k tok` + A3 `Permissions ● ●` + A5
  summary + A6 `✅ run_command` + A4 nav), `wavea-review.png` (A4 inbox:
  All/Unread, two staged cards w/ blue `write` tier chip [A2] +
  `Proposed → Staged → Staged` audit trail — populated via
  AUTOCODE_APPROVAL=untrusted), `wavea-rail.png` (A8 Working-tree|Branch-range
  switch + real diff). A7/A9/A10 honest-empty in this env (no chain-flagged
  session shown / fake-agent no checkpoints / all update_available null) —
  paths wired, "0 = omit" respected. New inert hooks: AUTOCHAT/AUTOMODEL/
  AUTOREVIEW. Torn down; port freed; pid 6542 untouched.
- NEXT: Wave B (Enter=steer/Tab=queue, reasoning one-liners, provider-badged
  tool cards, permission ladder, @-mentions, drafts).

## 2026-07-13 ~01:53 — progress probe: Wave A on track

- Mid-run probe: ide-native 91 tests green (81 → 91, items landing
  incrementally with a green tree between landings). TODO ticks pending at
  agent completion. No stalls.

## 2026-07-13 ~01:2x — cross-platform audit + launcher portability

- CROSS-PLATFORM.md written: Linux fine; macOS needs-work (real gpui Cocoa
  backend verified in crate source); Windows launcher was blocked (ss/
  xdg-open) + HOME-keyed persistence data-loss risk + monospace-alias font
  risk + atomic_write rename edge. Harness already documents a ConPTY path.
- Launcher fixed NOW (bin/autocode-ide): port probe = ss→lsof→netstat
  fallback chain; browser open = xdg-open→open→start. bash -n clean.
- Queued behind Wave A (same files): dirs-crate persistence fallback, font
  alias strategy, atomic_write overwrite handling — platform wave.

## 2026-07-13 ~01:11 — mission tick: Wave A running + cross-platform audit

- Wave A (A1-A10 WIRE items) mid-flight with incremental gates + exit
  screenshot. In parallel: read-only cross-platform audit (sonnet) →
  ide-native/CROSS-PLATFORM.md.

## 2026-07-13 ~00:15 — A0 + all 6 screenshot complaints LANDED & verified

- Fix agent delivered: A0 edge-to-edge de-nesting (no drawn window frame; X11
  suppresses drawn controls; pixel-sampled navy matches mock values), title
  recovery (real titles from session.events first-user-msg → title.generate;
  digest-only kernel log means chunkless sessions stay honestly untitled;
  zero-event sessions pruned), PROJECTS dedupe/prune (/tmp filtered, file
  rewritten), bell+badge titlebar (loose model text removed), compact RECENT
  density, "{n} running" Active badge. cargo 0 warnings, 81 tests.
- ORCHESTRATOR VERIFIED the maximized screenshot personally: reads as the
  product (userfix-home-recents.png).
- Dispatched Wave A WIRE items A1-A10 (cost meter, tier badges + timeline,
  review inbox, run summary, testing bullets, chain_ok badge, branch-range
  diff, checkpoint scrubber, updates badge), incremental, Gate VA.

## 2026-07-12 ~23:10 — session limit hit; resumed after 23:50 reset

- The A0+fixes agent was killed by the API session limit (23:50 reset), NOT a
  defect; tree stayed healthy (80 tests, partial title-recovery work landed).
  Resumed post-reset with A0-first scope.

## 2026-07-12 ~23:00 — V3 plan ready

- UI research phase DONE: temp-research/{cursor-ui, codex-app-ui,
  t3code-features, system-capabilities}.md + 23 saved images in
  design/research/images/. Synthesis → design/UI-SPEC-V3.md (every element
  [HAVE]/[WIRE]/[GAP], steal-list dispositions) + PLAN/TODO/TESTING rewrite
  (Waves A–E; A1 cost meter = #1 WIRE item).

## 2026-07-12 day summary (all verified green at each step)

- **Native IDE rebuilt** (waves 1-4, N2a/N2b, conformance, final fixes):
  terminal (alacritty grid), picker w/ health, worktree lanes, mode chips,
  fleet screen + activity feed, review rail (diffs/checkpoints/commit-msg),
  Best-of-N, replay, queueing (drain once per busy→ready edge), session
  restore, palette, collapsed rail, shortcuts, Esc order, toasts, menus,
  ⋮ rename/archive, PROJECTS, live titles, Settings cards w/ real
  Dark/Light (6 palettes). ~14/15 screens read as the design pre-A0.
- **Harness (fclawd)**: worktree-per-session, session.diff, checkpoint refs,
  runtime modes, instances.yaml, profiles.health, session.journal, fake-tui
  full-frame repaint, daemon screen-model resize fix. Full verification:
  G0–G15 PASS (G14 N/A pre-release), G11 live agents 10/10, live puku
  feature pass.
- **Serve**: config.get workspace, git.status/diff (+range/ignore_ws,
  hardened), agent.* incl. resize/diff/checkpoints/journal/health, mode +
  worktree passthrough, title.generate + commitmsg.generate (both
  live-proven), title dispatch-loop fix.
- **Launcher**: `autocode-ide` on PATH → `$AUTOCODE_IDE` env (bashrc+zshrc) →
  bin/autocode-ide (native default, `--web` fallback). ROOT CAUSE of earlier
  "doesn't look like design": PATH had a stale Jun-24 "AutoCode Station"
  script (preserved as `autocode-station`).
- **Reviews**: codex works via `codex exec --sandbox danger-full-access
  --skip-git-repo-check` (plugin runtime pins a too-new model — call the CLI
  directly). Codex + Opus reviews: all confirmed defects fixed (queue burst
  drain, Esc double-close, dirty-tab loss, ULID validation, git pathspec
  leak, title.generate stall, + more).
- **Suites at last full check**: ide-native 77 · autocode 47 · webapp IDE
  74/74 · daemon 77/77 (13 files) · root 372 · perf gate ALL PASS.

## Standing rules (from the user, memorized)

- HTML mockups = design refs only, never tech-stack signals. Product = native
  Rust GPUI. The mockup's floating-window frame = presentation only → app
  fills the OS window edge-to-edge (no drawn/nested UI).
- One command from anywhere: `autocode-ide` via `$AUTOCODE_IDE`, always
  rebuilds. Never a stale binary on PATH.
- All UI research saved durably (design/research/ + temp-research/) — never
  re-search.
- Screenshot-test every UI iteration. No git writes; changes stay in the
  working tree. No AI attribution anywhere.
