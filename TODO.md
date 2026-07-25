# TODO — native harness performance (see PLAN.md for acceptance details)
# STATUS 2026-07-23: all code DONE + frozen (b5/b3/b4, 172 tests green) — only
# measurement remains. Assume `coding` stable (user 2026-07-23).

## Phase 0 — preflight (assume `coding` is stable; NEVER edit the gateway config)
- [x] Probe model=coding: 3/3 non-streaming 200 + 1 streaming+tools OK + 1 functional
      tool-call probe (structured tool_calls, not prose) + 1 long-turn probe (no 504);
      record serving backend  (2026-07-23: all 4 PASS; backend=cerebras/gpt-oss-120b)
- [x] If probes fail: stop, report to user, wait — no runs against a dead alias  (n/a; passed)

## Phase 1 — baseline
- [ ] Weekly run: BENCH_CHAT_MODEL=coding, AUTOCODE_BIN=artifacts/bin/autocode-4d-merged,
      serial, FRESH run-id, NO --resume (07-22 partial N0 is 504-poisoned; don't extend)
      **BLOCKED 2026-07-23: `coding` free-tier pool quota-exhausted under sustained load
      (cerebras TPD + groq 200K TPD capped in ~1.5h). N0 killed at 22/24 (6 honest PASS,
      16 infra-0.0). Needs user decision — see BENCH-LOOP-PROGRESS.md 07-23 entry.**
- [ ] Re-run any INFRA-flagged tasks; record N0/24 + run_id in BENCH-LOOP-PROGRESS.md

## Phase 2 — measure B5
- [x] Build + freeze artifacts/bin/autocode-b5 (2026-07-21, 163 tests green)
- [ ] Weekly run vs N0 (same pin); record N1 + long-horizon partials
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
