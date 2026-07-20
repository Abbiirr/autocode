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
