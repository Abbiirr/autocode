# Autocode harness upgrade plan (actionable) — 2026-07-20

Objective: close the native-lane gap — autocode+qwen3.6-local **34/101** vs opencode+free-deepseek
**92/101** on the same 101-task suite. Established fact: the gap is harness quality, not model
capability (fix round 1 moved the same model 6/24 → 15/24 on the weekly subset; published
same-weights scaffold deltas run 10-20 points — arxiv 2605.23950).

This is a plan document. §0 records facts (including changes already landed in the working
tree, uncommitted — keep or discard). §1-§5 are the actionable roadmap: each item has WHAT /
WHERE / ACCEPTANCE / EFFORT / EXPECTED IMPACT / BASIS.

---

## 0. Facts (evidence, all verified this session)

- Six-lane sweep: codex 99, claude-code 98, opencode-deepseek-free 92.2 ($0), opencode-glm
  88.2, codex-spark 86.9, native 34 (after DB reconciliation below). Native wipeouts:
  feature 0/11, refactor 0/11, long-horizon 0/9.
- Failure taxonomy C1-C7 (coding-benchmarks/bench/NATIVE-FAILURE-ANALYSIS.md): C1 premature-
  done, C2 garbled tool calls, C3 hunk fragility, C6 gateway fallback — fixed in round 1.
  C4 multi-file ceiling (~29 tasks) and C5 test-authoring remain. C7 = two universal misses.
- 2026-07-20 outage: 64/65 native attempts died on gateway routing drift (model pin never
  reached the chat RPC: engine.py exported BENCH_MODEL, driver read BENCH_CHAT_MODEL; the
  unset model resolved the `coding` alias → OpenRouter 404/410 → Cerebras quota dead-end).
  This invalidated both prior A/B measurement attempts and temporarily corrupted the headline
  (32→19) because infra rows shadowed honest results in latest-state views.
- **Landed today (uncommitted, in working trees — treat as done, not as plan):**
  - Lane integrity: BENCH_CHAT_MODEL export (runner/lib/engine.py); gateway/transport turn
    deaths exit 4=INFRA (native-drive.mjs); latest-state prefers non-infra rows (report.py
    LATEST CTE); preflight model probe (native-wrapper.sh: definitive HTTP error → exit 4,
    timeout passes through for ollama cold-load). Smoke-validated: export-pagination 1.0 in
    57.7s, pinned model, no gateway errors.
  - DB reconciliation: 52 outage rows reclassified infra_flag=1 (backup:
    trends.sqlite.bak-pre-infrareclass). Honest headline: native 34/101.
  - Loop upgrades in src/ (160 tests green, 0 warnings): AUTOCODE_MAX_TOKENS env knob
    (default 2048 unchanged; lanes.toml sets 8192 for native), AUTOCODE_TEMP knob,
    Config.verify wired into the verified signal (`ls` no longer satisfies the gate), plan
    re-injection per round (2000-char cap), failed-hunk feedback with verbatim nearby lines,
    whole-file-rewrite nudge after 2 failed hunks on a file.
  - Measurement in flight: weekly subset (24 tasks) running detached against the upgraded
    binary; log /tmp/claude-1000/bench-native/weekly-upgrade-run.log; compare vs 15/24.
    Early stream: export-pagination 1.0 (pass@3, ~53s), retry-swallow 1.0 (114s vs 260s
    baseline).
- qwen3.6-local is a *thinking* model (reasoning_content in responses): reasoning tokens
  consume the output budget before tool calls — makes any max_tokens ceiling stricter than
  it looks, and makes temperature/looping behavior worth a small sweep.

## 1. The measurement protocol (the backbone — run before/after every change)

Non-negotiable discipline; every roadmap item below gates on it.

- Fixed weekly subset (24 tasks, runner/weekly-subset.toml), lane `native`, model pinned via
  bench_model (now actually enforced), serial (`--jobs 1` semantics; LH already serialized),
  quiet box, gateway route targets verified alive first (curl the exact alias; a 200 with the
  pinned model name in the response body).
- pass@3 minimum for any capability claim (single attempts proven noisy: same task 0.0→1.0
  twice in suite history). Weekly's pass3 bucket already does this for noisy-core tasks.
- Record reward × pass_rate × wall × tokens per attempt (drivebench already does).
- Ladder of legs, one variable at a time:
  A. upgraded-loop bundle (RUNNING NOW) vs 15/24 baseline
  B. A + AUTOCODE_VERIFY_RETRY=1
  C. B + AUTOCODE_MODEL_ROUTING=1 AUTOCODE_ROUTE_MODEL=<verified-alive larger alias>
  Promote a flag to default only if its leg is ≥ +2 tasks over the previous leg with no
  regressions unexplained by variance (re-run flipped tasks at pass@3 to confirm).
