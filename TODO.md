# TODO — native harness performance (see PLAN.md for acceptance details)
# STATUS 2026-07-23: all code DONE + frozen (b5/b3/b4, 172 tests green) — only
# measurement remains. Assume `coding` stable (user 2026-07-23).

## Phase 0 — preflight (assume `coding` is stable; NEVER edit the gateway config)
- [x] Probe model=coding: 3/3 non-streaming 200 + 1 streaming+tools OK + 1 functional
      tool-call probe (structured tool_calls, not prose) + 1 long-turn probe (no 504);
      record serving backend  (2026-07-23: all 4 PASS; backend=cerebras/gpt-oss-120b)
- [x] If probes fail: stop, report to user, wait — no runs against a dead alias  (n/a; passed)

## Phase 1 — baseline (COMPLETED 2026-07-25)
- [x] Merged N0/24 = 18 PASS / 24 weekly tasks across 4 passes (r2→fixup→final→last4).
      No single clean pass due to cron + thermal gate infra, but every task has an honest
      non-infra result. See BENCH-LOOP-PROGRESS.md for full run_ids and per-task scores.
      Hazards documented: cron (:13/:43) + thermal gate (82°C) = cascading preflight exit-4.

## Phase 2 — measure B5 (build done; 2 partial attempts, 6/24 honest so far)
- [x] Build + freeze artifacts/bin/autocode-b5 (2026-07-21, 163 tests green)
- [ ] Weekly run vs N0 (same pin); record N1 + long-horizon partials
      **BLOCKED 2026-07-25 20:58: thermal gate + cron cascade. 2 attempts killed.
      6/24 honest (1 PASS, 5 FAIL). Box heat-soaked (81°C+). Needs overnight cooldown
      and/or resuming in early morning before cron cycles.**
      Partial N1: xml-entity-expansion FAIL, notes-idor FAIL — possible regressions
      vs N0 (both PASS). Config-clone holds (PASS on both). 18 tasks remain unmeasured.
- [ ] Keep (N1 ≥ N0) or diagnose before proceeding

## Phase 3 — B3 parser fixes (bench/B3-QWEN-PARSER-AUDIT.md)
- [x] All 6 fixes implemented + tested (2026-07-21, 168 green; frozen autocode-b3):
      slot-collision guard, concatenated-name split, parts==k check,
      batched_call_split event, EVENT_CONTENT sampling, retryable unknown-tool hint
- [ ] Weekly N2 vs N1; garbled names = 0; record batched_call_split count

## Phase 4 — B4 ACI polish
- [x] All 4 items implemented + tested (2026-07-21, 172 green; frozen autocode-b4):
      post_tool_call lint hook, windowed read_file, capped grep lines,
      explicit "command succeeded with no output"
- [ ] Weekly N3 vs N2 (bar: +2); token/attempt recorded

## Phase 5 — headline
- [ ] Full-101 sweep, best config, BENCH_CHAT_MODEL=coding, serial, quiet box
- [ ] Per-category results → trends.sqlite + RESULTS.md (model stated)
- [ ] Re-rank failure clusters; decide B6/B7/B8 from data

## Phase 6 — loose ends
- [ ] 4 opencode-sdk weekly tasks (csv-sql, split-god-module, kvstore-v1-to-v2,
      rename-resignature) on the OpenCode Zen free pool; failover order (user
      2026-07-23): Laguna S 2.1 Free → North Mini Code Free → Nemotron 3 Ultra Free →
      DeepSeek V4 Flash Free → MiMo V2.5 Free → Big Pickle; record serving model
      per task in RESULTS.md
- [ ] Final BENCH-LOOP-PROGRESS.md entry: all deltas + verdicts

## Standing rules (every phase)
- [ ] verify.sh is the only reward · pin BENCH_CHAT_MODEL=coding · one variable per leg ·
      serial/quiet · frozen binaries · no mutating git · no AI attribution · kill by PID ·
      no GUI on :0 · UI work out of scope
