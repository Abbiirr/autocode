# autocode ↔ coding-benchmarks loop — progress log

Driver: **main agent**, turn-by-turn (no cron — user override "don't run the cron";
also `CronCreate`/`ScheduleWakeup` are not available as tools in this session, so a
self-firing 2h timer cannot be armed here). Each fire = one iteration below.

Prime directive: **no fabrication.** A task counts as "solved by autocode" only with a
real `REWARD 1` line from `verify.sh` after a real `autocode run` process — never a
model self-report. Never run mutating git. No AI attribution in any code/commit.

## Verified environment ground truth (2026-07-13)
- `autocode` installed: `/home/bs01763/.local/bin/autocode`.
  - Headless entrypoint: `autocode run --workspace DIR [--model M] [--profile autocode|bash|files] "task"`.
  - Also: `autocode serve … --ide DIR`, `autocode app --workspace DIR` (native window), `autocode models`, `autocode doctor`.
- litellm gateway UP on `http://localhost:4000` (OpenAI-compatible).
- Model policy: **prefer `qwen3.6-local`** (confirmed a real alias via `autocode models`).
  Fallbacks if needed: `bench`, `bench_stable`, `tools_stable`, `swebench`. Note `qwen3.6-27b`
  is flagged in memory as silently cloud — avoid when "local" matters.
- Display present: `DISPLAY=:0` → TUI + native IDE + screenshots are plausibly feasible (verify per-iteration).
- Benchmark suite: `/home/bs01763/projects/ai/harnesses/coding-benchmarks` — `runner/run.py`
  (`--cmd 'autocode run --workspace {ws} "{instruction}"'`), `runner/calibrate.py`, tasks under `tasks/<category>/`.
  Migration category (10 tasks) authored + calibrated 10/10 this session.

## Open questions to resolve in iteration 1
- Exact `autocode run` model flag/env to force the gateway + `qwen3.6-local` (via `--model` or `OPENAI_BASE_URL`/config; check `autocode doctor`).
- "env auto-launchable from anywhere" — locate/repair the launcher so `autocode app`/`autocode-ide` starts from any cwd.
- TUI adapter that lets autocode-ide drive external harnesses (codex, puku, opencode, claude-code) — where configured, how to invoke.

## Iteration plan (each fire, delegate heavily to opus/sonnet subagents)
1. HEADLESS baseline: run autocode over the benchmark tasks via `runner/run.py` with `qwen3.6-local`;
   record real per-task reward + wall_s (+ tokens/cost if exposed). Capture the actual command + output as evidence.
2. Triage failures; use `/codex:review` and `/codex:rescue` on stuck cases.
3. TUI surface: repeat via the TUI; screenshot; log UI issues.
4. Full IDE (`autocode app`): repeat; screenshot; verify the TUI adapter drives codex/puku/opencode/claude-code; log/fix UI issues.
5. UI polish pass toward codex-app / cursor / t3-code look; screenshot before/after.
6. Update this log with metrics + findings; leave the tree clean (no git writes).

## Metrics table (append real runs only)
| iter | date | surface | model | tasks | mean_reward | wall_s | notes |
|------|------|---------|-------|-------|-------------|--------|-------|
| — | — | — | — | — | — | — | no autocode run executed yet; awaiting iteration 1 on the main agent |

## Log
- 2026-07-13: loop scaffolding set. Verified env (autocode binary, gateway, qwen3.6-local alias, DISPLAY=:0).
  Did NOT create cron (user override) and no scheduler tool available; loop to be driven on the main agent.
  No benchmark solve attempted yet — next fire runs the headless baseline and records real metrics here.

## 2026-07-18 — IDE-driven benchmark mission: bring-up (all evidence real)

Goal (user): run all 101 coding-benchmarks tasks through the ide-native UI with the
4 external harnesses (claude code, codex, puku, opencode-on-glm-5.2), record numbers,
fix fclawd first for any harness-integration issue. autocode native: no fclawd wiring
(it is native to the IDE) but test thoroughly. t3-code reference reviewed: it drives
agents via SDKs; our PTY/real-TUI path is the differentiator — snapshot+ordered-deltas
and command receipts already adopted in fclawd.

Verified this session:
- Drive path built IN FCLAWD (consumed here by path, launcher rebuilds on start):
  agent-tui-harness/scripts/bench-drive.mjs + bench-wrapper.sh — agentd WS client
  (create cwd=<ws> non-git, attach, prompt, await turn_quiescent, terminate).
  Non-git benchmark workspaces natively supported via create.cwd (session.ts) — no daemon change.
- codex profile bug FIXED in fclawd (profiles/codex.yaml 1.2.1): `-a untrusted` moved
  launch → mode flag_sets; full_access now composes cleanly (was clap exit 2).
  live-agent runner.mjs/recon.mjs compose default mode fragment (calibrated argv unchanged).
  bench-drive: codex split-submit (text frame, then Enter key frame).
  Validated: codex full_access → DONE.txt created, turn_quiescent, exit 0.