- Full-101 sweep only after the weekly ladder settles (it is 4× the cost of a weekly leg).

## 2. Workstream A — eval/lane integrity (mostly done; remaining items)

A1. **Propagate the preflight probe pattern to all lanes.** WHAT: the native wrapper now
    preflights its pinned model; external lanes (claude-code/codex/opencode via agentd) have
    no equivalent — an expired OAuth or exhausted tier burns full attempts (codex-spark's
    usageLimitExceeded incident). WHERE: fclawd bench-drive wrapper or drivebench lane start.
    ACCEPTANCE: a lane whose backend is definitively dead produces INFRA rows, not 0.0 scores,
    within seconds. EFFORT: S. IMPACT: protects every future number. BASIS: two outages in
    5 days, both initially scored as model failures.

A2. **Audit the two universal misses** (`ops/deterministic-tarball`, `long-horizon/csv-sql`).
    WHAT: re-run each verify.sh against its reference solution/ (calibrate already claims
    post-pass, re-confirm), then hand-inspect whether the instruction underspecifies the
    verified contract. ACCEPTANCE: a written verdict per task: "genuinely hard, keep as
    headroom marker" or "spec bug, fix and recalibrate". EFFORT: S. IMPACT: 2 tasks of
    currently-zero discrimination signal. BASIS: RESULTS.md flags them; 0/6 lanes solve them.

A3. **Backfill-vs-live precedence rule already fixed once — add a regression test.** WHAT:
    dbimport order and infra/quarantine shadowing each caused a silent headline corruption;
    encode both invariants as runner tests (a fabricated-newer row must not out-rank an honest
    older row; an infra-flagged row must not shadow a FINAL row). WHERE: runner/tests/.
    ACCEPTANCE: tests fail on the pre-fix logic, pass now. EFFORT: S. BASIS: both bugs
    happened; only prose currently prevents recurrence.

## 3. Workstream B — loop capability upgrades (ranked; B1-B2 are measurement, B3+ are new work)

B1. **Finish the A/B/C ladder (§1).** The verify-retry and ceiling-routing code is
    code-complete, reviewed, unit-tested (agent.rs:298-320, 137-245, tests/model_routing.rs)
    and has never been validly measured — two attempts destroyed by the routing drift.
    EFFORT: S (wall-clock hours, no code). IMPACT: the only lever aimed at the ~29-task C4
    bucket is currently dormant; verify-retry targets stochastic zeros (security task went
    [1.0, 0.0, 1.0] on pass@3). BASIS: NATIVE-FAILURE-ANALYSIS Fixes 3-4.

B2. **Measure the landed loop bundle** (running). If max_tokens=8192 alone moves C2
    garbled-call frequency, log it — it confirms the mid-JSON-truncation hypothesis and
    justifies B3. ACCEPTANCE: weekly ≥ 15/24 to keep the bundle; per-cluster event counts
    compared (report.error / batched-call repairs per run).

B3. **Qwen tool-call parser audit.** WHAT: capture raw model output for 5-10 failing turns
    (AUTOCODE_EVENT_CONTENT=1 exists for this); compare qwen3.6's native function-call
    emission against gateway.rs parsing; adopt the family-specific quirks (vLLM/SGLang both
    ship a dedicated qwen3-coder tool parser; Qwen Code CLI's main delta vs gemini-cli is
    exactly this). WHERE: src/gateway.rs stream accumulation + tools.rs:236-282 repair path.
    ACCEPTANCE: concatenated/garbled tool-call events → ~0 on a 10-task probe. EFFORT: M.
    IMPACT: C2 affected "every re-run where the model tried >1 read at once". BASIS:
    hn 44653806, vLLM parser precedent, our C2 cluster.

B4. **ACI polish bundle** (each item independently small; ship together, measure once):
    lint/typecheck-after-edit via the declared-but-unfired post_tool_call hook (hooks.rs:20);
    windowed read_file (N-line window + offset, not whole-file dumps); one-line-per-match
    grep output; explicit "command succeeded with no output" tool results. ACCEPTANCE:
    weekly delta ≥ +2 vs B2 leg; token/attempt drops. EFFORT: M. IMPACT: SWE-agent measured
    +10.7 points from exactly this class of interface work (arxiv 2405.15793); observation
    tokens are 70-80% of ReAct spend. BASIS: ACI paper + opencode's tool design.

B5. **Context prevention for long-horizon.** WHAT: apply the existing Assembler's eviction
    decisions to the real message array (system/task/plan/repo-map pinned; oldest tool
    observations evicted first); today ContextPlan is logging-only and msgs grow unboundedly
    (agent.rs:553,816). ACCEPTANCE: a 20-round session's request size plateaus; long-horizon
    partial-credit stages start registering (>0 on ≥3 of 9 tasks). EFFORT: M. IMPACT:
    directly targets the 0/9 category. BASIS: source inventory; prevention-over-cure for
    small windows (ADK/context-engineering literature).

