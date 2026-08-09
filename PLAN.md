# PLAN — native harness performance on coding-benchmarks

Objective: raise the NATIVE lane's score on ~/projects/ai/harnesses/coding-benchmarks,
measuring the PRODUCT path: autocode's default model = the litellm `coding` alias
(src/config.rs:48). UI work (autocode-ide/) is out of scope.

Companion docs: HANDOFF-2026-07-21.md (background; superseded by STATUS below) ·
coding-benchmarks/bench/HARNESS-UPGRADE-PLAN.md (§1 protocol, §3 ranked backlog) ·
coding-benchmarks/bench/B3-QWEN-PARSER-AUDIT.md (implemented 07-21) ·
coding-benchmarks/bench/NATIVE-FAILURE-ANALYSIS.md (cluster taxonomy).

## STATUS 2026-07-25 — read this first
- ALL implementation is DONE (2026-07-21). Frozen: autocode-4d-merged, -b5, -b3, -b4.
  Phases 2-4 are MEASUREMENT-ONLY.
- **Phase 1 (N0 baseline) COMPLETED 2026-07-25: merged 18/24** across 4 clean-run passes
  (run_ids N0-4d-merged-coding-20260723-r2, N0-4d-fixup-20260723, N0-4d-final-20260725,
  N0-4d-last4-20260725). Every task got an honest non-infra attempt. 18 PASS, 6 FAIL.
  Hazards: cron (:13/:43) + thermal gate (82°C) cause cascading preflight exit-4 on every
  pass (6-12 consecutive tasks per cycle). Mitigation: re-run until gate window passes.
- N0 baseline = 18/24 weekly (same pin: BENCH_CHAT_MODEL=coding, serial, pass@3).
  Phase 2 (B5) starts now.
- Phase 6 opencode model policy fixed by user 2026-07-23 (see Phase 6).

## Ground rules (violations invalidated 3 runs the week of 07-20)
- Rewards ONLY from each task's verify.sh exit status. Never fabricate.
- One pinned model per A/B ladder: `BENCH_CHAT_MODEL=coding`. One variable per leg.
- Frozen binaries from coding-benchmarks/artifacts/bin/. Strictly serial runs, quiet
  box, pass@3 for capability claims.
- Never mutating git; no AI attribution; kill by PID (never pgrep/pkill -f); no GUI on :0.
- Historical 21-22/24 weekly numbers are qwen-pinned — never compare across models.

## Phase 0 — preflight only (assume `coding` is stable)
The gateway pool is handled outside this workflow (user). Do NOT edit
~/projects/ai/unified-llm-api/litellm_config.yaml.
- Before every measurement run, probe `coding` on :4000: 3/3 non-streaming 200; one
  streaming+tools probe; one FUNCTIONAL tool-call probe (must return structured
  tool_calls, not prose — the 07-21 failure mode); one long-turn probe that forces a
  reasoning-heavy completion and finishes without a 504 (the 07-22 failure mode).
  Record which backend serves it.
- If probes fail: STOP, report to the user, wait — never burn tasks against a dead
  alias (that pattern produced mass zero-reward INFRA rows twice the week of 07-20).

## Phase 1 — re-baseline (no code changes)
- Weekly subset, `BENCH_CHAT_MODEL=coding`, AUTOCODE_BIN=artifacts/bin/autocode-4d-merged
  (the PRE-B5 22/24-era loop).
- Fresh run-id, NO --resume (stale qwen-pinned jsonl rows make --resume skip all 24;
  the 07-22 partial N0 is 504-poisoned — do not extend it).
- ACCEPTANCE: a recorded N0/24 with zero INFRA rows (re-run any infra-flagged task).
  This N0 is the ladder's baseline; log run_id in BENCH-LOOP-PROGRESS.md.

## Phase 2 — measure B5 (implemented + frozen 07-21; measurement only)
- Weekly run on artifacts/bin/autocode-b5, same pin. ACCEPTANCE: N1 ≥ N0 AND
  long-horizon partials appear (>0 on ≥1 of the weekly LH tasks) or at least no
  regression; else diagnose before proceeding.

## Phase 3 — measure B3 (implemented + frozen 07-21; measurement only)
All six parser fixes from B3-QWEN-PARSER-AUDIT.md are in artifacts/bin/autocode-b3
(gateway.rs index-collision guard, concatenated-name detection/split, strict parts==k,
batched_call_split event, EVENT_CONTENT sampling, retryable unknown-tool hint).
- Weekly run → N2. ACCEPTANCE: N2 ≥ N1; garbled tool-call names = 0; record the
  batched_call_split event count.

## Phase 4 — measure B4 (implemented + frozen 07-21; measurement only)
The ACI bundle is in artifacts/bin/autocode-b4 (windowed read_file, capped grep lines,
explicit empty-output result, post-edit syntax check + post_tool_call hook firing).
- Weekly run → N3. ACCEPTANCE: N3 ≥ N2 + 2 (the plan's own bar), token/attempt drops
  recorded.

## Phase 5 — full-101 headline sweep
On the best measured config from phases 2-4 (frozen binary), `BENCH_CHAT_MODEL=coding`.
- ACCEPTANCE: per-category results in trends.sqlite + RESULTS.md (model stated);
  failure clusters re-ranked in NATIVE-FAILURE-ANALYSIS.md or a dated addendum.
  Then decide B6 (staged long-horizon) / B7 (LSP references, refactor lever) /
  B8 (sampling sweep) from that data — don't pre-commit.

## Phase 6 — loose ends
- Re-run the 4 unmeasured opencode-sdk weekly tasks (csv-sql, split-god-module,
  kvstore-v1-to-v2, rename-resignature); record in RESULTS.md.
  Model policy (user, 2026-07-23): use the OpenCode Zen free pool with failover —
  when the current model 429s or goes down, move to the next, in this order:
  Laguna S 2.1 Free → North Mini Code Free → Nemotron 3 Ultra Free →
  DeepSeek V4 Flash Free → MiMo V2.5 Free → Big Pickle.
  Resolve exact model slugs via `opencode models` at run time; record which model
  served each task in RESULTS.md.
- Keep AUTOCODE_MODEL_ROUTING off (measured −3); verify-retry stays available (+0).

## Done means
Phase 0 probes green · N0 baseline recorded · B5/B3/B4 each MEASURED with honest weekly
before/after deltas in trends.sqlite + RESULTS.md · full-101 headline recorded with model
stated · all logged in BENCH-LOOP-PROGRESS.md.