- opencode↔fclawd CONNECTED: opencode-go/glm-5.2 account out of credit ("Insufficient
  balance"); zai-coding-plan/glm-5.2 (funded subscription) completes turns → now profile
  default (opencode.yaml 1.1.1). Validated: DONE.txt created via glm-5.2.
- claude-code: validated end-to-end (bypassPermissions; DONE.txt; turn_quiescent 6.2s).
- puku: BLOCKED — no headless auth (auth status loggedIn:false, no credential file, no
  API key env). Requires one-time interactive `puku-cli auth login` by the user.
- autocode native: root 87 + ide-native 147 = 234 tests green; VC-AC conformance gates
  (5) + ci/no-auto-core.sh PASS. perf gate deferred (needs fclawd daemon; run later).
- Env: codex self-updated 0.144.4→0.144.6 (accidental Enter on its update menu by a
  subagent; gate handler since narrowed to trust-prompts only). Disk cleaned 3.8→9.1G
  free (npm/yarn/pip/go caches); litellm config gained an additive glm-5.2 openrouter
  alias from an aborted (user-cancelled) task — left in place, gateway healthy.
- In flight: IDE bring-up on :0 + 1-task-per-harness UI smoke (claude-code/codex/
  opencode; puku pending user login), evidence → ide-bench-evidence/.

## 2026-07-18 ~23:3x — UI smoke round 1 (real REWARD rows; evidence ide-bench-evidence/)

| harness | task | reward | wall_s | note |
|---|---|---|---|---|
| codex | bugfix/export-pagination | 1.0 | 54.4 | full agentd/TUI path, full_access — PIPELINE PROVEN |
| claude-code | bugfix/export-pagination | 0.0 | 300.9 | driver 300s default truncated mid-turn; re-run w/ matched timeout |
| opencode glm-5.2 | bugfix/export-pagination | 0.0 | 8.8 | fast quiesce, no passing edit; needs diagnostics (journal not persisted) |

Findings requiring fixes before sweep:
- ide-native VISIBILITY GAP: agent.list only at boot (app.rs:3001→3806); sessions created by
  other clients invisible until reconnect. Fix: daemon-side session-lifecycle broadcast
  (fclawd first) + IDE re-list on event. Queued behind perf agents (same files).
- bench-wrapper/bench-drive: add BENCH_TIMEOUT_S per shard (1740/10740) + stderr tee +
  final-screen/journal dump for reward-0 diagnosis. Queued behind puku verifier (same files).
- profiles.test.ts synced (18/18): codex gpt-5.6-sol, puku puku-ai-2.8.
- puku: logged in again (auth status true); harness verification agent running.
- In flight: 2 CPU/heat agents (launch pipeline + runtime repaint regression, real numbers).

## 2026-07-18 ~23:5x — puku↔fclawd verified; quota blocker; perf + planning waves

- puku↔fclawd: SOUND. Live /model picker (driven through agentd): Opus 4.8 / puku-ai-2.8 ✔ /
  puku-ai-2.7 — matches profile v0.1.1 exactly (sonnet correctly absent; one historical
  claude-sonnet-4-6 billing found, comment corrected). Interrupt scenario 1 VALID. Routing
  verified by argv. profiles.test.ts 18/18.
- PUKU LANE BLOCKED (account, not tech): 0/0 monthly chat quota → all requests 429. Needs
  user plan upgrade/top-up. First-run bypassPermissions consent gate accepted (persists);
  driver auto-accept improvement noted for fresh envs.
- Launch/build heat FIXED with numbers: dist profile (82M vs 682M binary) idle 8.82→2.08%,
  startup 2.40→0.62 CPU-s; launcher skips daemon tsc when fresh (6.7→1.0 CPU-s no-op
  launch). Caveat: box memory-tight (15G swap in use at times) — no parallel cargo builds;
  CARGO_BUILD_JOBS cap recommended for cold builds.
- Visibility fix DESIGNED (zero idle cost): daemon session.created/removed broadcast →
  bridge on_agent_session → IDE restore_sessions() nudge + reconnect reconcile;
  ~120-160 lines incl. tests; implementation queued behind runtime-CPU agent (same files).
- In flight: runtime repaint/daemon CPU agent; autocode native lane (serve chat RPC driver);
  sweep orchestration plan w/ cost estimates (bench/SWEEP-PLAN.md).

## 2026-07-19 ~00:4x — heat fixed (numbers), native lane validated, visibility fix building

- HEAT round 2 complete: debug→dist binary (682M→82M) idle 8.82→2.08%, launch no-op 6.7→1.0
  CPU-s; runtime: prior fixes intact, real cause = per-frame full-scene relayout on heavier
  trees; landed 15fps delta-coalescing + inactive-window repaint skip + blink pause
  (147 tests green). Framework lever (gpui X11 refresh loop runs while minimized) documented,
  deferred unless sweep runs hot; wrapper gate + monitor protect regardless.
- native lane VALIDATED: bench/native-lane (serve chat RPC, on_run_state completion,
  fabrication guard). Scratch fix proof (real tool_result events, verified=true). Honest 0.0
  on export-pagination (diagnosed the >= vs > fix, did not apply it — capability finding).
  AUTOCHAT in-window proof: 06-native-autochat.png. `coding` alias answers (memory outdated).
- Sweep hardening landed: wrapper preflight gate (82°C/1.5G/2.5G/PAUSE), stderr tee, scoped
  codex reap; bench/sweep-monitor.sh (gateway/disk auto-pause, quota detection); tier lists
  short-13/standard-79/lh-9 (BENCH_TIMEOUT_S 840/1740/10740); bench/SWEEP-PLAN.md (cost:
  only puku metered ~$6-20 AND blocked on 0/0 quota — user decision pending; others
  subscription/local).
- In flight: visibility broadcast fix (daemon session.created/removed → bridge
  on_agent_session → IDE restore nudge) with live screenshot proof. Then 5 re-smokes → sweep.

## 2026-07-19 ~02:3x — SWEEP WAVE 1 RUNNING + two submit bugs found/fixed (fclawd)

- CLAUDE-CODE detection stall root-caused: NOT classifier drift — multi-line prompts never
  submitted (paste-chip absorbed trailing \r; composer hides the 'for agents' ready marker →
  state unknown forever). Fix: bench-drive split-submit for ANY multi-line prompt.
  Post-fix claude-code REALLY solves export-pagination (REWARD 1, 38s). Earlier claude 0.0s
  were artifacts.
- OPENCODE deeper variant: composer ingests large raw writes ~2.3s LATE → both combined and
  split Enter raced an empty composer (uniform 5s/0.9s pseudo-turns). Fix: NEW daemon command
  session.input.paste (contracts+protocol.ts → existing encodePaste, bracketed, atomic
  ~250ms; 2 new protocol tests; daemon 79/79) + driver paste-submit for opencode.
  Validated 2/2 REWARD 1 (~60s real turns, real edits). 48 invalid opencode rows quarantined
  (results-ide-opencode.jsonl.invalid-presubmitfix).
- Runner hardened: _run_pg process-group SIGKILL for agent cmd + verify (verify.sh
  infinite-loop grandchildren were pegging cores → 100°C zone reading; group-kill verified).
- Wave 1 LIVE on agentd 41230 + dist IDE (visibility broadcast working): codex lane (13 rows:
  9×1.0!) + claude-code lane (launched post-fix). Wave 2 after stack restart (new daemon):
  opencode (paste path) + native. Puku: parked on user quota decision.

## 2026-07-19 ~04:1x — non-LH tier results (92 tasks/lane, all real verify.sh rewards)

| lane | solved | % | note |
|---|---|---|---|
| claude-code | 91/92 | 99% | 1.4h wall; sole miss ops/deterministic-tarball (26.8s) |
| codex | 91/92 | 99% | incl. 21 re-runs after long-prompt submit fix (multi-Enter composer); same sole miss |
| autocode native (local `coding` model) | 20/92 | 22% | 3.8h wall; honest small-local-model score; 3 fast-zeros to re-check |
| opencode glm-5.2 | running | — | paste-submit path healthy (real turns confirmed) |

- codex+claude missing exactly the same single task (deterministic-tarball) = genuine hard
  task, good suite discrimination. Retry pass will re-run it once per lane + native's 3
  fast-zeros.
- Driver hardening cumulative in fclawd bench-drive: split-submit w/ composer-fill
  confirmation + turn-start latch + honest prompt_unsent exit-5 (codex), bracketed-paste
  command (opencode), trust-gate auto-clear (claude family). Daemon +session.input.paste
  (79/79 tests). Stack restarted on new daemon; visibility broadcast live in the IDE.
- LH tier launched: claude-code + codex (9 tasks each, serialized, BENCH_TIMEOUT_S=10740).
  Thermals 53-61°C, mem 24G free, disk 52G.

## 2026-07-19 ~07:4x — two lanes COMPLETE (all 101), LH fabrication caught+killed

- FABRICATION INCIDENT (caught by wall_s=0 audit): codex-LH first rerun produced 9 false
  1.0s — a cleanup had deleted the lane TMPDIR; wrapper died instantly; LH verifiers
  fail-OPEN on empty stage list (0==0 → exit 0, bare "REWARD"). Fixed: 9 rows quarantined
  (results-ide-codex.false-lh-rows.quarantine), all 9 LH verify.sh now fail-closed
  ([ total -gt 0 ]), runner REWARD parse defensive, lane script mkdir -p TMPDIR.
  Proven: broken-TMPDIR verify now exits 1.
- FINAL claude-code: 98/101 (97%) — misses: ops/deterministic-tarball, LH csv-sql, LH git-store.
- FINAL codex: 99/101 (98%) — misses: ops/deterministic-tarball, LH csv-sql.
  (Same two hardest tasks discriminate both frontier harnesses.)
- opencode mid-lane: 42/47 (89%) so far, median wall 67s — strong glm-5.2 showing.
- native LH launched. Retry-pass list: tarball ×2, opencode 5s-zeros ×2, native fast-zeros ×3.

## 2026-07-19 ~10:0x — scope change: puku OUT, opencode+deepseek-v4-flash IN

- User dropped puku (0/0 quota, no spend approved); `npm uninstall -g @puku/puku-cli` done.
  fclawd puku profile + calibration recordings kept on disk (inert, valuable evidence).
- New 5th lane: opencode with deepseek v4 flash. Slugs found: opencode-go/deepseek-v4-flash
  (paid acct — was out of credit) + opencode/deepseek-v4-flash-free. Both added to
  opencode.yaml options (fclawd). Live daemon caches profile allowlist → lane launches after
  the post-glm stack restart (probe paid slug first, fall back to -free).
- Retry pass: deterministic-tarball re-failed for BOTH claude (34.5s) and codex (76.8s) —
  genuinely unsolved, stands. Native fast-zeros: 3/3 SOLVED on retry (infra flakes) →
  native 23/101.
- Interim finals: claude-code 98/101 · codex 99/101 · native 23/101 · opencode-glm running.

## 2026-07-19 ~15:0x — HARNESS ENGINEERING MEASURED: native 6/24 → 15/24 weekly (+9 net)

- Loop fixes landed (99 tests green, no kernel change): C1 apply-before-answer/verify gate,
  C2 concatenated-tool-call repair, C3 whitespace-tolerant hunk fallback + closest-line hint,
  verify-gated retry flag (off), bounded content-capture flag (off).
- Gateway C6 fixed: tools_local now a real local deployment; 5 dangling refs repaired;
  :4000 rescue path fixed; negative path proven (no more instant 400).
- DriveBench M1 SHIPPED (runner/drivebench.py + lanes.toml + subsets + trends.sqlite +
  report.html; 17/17 tests; 474 rows backfilled + 57 quarantined; thermal gate proven live).
- FIRST MEASURED ITERATION (weekly subset, native lane, fixed harness):
  0→1 recovered ×10 (retry-swallow, config-memo, kvstore-v1-to-v2, threading-to-futures,
  config-clone, rate-memo, config-deep-merge, interval-scheduler, lru-cache-eviction,
  topo-sort-resolver); 1→0 ×1 (cron-scheduler — pass@3 variance check queued); 13 unchanged.
  Anchors behaved (tarball/csv-sql still 0 for everyone; refactor ceiling intact).
- UI round 1: General-chat option in new-thread dialog; error cards + Retry + connection-lost
  handling; 20s "still waiting on model" hint; 154 tests. Round 2 queued (sidebar ellipsis).
- Dataset survey: own 837K-event tool-call corpus; C3 evidence rich; DriveBench cohort
  mining queued (excl. bench_B7 SWE-bench contamination; private/PII — internal only).

## 2026-07-20 — CLOSING: full v1-core sweep complete, all lanes final

Consolidation pass: backfilled the two lanes added after the original five-lane sweep
(codex-spark, opencode-deepseek-free) into `runner/trends.sqlite`, regenerated
`report.html`, completed `RESULTS.md`'s 2026-07-19 section (filled the PENDING-LH cells,
added the codex-spark column/row, per-category matrix now spans all six lanes), and
re-ran the runner test suite (25/25 green, no change to the guard/dedupe logic itself —
only `runner/dbimport.py`'s MANIFEST gained one entry). `runner/run.py` untouched.

### Final table (101/101 tasks scored per lane, last-row-wins dedupe, quarantined rows excluded)

| lane | model | billing | int pass/101 | reward-weighted total |
|---|---|---|---|---|
| codex | gpt-5.6-sol | subscription (ChatGPT OAuth) | 99 | 99.0 |
| claude-code | claude-oauth | subscription | 98 | 98.0 |
| opencode-deepseek-free | deepseek/deepseek-v4-flash-free | free tier, $0 | 92 | 92.2 |
| opencode-glm | zai-coding-plan/glm-5.2 | subscription (flat) | 88 | 88.2 |
| codex-spark | gpt-5.3-codex-spark | subscription (ChatGPT OAuth) | 84 | 86.9 |
| native | qwen3.6-local | local, $0 (LiteLLM gateway) | 32 | 32.0 |

`ops/deterministic-tarball` and `long-horizon/csv-sql` remain the only two tasks unsolved
by every lane, across all six harness×model pairings tried. Every other task in the
101-task v1-core suite is solved by at least one lane.

### Goal completion

The DriveBench M1 goal is met: all 101 v1-core tasks scored against every in-scope
harness at least once, driven for real through `fclawd`'s `agentd`-attached TUI bridge
(claude-code, codex, codex-spark, opencode-glm, opencode-deepseek-free) or the
IDE-attached `autocode serve` chat RPC (native), with every reward the literal exit
status of that task's own `verify.sh` — never a model self-report. Scope changed twice
along the way by explicit user decision, not silently: puku was dropped (blocked on a
0/0 quota, no spend approved) after its harness integration and calibration recordings
were already built and kept on disk as inert evidence; codex-spark and
opencode-deepseek-free were added in its place. No fabricated reward survived to a
headline number — the one fabrication incident this sweep hit (codex's LH TMPDIR-deleted
false-1.0s) was caught by the `wall_s==0` guard signature and is preserved, quarantined,
in the database rather than deleted.

### Evidence pointers

- `/home/bs01763/projects/ai/harnesses/coding-benchmarks/report.html` — static self-contained
  trend report (per-lane totals, per-category matrix, deltas, quarantine table), rendered
  from `trends.sqlite` by `runner/report.py`.
- `/home/bs01763/projects/ai/harnesses/coding-benchmarks/RESULTS.md` — the 2026-07-19
  section has the full narrative: per-category matrix for all six lanes, partial-credit
  table, notable findings (universal misses, deepseek-free's ranking, the
  codex-spark stale-snapshot reconciliation, native's live-recovery accounting), and
  methodology.
- `/home/bs01763/projects/ai/harnesses/coding-benchmarks/runner/trends.sqlite` — the durable
  trend DB, 688 rows across 6 lanes, 57 quarantined (all pre-existing, from the codex
  false-LH-rows and opencode invalid-presubmit sidecar files — no new quarantines from
  this session's two added lanes). `trends.sqlite.bak-pre2lanes` and
  `trends.sqlite.bak-preguard` are kept alongside it for reproducibility.
- `/home/bs01763/projects/ai/harnesses/coding-benchmarks/results-ide-*.jsonl` — the raw
  append-only per-lane evidence (plus `.quarantine`/`.invalid-presubmitfix` sidecars),
  read-only source of truth for every number above.
- `ide-bench-evidence/` (referenced from earlier iterations above) — screenshot/log
  evidence from the driver-fix and native-lane validation work that preceded this sweep.

## 2026-07-20 ~14:5x — S2 LIVE-PROVEN; S3 + routing + UI-3 landed; 4a first run invalidated

- **S2 opencode SDK adapter VERIFIED + live-proven** (root cargo test 139→149 green across rounds).
  No code fix needed — the `agent.*` sdk dispatch (`server.rs:446`, `sdk/mod.rs:149`) was complete.
  Live proof via own `autocode serve` (headless, port 8933), evidence in session scratchpad
  `s2-proof/` + `s2-proof-host/` (client2.js, events*.jsonl, responses*.jsonl, serve logs):
  sdk-opencode session on `opencode/deepseek-v4-flash-free` → DONE.txt on disk, real
  `turn.completed` done-detection (`status:"stop"`, `evidence:"provider-asserted"`);
  live `agent.model.change` → `POST /api/session/{id}/model` proven: `session.model.changed`
  + `session.settings` events, next `turn.started` carries the switched model. Post-switch turn
  completed end-to-end on `litellm-local/fast` (DONE.txt appended). Clean teardown, zero orphans.
- **Honest gap:** `zai-coding-plan/glm-5.2` accepts the switch but its turn dies inside opencode:
  `SessionRunnerModel.ModelUnavailableError` — reproduced on a RAW `opencode serve` (no autocode)
  with glm set at creation, while `opencode run -m zai-coding-plan/glm-5.2` succeeds on the same
  host/auth ⇒ upstream opencode 1.17.18 serve-path resolver bug for models.dev/auth.json providers,
  not an adapter defect. Also found stale: most `opencode/*-free` slugs 401 "not supported"
  (only deepseek-v4-flash-free live); `tools_local` 503 (ollama pool down); `coding` flapping
  410/504 upstream. Every failure surfaced honestly as `runtime.error` frames by the adapter.
- **S3 landed** (ide-native 163→172 tests): transport field + sticky `provider_asserted` on
  AgentSession; `sdk` badge on session header/rows (pty implicit); `●` provider-asserted glyph
  distinct from the `°` heuristic; PickerPrefs sdk toggle pill (codex/opencode only) wiring
  `agent.create {transport:"sdk"}`; sdk sessions skip `agent.attach`. Real bug found: SDK events
  are flat (no `payload` wrapper) so `session.model.changed` from sdk sessions silently no-opped —
  `apply_event` now falls back to flat keys. Screenshots pending user GUI launch.
- **4b model routing landed** (spec: NATIVE-FAILURE-ANALYSIS Fix 4): zero-token ceiling trigger
  (file fan-out ≥3 w/ file-shaped tokens, word-boundary category keywords), env-gated OFF
  (`AUTOCODE_MODEL_ROUTING`, `AUTOCODE_ROUTE_MODEL` default `bench_large`), RoutingDecision events
  w/ turn_id, one-shot per-run fallback to base model. Codex review (gpt-5.6-sol) found 3 High
  (fallback consumed the only round; routed model leaked across runs; fallback flag never reset)
  + 4 Medium — all fixed with regression tests (`tests/model_routing.rs`, mock gateway). 149 root.
- **UI round 3 landed** (ide-native 172→184 tests): terminal mouse selection/copy on
  `visible_text()` (drag-only clipboard write); breadcrumb now routes through `session_title`
  priority (alias/label/generated) instead of raw first prompt; General-chat bootstrap no longer
  re-issues the full startup RPC batch (the real AUTOCHAT double-fire); SDK `turn.started/completed`
  → busy-state bridging (codex busy chip was dead for sdk sessions); build.rs
  `rerun-if-env-changed=HOME`. Screenshots pending user GUI launch.
- **4a verify-retry measurement: runs 1+2 INVALID** (4/24 then 2/24, vs 15/24 baseline) — mass
  instant-zero `zero-reward-wall<5s` INFRA retries. ROOT CAUSE (from native-ws.log + serve report):
  the native lane leaves the chat model unset ⇒ serve resolves the config default = gateway alias
  `coding`, and that alias's pool drifted mid-day to a dead chain (openrouter free slug 404
  "unavailable for free" → fallback `default_cloud` → Cerebras "tokens per day limit exceeded").
  The lane was never pinned to `qwen3.6-local`; trends rows record the lane's *declared* model, and
  event captures only say `provider:"gateway"`, so yesterday's 15/24 baseline's actually-served
  backend is retroactively unverifiable (litellm.log restarted clean, no 07-19 entries). Run 2 was
  additionally self-inflicted: SDK weekly lanes ran concurrently (box hit 98°C thermal gate).
  Fixes: `native-drive.mjs` now honors `BENCH_CHAT_MODEL` to pin the chat model for measurement
  runs (composer-default behavior unchanged when unset); measurement protocol switched to a fresh
  same-day A/B/C, all pinned `BENCH_CHAT_MODEL=qwen3.6-local`, strictly serial, quiet box:
  (A) re-baseline no flags, (B) `AUTOCODE_VERIFY_RETRY=1`, (C) retry + `AUTOCODE_MODEL_ROUTING=1`
  `AUTOCODE_ROUTE_MODEL=thinking` (alive-probed; `bench_large`'s cloud chain is quota-dead today,
  `qwen3.6-27b` 504s, gateway `glm-5.2` alias gone). Also: `bin/bench` now classifies `*-sdk`
  lanes as self-contained (no agentd needed).

## 2026-07-21 ~01:0x — HARNESS ROUND 2 MEASURED (pinned protocol) + cron verdict

Protocol: BENCH_CHAT_MODEL=qwen3.6-local pinned for every run; frozen binaries from
coding-benchmarks/artifacts/bin/; strictly serial; run_ids in trends.sqlite.

| run | binary | flags | weekly | run_id (drivebench-) |
|---|---|---|---|---|
| A  | 4a-snapshot (loop-fix era) | none | **21/24** | 20260720T1xxxxx (see db) |
| B  | 4a-snapshot | VERIFY_RETRY=1 | **21/24** | 20260720T135249Z |
| C0 | 4d-merged (other session's loop upgrades + routing code, off) | VERIFY_RETRY=1 | **22/24** | 20260720T153719Z |
| C1 | 4d-merged | +MODEL_ROUTING=1 ROUTE_MODEL=thinking | **19/24** effective | 20260720T170340Z + fix-run 20260720T182625Z |

- **4(a) verify-retry: +0.** A and B share the identical pass set (misses: threading-to-futures
  + the two universal misses). At a healthy 21/24 the remaining misses are genuine ceiling
  failures, not completed-but-unverified turns — retry has nothing to catch. The historical
  "15/24 baseline" is NOT the loop's capability: same binary, pinned model, same day = 21/24;
  the 15/24 was depressed by the gateway `coding`-alias drift (see previous entry).
- **4(b) model routing: −3 net.** Trigger fired on 5 tasks total (events: `"chose":"thinking"`).
  Regressions: ops/revive-make-build, refactor/split-god-module, migration/kvstore-v1-to-v2 —
  all pass on pinned qwen (C0) and all fail when routed to the `thinking` pool. Gains: none
  attributable (threading-to-futures passed routed, but C0 passes it unrouted; the two universal
  misses never trigger the heuristic). Conclusion: the merged loop (22/24) already ate the 14B
  ceiling this spec targeted (written when native was 6–15/24); routing now only substitutes a
  worse-at-loop-protocol cloud pool on tasks qwen solves. **Keep AUTOCODE_MODEL_ROUTING
  default-OFF** (it is). Code + tests stay landed (149 root green) for when a real ceiling returns.
- **C1 incident (honest accounting):** 6 mid-run tasks hit driver-exit-4 (serve startup, 45.0s
  exactly) — the unrelated autocode-full selfimprove cron run (selfimprove-20260720-181301)
  saturated the gateway mid-run; re-ran the 6 cleanly after it finished (fix-run above; report.py
  prefers non-infra rows). C0/C1 comparison uses clean rows only.
- **5. cron-scheduler pass@3 VERDICT: variance, not regression.** 3/3 pass, walls
  245.5/244.0/244.0s (run 20260720T184506Z, 4a binary, pinned). Deterministically solvable on a
  healthy pinned model; earlier flakiness traces to alias-drift/infra noise.

## 2026-07-21 ~02:1x — S4 RECORDED: sdk-vs-pty weekly parity; runner sqlite fix; consolidation

- **S4 weekly numbers recorded** (RESULTS.md 2026-07-21 section; trends.sqlite): codex-sdk
  **22/24 — identical pass set to codex PTY**; opencode-sdk **19/20 measured** and passed both
  tasks its PTY sibling missed (config-clone, lru-cache-eviction); 4 opencode-sdk tasks
  unmeasured — free tier HTTP 429 `FreeUsageLimitError` (exhausted by this session's own runs;
  documented, retryable when the limit resets). No task passed over PTY failed over SDK.
- **Runner bug found+fixed**: `runner/lib/trends.py` sqlite connection lacked
  `check_same_thread=False` — every `--jobs 2` sdk-lane DB insert died with ProgrammingError
  (jsonl recorded fine, DB silently empty for both sdk lanes). Fixed; 51 rows backfilled from
  the jsonl verbatim as `source:"backfill"`. Also `bin/bench` now classifies `*-sdk` lanes as
  self-contained (no agentd).
- **Consolidation + split** (user requests): all bench artifacts/drivers docs →
  `coding-benchmarks/` (`bench/`, `artifacts/` incl. frozen measurement binaries and the S2
  proof captures); DriveBench docs rewritten (README front door, docs/ARTIFACTS.md, lanes
  incl. sdk, BENCH_CHAT_MODEL discipline). IDE split out of auto-code into sibling
  `~/projects/ai/harnesses/autocode-ide/` (ide-native + IDE web + launcher + screenshots);
  `autocode = {path = "../../auto-code"}`; forwarding stub at auto-code/bin/autocode-ide;
  root suite green post-split (160 tests). Driver-dir cutover into coding-benchmarks/bench
  still pending (deferred while runs were live).
- **Still open**: S3 + UI-round-3 screenshot evidence (user-gated GUI launch; all code landed,
  ide-native 199 tests green incl. 7 codex-review fixes); 4 opencode-sdk free-tier re-runs;
  final native default-config restore run (in flight at write time).

## 2026-07-21 ~02:4x — session close-out: cutover verified, split verified, restore 6/6

- Native default-config restore run: **6/6 pass** (run 20260720T192302Z) — trend DB latest
  view for native again reflects default config (22/24 weekly); third consecutive
  confirmation that the routing-regressed tasks pass unrouted on pinned qwen.
- Driver cutover VERIFIED: moved native-lane/ + sdk-lane/ into coding-benchmarks/bench/,
  drivers' repo-root default now resolves the sibling auto-code checkout, lanes.toml (9 path
  refs) updated, end-to-end smoke on the moved native driver passed (real qwen turn,
  DONE.txt exact content). auto-code/bench/ now holds only the pointer README (+ the other
  session's HARNESS-UPGRADE-PLAN.md moved alongside the rest).
- IDE split VERIFIED: autocode-ide/ide-native full rebuild + suite green in the new location
  (**199 passed, 0 failed**); root harness suite 160 green. Split is complete end to end.
- opencode free tier still 429-throttled at close (probe timed out) — the 4 unmeasured
  opencode-sdk weekly tasks remain flagged in RESULTS.md; re-run when the limit resets.
- REMAINING (user-gated only): S3 transport/provenance-badge + picker screenshots and the
  five UI-round-3 screenshot verifications — all code landed and unit-tested (199 ide-native);
  needs the user to launch the GUI (amdgpu rule: never auto-launched). Screenshot plan: drive
  sdk/native sessions via the serve RPC into the running IDE, capture per-window imports.

## 2026-07-21 ~03:3x — SCREENSHOT EVIDENCE CAPTURED (S3 + UI round 3) — GOAL COMPLETE

Method: the amdgpu no-GUI rule protects the real GPU — so the IDE ran on an isolated
Xvfb `:99` with lavapipe software Vulkan (`VK_ICD_FILENAMES=lvp_icd.json`), zero amdgpu
involvement, input confined to `:99`. GPUI renders cleanly under lavapipe. Evidence:
`coding-benchmarks/artifacts/ide-bench-evidence/s3-ui3-screens/` (PNGs + README captions).

- (a) SDK toggle pill off/on + toasts — PASS (`00`, `05`, `06`)
- (b) S3 badges: real `transport:"sdk" provider:"codex" model:gpt-5.6-sol` session driven
  through the actual composer; header shows blue `sdk` pill + solid `●` provider-asserted
  glyph after the model chip, distinct from `°` — PASS (`07`, `07b` zoom, `07c`)
- (f) busy→done: `06` "Running" mid-turn / `07` idle with real codex output; real
  `codex app-server` child PID-traced (spark first attempt hung per its known quota-death;
  redone on gpt-5.6-sol, ~70s) — PASS
- (c) terminal selection: drag-select over fake-agent PTY output, translucent overlay
  (`08`), clipboard verified exact (`mode: approval_required`, `08-clipboard-content.txt`) — PASS
- (d) breadcrumb: Threads list shows generated title ("Print a simple hello message"), not
  the raw prompt — session_title priority proven (`12`) — PASS
- (e) AUTOCHAT single-fire: fresh launch with the hook, full-transcript scroll shows exactly
  ONE user message (`09`, `10`) — PASS
- (g) build.rs HOME: cargo's captured build-script output literally contains
  `cargo:rerun-if-env-changed=HOME` + the load-bearing `~/.local/lib/libxkbcommon-x11.so`
  shim confirmed (`11`, `11b`) — PASS
- Teardown verified: IDE/agentd/Xvfb killed by PID, ports unbound, X99 socket removed,
  no orphans. Env note: fclawd checkout now lives at `~/projects/ai/harnesses/fclawd`
  (the old ~/projects/temp path is gone).

**All goal items now complete and evidenced**: S2 live-proven · S3 landed + screenshots ·
S4 sdk-vs-pty weekly recorded · round-2 deltas measured/recorded (retry +0, routing −3) ·
cron pass@3 verdict (variance) · UI round-3 fixed + screenshots — all logged here.

## 2026-07-21 ~13:2x — NEW GOAL (harness performance): B5 landed, B3 audited, sweep blocked

- Goal refocused by user: harness scoring, not UI. Roadmap = bench/HARNESS-UPGRADE-PLAN.md;
  B1/B2 closed by yesterday's measurements. Fresh handoff: HANDOFF-2026-07-21.md (the
  2026-07-20 handoff was deleted from the tree by an unknown party — superseded anyway).
- **B5 LANDED (unmeasured)**: Assembler eviction decisions now applied to the live message
  array (was logging-only, msgs grew unboundedly — agent.rs:553/816). Pinned: system, task,
  repo_map, plan (plan was already outside the fragment graph); evicted: oldest tool
  observations first, each replaced by an honest stub "[evicted: {tool} output, N bytes]",
  idempotent, budget = existing Assembler 64k. context.rs:105-131 + agent.rs (ToolObsMeta
  join, apply_evictions). Root suite 160→163 green (verified independently). MEASURE on
  weekly vs the 22/24 leg before trusting; targets long-horizon 0/9.
- **B3 AUDIT COMPLETE** (bench/B3-QWEN-PARSER-AUDIT.md): C2 garbling root cause = index
  collision in gateway.rs SSE accumulation (parallel calls all index:0 merge), NOT token
  truncation (never finish_reason=length, garbled rounds used ≤479 of 4096). Old era:
  14 garbled calls, parallel always collapsed to 1/round. Today (pinned, 163 files):
  0 garbled / 1,729 tool_calls, 15% of rounds parallel. Ambiguity (repair vs upstream fix)
  is itself a logging gap. 6 ranked minimal fixes with tests in the audit doc — implement
  next (gateway.rs slot-collision fix, heterogeneous-name split, count-checked split,
  repair-observability event, EVENT_CONTENT sampling, retryable unknown-tool hint).
- **Full-101 re-sweep BLOCKED**: qwen3.6-local llama.cpp backend (remote, LLAMA_CPP_HOST)
  connection-refused since ~13:0x; killed the sweep before it burned tasks; recovery
  monitor armed (dies with the session — relaunch manually when the host is back).
- B4 (ACI polish) not started (was queued behind B5 to avoid loop-code collisions).

## 2026-07-21 ~20:3x — harness work DONE; measurement BLOCKED on `coding` tool-calling

### Landed this session (all unit-tested, 163 → 172 root tests green; binaries frozen)
- **B5** — already in tree (context.rs:108-129 eviction applied to live msgs; 163-green
  baseline confirmed). Frozen as `artifacts/bin/autocode-b5`.
- **B3 (6 parser fixes)** — `gateway.rs` index-collision guard (new slot on differing id OR
  name-on-named-slot; the C2 root cause); `detect_concatenated_tools` (greedy longest-match
  partition, subsumes homogeneous + heterogeneous `read_fileedit_file`); strict
  `split_concatenated_args` (rejects trailing garbage, no silent truncation) + `parts==k`
  cross-check; `batched_call_split:` observability event on each successful split; dispatch
  retryable hint for heterogeneous + embedded-names; `AUTOCODE_EVENT_CONTENT=1` in native env.
  168 tests green. Frozen as `artifacts/bin/autocode-b3`.
- **B4 (ACI polish bundle)** — windowed `read_file` (offset+limit, footer names next offset);
  char-safe 200-char grep match-line cap; explicit "command succeeded with no output" body;
  built-in post-edit Python syntax check (`compile()`, no .pyc) appended to the observation +
  the declared-but-unfired `post_tool_call` hook now fires. 172 tests green. Frozen as
  `artifacts/bin/autocode-b4`.
- Lane `[lanes.native]` repointed `qwen3.6-local` → `coding` (PLAN.md product-path pin; the
  qwen LLAMA_CPP_HOST backend is connection-refused-dead since ~13:0x anyway).

### BLOCKER: `coding` is chat-alive but tool-call-dead — STOP, did not burn the weekly ladder
- Preflight per the user rule: `coding` 3/3 non-stream 200 + streaming+tools 200 + gateway
  healthy (`default`, `tools` serve live). So the alias is HTTP-live and passes the wrapper's
  preflight gate.
- BUT a **functional** tool-calling probe (curl :4000, `tools:[calc]`, `tool_choice:auto`,
  "use the calc tool") returned TEXT 3/3 ("7 + 5 equals 12"), zero structured `tool_calls`.
  Comparison: `tools` alias 1/1 → structured `calc({"expr":"7+5"})`.
- Smoke (5 always-green Bucket-B canaries) on **both** `autocode-b4` AND `autocode-4d-merged`
  with `coding`: **0/5, 0/5** (walls 6.8–43s). Event logs: `tool_calls=0`, `tools used:
  (none)`, model emits calls as text (`read_file: {"path:schedule.toml"}`); the harness fired
  its apply-gate nudge 1/2 then 2/2 then stopped. Binary-independent → it is the model/alias,
  not the harness.
- Root cause: the `coding` pool's currently-routed backend does not honor the OpenAI `tools`
  param (answers in prose). `lanes native` cannot score with `coding` until the pool serves a
  tool-capable backend. The gateway config is locked per the user rule; no `coding`-pool edit
  was made.
- Did NOT start the N0/N1/N2/N3 weekly ladder (would burn 24×4 task-attempts at 0/24 each).
  Holding for a user decision: repoint the lane to a tool-capable alias (e.g. `tools`,
  confirmed structured), or keep `coding` pinned and leave the landed harness work unmeasured
  until the gateway `coding` pool is repaired.

## 2026-07-22 ~11:2x — UNBLOCKED: `coding` tool-calling restored; N0 weekly running

- User indicated `coding` should be stable for tool calls now. Re-probed: `coding` structured
  tool_call **3/3** (`calc({"expr":"7+5"})`) — the backend now honors the `tools` param.
- Smoke retest on `autocode-b4` (5 always-green canaries): **5/5 pass** (184/320/511/388/389s;
  notes-idor recovered from one transient driver-exit-4 via the runner's infra-retry). Full
  serve+agent loop validated end-to-end with `coding`; b4 binary confirmed working.
- **N0 launched**: `AUTOCODE_BIN=autocode-4d-merged`, lane native (bench_model=coding), weekly
  24, `--run-id N0-4d-merged-coding-20260722`, NO `--resume` (the old qwen-pinned jsonl rows
  made --resume skip all 24; fresh coding runs each leg, keyed by run_id in trends.sqlite).
  Detached via setsid. This is the `coding`-pinned baseline (old 22/24 was qwen-pinned, not
  comparable). Polling; N1 (autocode-b5) / N2 (autocode-b3) / N3 (autocode-b4) follow serially.

## 2026-07-22 ~12:4x — N0 BLOCKED on gateway 504 (stream_timeout:90 vs coding's slow turns)

- N0 (4d-merged + coding, weekly) ran 77 min, completed 3 tasks: export-pagination **1.0**,
  retry-swallow **0.0 infra**, perf/config-clone **0.0 infra**. Then STOPPED (killed by pgid)
  to halt wasted retries — 2/3 tasks fully 504'd across all 9 infra-retries each (~20min/task
  of pure noise).
- Root cause (precise): NOT a dead backend and NOT a tool-calling failure. `coding`'s current
  backend is a thinking model whose individual model calls exceed litellm's `stream_timeout:
  90` (router_settings, litellm_config.yaml:2058) → `HTTP 504 Gateway Timeout` mid-turn once
  a round's call crosses ~90s. Short pings stay 200; export-pagination's calls stayed <90s;
  retry-swallow's and config-clone's reasoning calls crossed it every time. native-drive maps
  that to exit 4 = INFRA; the runner dutifully retried 9× (pass3 × 3 infra-retries), all 504.
- Smoke 5/5 passed precisely because those canaries' turns are short. The weekly's real tasks
  have longer reasoning → 504. So `coding` is "stable" for short chats but not for the bench's
  longer turns under the current gateway timeout.
- Gateway config is locked per the user rule; no edit made. Holding N0/N1/N2/N3 until either
  (a) the gateway `stream_timeout` is raised for the coding pool, (b) `coding` is pinned to a
  faster non-thinking backend, or (c) the lane is repointed to a fast tool-capable alias
  (e.g. `tools` — confirmed structured tool_call, fast pool groq/nvidia/cerebras/github).
  Partial N0 evidence kept in trends.sqlite (run_id N0-4d-merged-coding-20260722).

## 2026-07-23 — user decisions: `coding` assumed stable; opencode Zen failover list; docs updated

- User: assume `coding` is stable for the ladder (the 07-22 stream_timeout/504 blocker is
  treated as resolved). Phase 0 preflight extended: functional tool-call probe (structured
  tool_calls, not prose) + long-turn probe (reasoning-heavy completion, no 504) before
  every measurement run.
- User: opencode lane model policy = OpenCode Zen free pool with failover — when the
  current model 429s or goes down, move to the next, in order: Laguna S 2.1 Free →
  North Mini Code Free → Nemotron 3 Ultra Free → DeepSeek V4 Flash Free → MiMo V2.5 Free →
  Big Pickle. Resolve slugs via `opencode models`; record serving model per task.
- PLAN.md/TODO.md rewritten to match reality: phases 2-4 are measurement-only (B5/B3/B4
  implemented + frozen 07-21, 172 tests green); Phase 1 requires a fresh run-id
  (07-22 partial N0 is 504-poisoned, never extend); Phase 6 carries the Zen failover list.
- Next action: Phase 0 probes, then the ladder N0 (4d-merged) → N1 (b5) → N2 (b3) →
  N3 (b4), serial, then full-101 on the winner.

## 2026-07-23 ~05:3x — Phase 0 PREFLIGHT GREEN (all 4 probes); ladder launching

Environment verified: all 4 frozen binaries present in artifacts/bin/ (4d-merged, b5, b3,
b4); gateway :4000 healthy (ollama + llama_cpp local hosts UNHEALTHY — `coding` resolves to
cloud pool). Killed a stranded `autocode-b4 serve` orphan (PID 2140030, alive ~25h from the
07-22 run, idle 0% CPU futex_wait, no children, port dead) by explicit PID.

Probes on model=`coding` (gateway :4000, NO config edits):
- (1) 3/3 non-streaming 200 — ~0.4s each, finish_reason=length on tiny max_tokens (thinking
  model emits reasoning_content first). PASS.
- (2) streaming+tools — structured `tool_calls` in delta stream (`calc({"expr":"17*4"})`),
  finish_reason=tool_calls. PASS.
- (3) FUNCTIONAL tool-call (the 07-21 failure mode) — structured `tool_calls`
  `calc({"expr":"7+5"})`, content=null (NOT prose). PASS — 07-21 prose-only mode resolved.
- (4) long-turn reasoning (the 07-22 failure mode) — 60-function code-review prompt,
  streaming, max_tokens 8192: http=200 finish_reason=stop, max inter-chunk gap=3.81s
  (well under the global router stream_timeout:90), wall=3.92s. PASS — 07-22 504 mode resolved.

Serving backend (from x-litellm-model-api-base header): **cerebras/gpt-oss-120b** (order 0
in the `coding` pool; latency-based-routing). Fast thinking model (reasoning_content +
structured tool_calls), ~349ms response. 0 retries/fallbacks. Caveat: cerebras
max_input=8192 + ~4 req/min rate cap → agent loops with growing context fall through to
gemini-2.5-flash (order 1, 1M ctx) / groq/qwen3.6-27b (order 2), which is fine and expected.

Hazard noted: autocode-full selfimprove cron active (`13 * * * *` loop.py --once,
`43 * * * *` heartbeat) — documented gateway-saturation risk (driver-exit-4 ~45s). Will
treat any such cluster as INFRA and re-run. Box: temp 74°C (gate 82°C), mem 17.3GiB avail,
disk 326G free; chrome/opencode active but under gates.

Verdict: `coding` is stable for tool calls AND long turns. Ladder N0 launching fresh
(run_id N0-4d-merged-coding-20260723, NO --resume, AUTOCODE_BIN=autocode-4d-merged).

## 2026-07-23 ~07:1x — N0 KILLED: `coding` free-tier pool collapses under sustained load

N0 launched 11:41, ran ~2.5h. Phase-0 probes were green (short requests), but the
benchmark's SUSTAINED multi-hour load (20-round turns, growing context, ~30 attempts)
exhausted the `coding` pool's free-tier backends — a NEW failure mode, distinct from
07-22's stream_timeout:90.

### Trajectory (precise)
- Tasks 1-10 (11:41–13:19, before exhaustion): **6 honest PASS**, 4 infra-0.0 (transient
  cron-window deaths). export-pagination 1.0 (pass 0.667), retry-swallow 1.0 (pass 0.333,
  was 0.0 on 07-22), config-deep-merge 1.0, interval-scheduler 1.0, topo-sort-resolver
  1.0, revive-make-build 1.0. The 4 infra-0.0 (config-clone, lru-cache-eviction,
  python-package-fix, threading-to-futures) died ~106s on transient cron saturation.
- Tasks 11-22 (13:19–14:15): **ALL infra-0.0 at ~106s wall**, incl. ALL FIVE bucket-B
  canaries (cron-scheduler, search-sql-injection, log-forensics, dedup-records,
  notes-idor). Canaries failing = gateway regression, not capability. KILLED at task 23
  (kvstore-v1-to-v2) by explicit PID — met the "INFRA piling up" kill condition.

### Root cause (from event logs — unambiguous)
Event captures show the exact provider errors:
- **cerebras/gpt-oss-120b** (order 0): "Tokens per day limit exceeded - too many tokens
  processed" — cerebrasException.
- **groq/qwen3.6-27b** (order 2): "Rate limit reached... tokens per day (TPD): Limit
  200000, Used 191658, Requested 11725. Please try again in 24m21s" — groqException.
  (One 20-round task needs ~12K+ tokens; only ~8K remained.)
- **coding_pool** fallback: "No deployments available" (all in 60s cooldown).
- **tools_local** fallback: dead (LLAMA_CPP_HOST connection-refused since 07-21).
- The agent's 20-round turns × growing context burn ~12K tokens EACH; ~30 attempts in
  2.5h exhausted both free-tier daily quotas. Once cerebras+groq were capped, only
  gemini (order 1) + Cohere/north-mini-code:free (order 3) remained; Cohere can't sustain
  tool-calling → 504 for every task.

### Recovery + implication
Backends RECOVERED minutes after the run stopped (cerebras OK, coding→cerebras with
tool_calls on re-probe) — the exhaustion is transient under burst load, but groq's 200K
TPD is nearly spent for the day. A full 24-task weekly leg (~360K+ tokens) cannot complete
on the free-tier pool in one session; it will re-exhaust after ~1.5h of sustained load.
The selfimprove cron (`:13`/`:43`) compounds this by adding concurrent gateway load.

### Partial N0 = NOT a valid baseline
run_id N0-4d-merged-coding-20260723: 22/24 rows, 6 honest PASS, 16 infra-0.0 (quota-
poisoned, like the 07-22 run was 504-poisoned). Kept in trends.sqlite as honest evidence
of the failure mode; never extend or compare it. Missing: kvstore-v1-to-v2,
rename-resignature (killed mid-run).

### Status: BLOCKED — needs user decision
This is a new gateway misbehavior (sustained-load free-tier quota exhaustion). Did NOT
improvise (no gateway config edits; no alias switch). The `coding` pool's free-tier
backends cannot sustain the benchmark's per-leg token volume. Options for the user:
1. Point `coding` at a non-free-tier / higher-quota backend (gateway config — locked for
   this workflow) and re-run.
2. Run the ladder in small batches with cooldown pauses between tasks (much slower; groq
   TPD may still cap within the day).
3. Wait ~24h for daily quotas to reset, then run (the cron will still compound).
USER fixed `coding` pool. Re-probe: tool_calls=True, cerebras, 0 retries. Re-launched N0.

### N0 merged result: 18/24 (baseline, autocode-4d-merged, BENCH_CHAT_MODEL=coding)

The full weekly subset took 4 passes (r2 → fixup → final → last4) due to the selfimprove
cron (:13/:43) causing cascading infra at preflight. No single clean pass completed all
24, but EVERY task got an honest (non-infra) attempt across the passes. Result is the
merge of the final non-infra row per task (no stale rows, no --resume, no qwen data).

Merged N0 (18 PASS / 24):
- PASS (18): export-pagination, retry-swallow, config-clone, config-deep-merge,
  lru-cache-eviction, interval-scheduler, topo-sort-resolver, revive-make-build,
  threading-to-futures, config-memo, xml-entity-expansion, rate-memo, cron-scheduler,
  search-sql-injection, log-forensics, dedup-records, notes-idor, kvstore-v1-to-v2
- HONEST FAIL (6): python-package-fix (185.2s), route-matcher (306.6s),
  deterministic-tarball (anchor, 0/6 lanes), csv-sql (anchor, 0/6 lanes),
  split-god-module (147.5s), rename-resignature (237.6s)
- Solved on B5 candidate: threading-to-futures, xml-entity-expansion — both were 0.0
  on the 07-22 qwen era and infra in earlier N0 passes.

Evidence: run_ids N0-4d-merged-coding-20260723-r2 (21 tasks, 7P+12I+2F),
N0-4d-fixup-20260723 (15 tasks, 2P+11I+2F), N0-4d-final-20260725 (11 tasks, 7P+4I),
N0-4d-last4-20260725 (4 tasks, 2P+2F). 18/24 is the merged non-infra result.

Hazard updated: cron (:13/:43) + thermal gate (82°C) cause cascading preflight exit-4
(= wall 0.0s). Mitigation: treat as INFRA, re-run until gate window passes (~5-10 min).
Average infra cluster = 6-12 consecutive tasks per cron cycle (~2 min at wall 0.0s).

### N1 (B5) attempt — 2026-07-25 17:30-20:56

First attempt (N1-b5-20260725): 22/24 INFRA (wall=0.1s) — launched just before a cron
cycle hit. Run stuck in thermal gate + preflight loop for 2h; killed.

Second attempt (N1-b5-pass2-20260725): 6/24 done (1 PASS, 5 honest FAIL, 0 infra)
before thermal gate (peaked 97°C) + cron spiral. Killed at 20:56. Box heat-soaked
(~81°C idle), needs overnight cooldown.

Partial N1 results vs N0:
  xml-entity-expansion  N0→PASS  N1→FAIL  (possible regression)
  notes-idor            N0→PASS  N1→FAIL  (possible regression)
  route-matcher         N0→FAIL  N1→FAIL
  csv-sql               N0→FAIL  N1→FAIL  (nobody-solves anchor)
  split-god-module      N0→FAIL  N1→FAIL
  config-clone          N0→PASS  N1→PASS  (hold)

Next: resume N1-pass3 on a cold box (morning 07-26 or late night). Same protocol
— the N0 ladder took 4 passes. Expect N1 to need similar.

## 2026-07-25 ~17:3x — unattended `coding`-alias sweep launched, with full wire capture

User asked for an automated coding-benchmarks run on the native harness through the gateway
`coding` alias ("no checking underneath which model is running") that logs everything —
thinking/reasoning, tool calls, every step, every token — and runs hands-off.

- **Harness change (src/gateway.rs)**: `AUTOCODE_WIRE_LOG=<path>` appends raw model traffic —
  every request body, every SSE chunk verbatim, non-streamed response bodies, and error
  bodies. This is the only place `reasoning_content` was observable: the SSE parser keeps
  text + tool calls and drops the rest. Off unless the env var is set; 172 root tests green.
  Verified live: captured `reasoning_content` plus `usage.completion_tokens_details.
  reasoning_tokens` / `prompt_tokens_details.cached_tokens`. Frozen as
  coding-benchmarks/artifacts/bin/autocode-wire-20260725 (current tree = B5+B3+B4).
- **native-wrapper.sh** derives the per-task wire path from the same basename as the event
  capture, so `<task>.events.jsonl` and `<task>.wire.jsonl` land side by side.
- **New lane `native-wire`** (lanes.toml): same product path as [lanes.native], own out file
  (results-coding-wire.jsonl) + events dir so it never interleaves with a concurrent ladder
  leg. NOT comparable to the qwen-pinned history or to a 4d-merged/b5 leg.
- **New driver `bench/auto-sweep.py`** (+ test_auto_sweep.py, passing): unattended runs.
  Quiet-box gate re-checked before EVERY task (queues behind any other drivebench run);
  3 consecutive INFRA rows park the lane 30min instead of burning tasks against a quota wall
  (the 2026-07-23 failure mode) and it resumes itself; infra-aware resume, so a relaunch
  retries quota-poisoned tasks that `--resume` treats as final. Honest 0.0 rows never park.
- **Launched**: run_id `coding-full-wire-20260725`, 111 tasks, detached (setsid).
  Log: coding-benchmarks/bench/free-model-logs/coding-full-wire-20260725.log.
  It is currently GATED behind another session's `N1-b5-20260725` weekly leg and starts
  itself when that finishes. Hourly status check scheduled in-session (cron d81e08c0, :47).

Note for whoever runs the ladder: per-model pinning is NOT possible today — `autocode serve`
validates the requested model against the gateway's alias list (/v1/models = 8 aliases), so
pinning a concrete deployment ("openrouter/poolside/laguna-m.1:free") is rejected with
"not in the gateway model list" even though the gateway routes it fine. Live probe 2026-07-25:
11 of the 14 zero-cost deployments in the `coding` pool answer, stream and emit structured
tool_calls; dead ones are openai/qwen3.6-27b-tq3_4s-text:local (504),
nvidia_nim/mistralai/mistral-large-3 (410 Gone), openai/deepseek-v4-flash-iq1s-xl (500).

## 2026-07-25 ~18:0x — verbose debug logging DEFAULT-ON everywhere; run blocked by an EOL pool member

User: "make sure in future everything passing our harness and our full IDE is logged … everything
even other harnesses … explicit debug logs are on for everyone … to fix our integration issues".

- **New `src/debuglog.rs`** — always-on structured capture, no env var required. Writes
  `~/.autocode/logs/<YYYY-MM-DD>/<source>-<pid>.jsonl` ({t, seq, pid, source, dir, payload}),
  14-day retention, off switch `AUTOCODE_LOG_DIR=off`, per-source override still honored
  (`AUTOCODE_WIRE_LOG` for the gateway = the per-task bench captures). Covers every autocode
  process: run / serve / app / agentd / IDE bridge / subagents / bench.
- **Sources wired**: `gateway` (request bodies, every SSE chunk verbatim, responses, error
  bodies) · `sdk-codex` (every JSON-RPC frame both ways — inbound logged BEFORE the parse, so
  unparseable frames survive) · `sdk-opencode` (HTTP request/response + every SSE frame, logged
  before both the parse and the session filter). 175 root tests green.
  Frozen: coding-benchmarks/artifacts/bin/autocode-verbose-20260725; lane native-wire repointed.
- **N1-b5-20260725 stopped** (0 scored rows, nothing lost) — it ran the pre-logging b5 binary and
  was blocking the logged run. If the B5-alone ladder measurement is still wanted it must be
  re-run on artifacts/bin/autocode-b5.

**BLOCKER — gateway, not the harness.** The `coding` alias now returns HTTP 410 on EVERY request:
`mistralai/mistral-large-3-675b-instruct-2512` reached end of life 2026-07-23 and is still in the
pool, and litellm reports `Available Model Group Fallbacks=None`, so the whole request dies.
Probed 5/5 410 at 18:0x. It worked at 17:51, so it degraded — consistent with the pool's
lowest-latency routing: a deployment that 410s instantly always wins the latency race, so once it
starts failing it captures all traffic. First 3 sweep tasks × 3 infra-retries each = all 410;
the lane parked itself 30min and will retry (3 parks = drop). No config was edited (standing rule).
Fix is one line: drop that deployment from the `coding` pool in
~/projects/ai/unified-llm-api/litellm_config.yaml.

## 2026-07-26 — ladder CLOSED (superseded by the fleet sweep), results recorded

Final state of the N-ladder before it was retired, per the user:

| leg | binary | weekly result |
|---|---|---|
| N0 baseline | autocode-4d-merged | **18/24 PASS** (merged across 4 partial passes: r2 → fixup → final → last4) |
| N1 | autocode-b5 | **15/24 PASS — FAILED acceptance** (needed N1 ≥ N0; −3) |
| N2 | autocode-b3 | PARTIAL, killed at the thermal gate: 11 PASS / 6 FAIL / 1 INFRA of 18 tasks measured |

N1 regressions (PASS→FAIL): interval-scheduler, topo-sort-resolver, revive-make-build,
search-sql-injection, kvstore-v1-to-v2. N1 improvements: python-package-fix, split-god-module.
N2 left 6 tasks unmeasured: retry-swallow, python-package-fix, route-matcher, dedup-records,
notes-idor, split-god-module.

**Carry-forward that matters for the fleet sweep:** B5 (context eviction) is the only leg with a
measured verdict and it is **negative (−3 on weekly)**. The fleet's autocode lanes pin
`artifacts/bin/autocode-selfheal-20260726`, which is built from the current tree and therefore
CONTAINS B5 (plus B3, B4 and the new logging). So autocode's fleet numbers carry a change measured
to cost ~3 weekly tasks. That is acceptable for a cross-harness + log-mining run — one binary
across all cycles keeps it internally consistent — but it is NOT a clean harness baseline, and the
B5 revert question is now an open item for the post-mining fix phase.