B6. **Staged long-horizon execution.** WHAT: for tasks with staged verifiers, drive stage-
    by-stage: fresh context per stage + a carried summary of completed stages; re-decompose
    a stage only on failure (ADaPT pattern) rather than upfront-planning everything.
    WHERE: agent loop or a thin orchestration above it; the staged checkpoints already exist
    on the eval side. ACCEPTANCE: long-horizon reward-weighted > 1.0 total (from 0.0).
    EFFORT: M-L. BASIS: ADaPT (allenai), amazon.science decomposition results, and the fact
    that codex-spark — a weaker model than codex — still collects 0.2-0.8 partials where
    native collects zeros.

B7. **LSP find-references/definition as a tool.** WHAT: the single highest-leverage addition
    for refactor (0/11): deterministic call-site enumeration instead of model-driven grep.
    Keep total tool count ≤10 (selection accuracy collapses past ~15-20 tools). WHERE: new
    tool in tools.rs backed by a language-server subprocess (start Python-only: jedi/pyright —
    most tasks are Python). ACCEPTANCE: refactor ≥ 3/11 on full sweep. EFFORT: L. BASIS:
    opencode's refactor lever; footprint analysis says refactor = multi-file coherence, which
    reference-enumeration converts from a reasoning problem into a checklist.

B8. **Small sampling sweep.** temp {0.0, 0.15, 0.3} × 5 medium tasks × pass@3, given the
    thinking-model repetition-loop caveat. Promote only on data. EFFORT: S (knob landed).

Explicitly deprioritized (evidence against): repo-map ranking investment (aider disables
repo-maps for weak models — they try to edit the map); LLM-summarization compaction (extra
calls, loses detail — prevention first); growing the tool surface toward the documented
51-tool design (over-tooling measurably hurts weak models); emotional-appeal anti-laziness
prompts (measured worse).

## 4. Workstream C — eval generation (DriveBench M3)

Keep the proven invariants for every new task: deterministic verify.sh, pre-fail/post-pass
calibration, hidden verify assets + ≥1 unseen input, canary string, `source=original`,
staged checkpoints for anything >60 min, pass@k scoring, fabrication guards + infra
separation in the pipeline.

C1. **Failure-mined cohorts.** Mine the 837K-event tool-call corpus + per-attempt event logs
    for recurring harness-failure shapes (garbled calls, hunk mismatches, premature done,
    lost plans) and generate task families that specifically exercise them. These evals
    discriminate *harness* quality — the product goal. EFFORT: M per cohort of ~10.

C2. **Footprint-targeted generation.** Generate to explicit solution-footprint buckets
    (1-file/≤15 lines; 2-3 files; ≥5 files) — footprint predicted the native wipeouts better
    than difficulty labels. Gives category scores a capability meaning. EFFORT: folds into C1.

C3. **Mutation for volume + contamination resistance.** Rename symbols/files, reseed data,
    re-theme domains of calibrated tasks; verifier and difficulty carry over. Frozen core
    (trend comparability) + rotating mutated cohorts (overfitting resistance) — the
    SWE-bench-Live pattern. EFFORT: S per mutation batch; automate the mutator later.

C4. **Generator-agent template.** Reuse the wave-1/2 pattern: each generator self-calibrates
    (pre-fail/post-pass) before returning; an independent whole-suite sweep re-checks; orphan
    check runs after. Scaled to 101 tasks in a day; it is the template for every cohort.

## 5. Sequencing and decision gates

1. NOW: leg A (running) → read weekly result vs 15/24.
2. +hours: legs B, C (env flags only). Promote winners to defaults.
3. Then: B3 (parser audit) and B4 (ACI bundle) — measure each as its own leg.
4. Then: B5+B6 (long-horizon) as one leg; B7 (LSP) as its own leg; A2/A3/B8 anytime (small).
5. Full-101 sweep + RESULTS.md update once weekly legs plateau. Target: native ≥ 60/101
   before investing past B7; stretch: parity with opencode-glm (88) — at that point the
   remaining gap is genuinely model ceiling, measurable by swapping the pinned model.
6. C1-C4 run in parallel with any of the above (eval side, different files).

## 6. Decision log

- 2026-07-20: plan drafted from four parallel evidence sweeps (taxonomy docs, fresh attempt
  logs, source inventory, external research) + direct DB/log verification.
- 2026-07-20 (later): integrity fixes + loop-upgrade bundle landed uncommitted (see §0);
  DB reconciled (52 rows, backup kept); smoke + canary green; weekly leg A launched.
- 2026-07-20 (clarification): user directive — deliverable is the actionable plan, not
  further implementation. Document restructured accordingly; §3+ items are specs awaiting
  green-light, not work in progress.
