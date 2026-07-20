# AUTO — Master Capstone: What / How / Why + Competitive Victory Conditions
**Version 1.0 · 2026-07-05 · Status: authoritative platform-level plan**

This is the document the autocode bundle's INDEX defers to ("the platform-wide capstone and competitive metrics"). It is self-contained: a reader with zero prior context should finish it understanding **what** we are building, **how**, **why**, and — critically — **how anyone can verify, with reproducible numbers, whether we succeeded**. Detailed subsystem specs live in the kernel package and the autocode bundle (docs 00–08); this document never contradicts them and adds the platform frame, the skills/plugins contract, the out-of-box contract, the FOSS stance, and the full metrics program.

---

## 1. Executive summary (60 seconds)

**WHAT.** `auto` is a FOSS, non-commercial, zero-telemetry AI agent platform: a small, domain-agnostic, Rust-first, event-sourced **kernel** (turn loop, typed effect/policy/trust model, context assembly, provider routing, MCP bridge, hash-chained event log with honest replay) plus **extensions** that carry domain ambition. The first and flagship extension is **autocode** — a Claude-Code / Codex-class coding harness where every edit is a staged hunk, every command a reviewable card, every run sandboxed, and the whole session one replayable event stream.

**HOW.** The model never acts freely. It emits typed proposals in closed grammars; deterministic compilers validate them; the kernel classifies every resulting effect into direct-safe / staged-for-review / denied, sandboxes it, and records it. Repo knowledge enters as declared context fragments with an inspectable per-turn ContextPlan. Model routing (architect/editor split, a 4-layer deterministic-first ladder) is configuration, not architecture. Skills, plugins, hooks, slash commands, and MCP servers all plug in through one audited extension manifest.

**WHY.** Three claims, each falsifiable:
1. **No shipping harness combines** a general kernel + typed three-band trust + inspectable context + honest replay + benchmark-instrumented self-improvement. This is a by-construction win — verifiable from the code on day one.
2. **Small local models are the underserved majority.** Most FOSS users run ≤32B local models; every mainstream harness is tuned for frontier APIs and falls off a cliff locally. autocode's deterministic-first + constrained-grammar + verify-loop design is engineered to keep a 14–30B model useful. This is a measured win — verifiable at milestone AC5 via the harness-lift protocol (§10).
3. **FOSS, auditable, offline, zero-egress** — no frontier tool gives you all four, and users have documented cloud leakage even in "local" modes of competitors.

**THE BET, STATED HONESTLY.** Published Terminal-Bench data shows that at the frontier tier, model choice usually dominates scaffold choice — we will not "beat GPT-5.5-in-Codex" on raw score with the same model class and we do not claim to. The same data shows scaffold choice swings small/open models by double digits (a 17% resolution-rate gain for one model just by changing harness; a June-2026 self-harness study lifted one model from 40.5% → 61.9% purely through harness changes). Our victory condition is therefore precise: **highest harness lift and highest small-model retention in the field at the ≤32B local tier, at parity within noise at the frontier tier, with by-construction trust/audit properties nobody else has — all measured with public, re-runnable protocols.** If AC5 measurement falsifies this, we say so publicly (§10.12).

---

## 2. WHY — the gap in the field

### 2.1 The problem
Coding agents in 2026 are simultaneously **over-trusted** and **under-verifiable**:

- **Trust is ad-hoc.** Approval dialogs bolted over free-form shell access; no typed model of what an action *is* before deciding whether to allow it. One harness's "sandbox" is another's regex denylist.
- **Context is a black box.** Users cannot see why a file entered context, what got summarized away, or why the agent forgot the project conventions on turn 40.
- **Runs are unreproducible.** No hash-chained log, no replay tiers, no config-version bisection. When behavior regresses after a prompt tweak, nobody can prove which change caused it.
- **Everything is frontier-tuned.** Prompts, tool schemas, and loop structure assume a 200B+ model with strong native tool-calling. Point the same harness at a local 14B and it thrashes: hallucinated tool calls, whole-file rewrites, fabricated "tests passed."
- **"Open" tools still phone home.** Telemetry defaults, cloud-side prompt processing, account requirements — even in ostensibly local modes.

### 2.2 Competitive landscape (assessed 2026-07)

| Harness | Model | Strengths | Structural gaps auto exploits |
|---|---|---|---|
| **Codex CLI** (OpenAI) | Frontier-first, OSS client | Best-in-class sandbox/approval split, worktrees, review pane; top TB scores with GPT-5.x | Tuned for OpenAI models; no typed effect vocabulary; no inspectable context plan; no replay tiers; cloud-account gravity |
| **Claude Code** (Anthropic) | Frontier-first | AGENTS/CLAUDE.md memory, subagents, skills/plugins/hooks ecosystem, plan mode | Closed engine; Anthropic-model gravity; no event-sourced replay; context management opaque; small local models effectively unsupported |
| **OpenCode** | FOSS client | Multi-provider, TUI polish, large community post-2026 pricing shifts | Documented prompt leakage to its cloud even on local models; no staged-edit review object; no effect typing; no audit chain |
| **Goose** (Block) | FOSS | Recipes, MCP-native extensions, desktop+CLI | Free-form tool execution with approval prompts; no compiler/grammar layer; weak small-model story; no replay |
| **Forge Code** | FOSS/commercial hybrid | Rust CLI speed, multi-model | Thin trust layer; no context inspectability; no benchmark-instrumented loop |
| **Pi** (pi.dev) | FOSS, minimal | The minimal-kernel philosophy auto admires; clean extension surface | Deliberately minimal: no policy engine, no effect model, no staged review, no verification loop — a philosophy donor, not a feature competitor |
| **Aider** | FOSS | Repo map, architect/editor split, polyglot benchmark culture | No sandbox, no staged review beyond git, no event log; single-loop design |
| **Cline / OpenHands** | FOSS | IDE reach (Cline), research lineage (OpenHands) | Heavy loops that measurably underperform lighter scaffolds per TB data; token-hungry; weak local-model behavior |

**The synthesis nobody ships:** Codex's boundary discipline + Claude Code's memory/skills ergonomics + Aider's repo-map/editor split + Pi's minimal kernel + Goose's recipe portability — on an event-sourced core with typed effects, honest replay, and small-model-first engineering, with zero cloud dependency. That synthesis is auto.

### 2.3 Why now
- Local models crossed the usefulness threshold in 2025–26: Qwen3-Coder-Next (80B-A3B, ~70% SWE-bench Verified at 3B active), Qwen 3.6-27B (≈77% SWE-bench Verified claimed, TB 2.0 ≈59), Devstral Small 24B, gpt-oss-20b, Qwen2.5-Coder-14B — all runnable on a single consumer GPU via Ollama/llama.cpp.
- Benchmark infrastructure matured: Terminal-Bench 2.1 + the harbor framework accept custom agents on a public verified leaderboard — a third-party referee for our claims exists.
- Pricing/policy shifts at frontier vendors (2026) pushed a documented wave of users to local models — the exact population auto serves best.

---

## 3. WHAT — the platform

```
auto (monorepo)
├─ auto-core        # the kernel: engine, EffectBroker, PolicyEngine, Assembler,
│                   # Router, EventSink, SessionStore, SandboxAdapters, MCP bridge
├─ auto-ext, auto-tool, auto-provider, auto-context,
│  auto-policy, auto-effect, auto-events        # public trait crates (the only
│                                               # surface extensions may touch)
├─ extensions/
│  ├─ autocode      # the coding harness (this plan's flagship; bundle docs 00–08)
│  ├─ autoclip      # video/media harness (later; proves domain generality)
│  └─ autoide       # desktop IDE surface (later)
├─ auto-rig         # scenario/benchmark runner (harness-tester lineage);
│                   # owns the harbor adapter, suites, and the metrics in §10
└─ auto-evolve      # self-improvement loop: consumes traces + rig scores to
                    # propose prompt/context-policy/tool-descriptor changes,
                    # gated by config_version bisection and rig regression suites
```

**Kernel** (built first, milestones M0–M4): domain-agnostic by CI-enforced invariant — a grep test guarantees `auto-core` never contains coding concepts. Eleven primitives: Session, Turn loop, Context fragment, Tool, Effect, Compiler, Review object, Provider, Event, Policy, Extension.

**autocode** (milestones AC0–AC5): contributes the proven 51-tool surface (files/search/LSP/lint/run/git/session), three closed grammars (`autocode.edit.v1`, `autocode.command.v1`, `autocode.repo.v1`) with deterministic compilers, context providers (repo map, AGENTS.md memory, working set, todo), review renderers, coding prompts/skills, slash commands, hooks — through the manifest, changing the kernel not at all.

**auto-rig**: the measurement organ. Runs local suites + the harbor adapter for Terminal-Bench 2.1 and SWE-bench Verified subsets. Every metric in §10 is a rig suite; every rig suite is a CI job or a documented one-command run.

**auto-evolve**: the compounding loop. Because prompts, context policy, and tool descriptors hash into `config_version`, and every session is a replayable event stream, harness changes become bisectable experiments scored by auto-rig. This is how autocode keeps improving after v1 — including per-model tuning profiles ("tune the harness to *your* local model"), which no competitor offers as a reproducible pipeline.

**Non-goals (platform v1):** desktop IDE (autoide later), GPU media editing (autoclip later), vector-DB RAG by default, macOS/Windows (Linux first), multi-agent orchestration beyond sparse subagents, any hosted/cloud service, any telemetry.

---

## 4. HOW — the architecture in one page

1. **Proposer/compiler pattern.** The model proposes; it never acts. Proposals arrive in closed, versioned grammars. Deterministic compilers validate (read-before-edit, anchor uniqueness, binary allowlists, cwd scoping) and produce artifacts. Rejections are explainable and fold back as observations so the model re-plans.
2. **Typed effects, three bands.** Ten closed effect classes × five risk tiers. Every effect resolves to exactly one band: `DirectSafe` (sandboxed execution), `StagedForReview` (becomes a hunk/card the human accepts), or `PolicyDenied` (machine-readable reason). Tools declare effects in an audited manifest; the EffectBroker refuses undeclared effects at emission — "zero undeclared side effects" is enforced, not aspirational.
3. **Two policy axes, never conflated.** SandboxMode (what is *possible*: ReadOnly / WorkspaceWrite / DangerFullAccess) × ApprovalPolicy (when to *pause*). Org > user > project > session layering, tighten-only. Maker/checker (two distinct approvers) forced for `git push`/`git commit`/`rm`.
4. **Inspectable context.** Providers emit fragments with declared priority, budget class, cache stability (StablePrefix/SemiStable/Volatile), and eviction policy. Pinned fragments (AGENTS.md, todo state) survive compaction by contract. Every turn emits a ContextPlan event: what loaded, what evicted, why, token budget by class, cache-hit estimate. KV-cache-stable prefix assembly is a kernel guarantee, which is also a large cost/latency win for local inference.
5. **Everything is an event.** Append-only, hash-chained NDJSON log. Correlation ids link ToolCall → EffectClassified → ApprovalDecision → ToolResult. Replay tiers: T1 full trace (always), T2 deterministic tools/compilers, T3 provider-cached responses. No tier ever claims to replay an uncached LLM call — honest guarantees only.
6. **Deterministic-first routing (the 4-layer ladder).** L1 tree-sitter/LSP (0 tokens, <50ms) → L2 retrieval (repo map + local TF-IDF search, 0 tokens) → L3 constrained small model emitting grammar-bound proposals → L4 full reasoning. Always try the cheapest layer; every escalation decision lands in the ContextPlan event.
7. **Plan-Execute-Verify.** After edits apply, typecheck/lint/tests auto-run per verification profile; failures parse into structured diagnostics and fold back. Correctness authority is the deterministic layer, never model self-assessment. A "tests passed" claim without a matching `process.spawn` effect + ToolResult event is flagged as fabrication.

---

## 5. The seven pillars (and why they're hard to copy)

| # | Pillar | Why competitors can't cheaply match it |
|---|---|---|
| P-A | **Typed effect/trust spine** | Retrofit requires re-typing every tool in an existing surface and breaking free-form shell habits users already rely on; auto has it from commit one |
| P-B | **Inspectable context (ContextPlan)** | Competitors' context logic is entangled with prompt code; exposing it would reveal how ad-hoc it is. Ours is a first-class event because assembly is a kernel primitive |
| P-C | **Honest replay + config_version bisection** | Requires event-sourcing from the start; bolting a log onto an imperative loop yields T1-at-best with gaps |
| P-D | **Small-model-first engineering** (§6) | Frontier vendors are structurally disincentivized (their business is API tokens); FOSS peers lack the grammar/compiler layer that makes small models viable |
| P-E | **Kernel/extension separation with a CI-enforced boundary** | Gives autoclip/autoide/third-party domains the same trust spine free; competitors' "extensions" are plugins inside a coding-shaped core |
| P-F | **Benchmark-instrumented self-improvement (auto-rig + auto-evolve)** | Needs config hashing + replay + a rig as prerequisites — i.e., pillars C and the kernel. The June-2026 self-harness literature validates the payoff (double-digit lifts from harness changes alone) |
| P-G | **Zero-egress, zero-telemetry, fully offline operation** | Verifiable by network audit; several competitors cannot make this claim even in local modes |

---
## 6. Small-local-model-first: the sharpest wedge

**The design thesis:** small models fail in agent harnesses for mechanical, addressable reasons — not because 14–30B models "can't code." Each failure mode gets a structural countermeasure, not a prompt band-aid:

| Small-model failure mode | auto countermeasure |
|---|---|
| Malformed / hallucinated tool calls | Closed grammars + grammar-constrained decoding (GBNF/llama.cpp, structured output where the runtime supports it); a proposal that doesn't parse never becomes an action |
| Whole-file rewrites destroying untouched code | `edit-cr` anchored hunks with read-before-edit + uniqueness; the compiler rejects sloppy edits with an explainable reason the model can act on |
| Context overflow / forgetting conventions | KV-cache-stable prefix + pinned AGENTS.md/todo fragments + budget-classed repo map; small context windows are a first-class design constraint |
| Burning tokens on things that don't need a model | L1/L2 deterministic layers answer symbol/reference/diagnostic queries at 0 tokens; small models see *evidence*, not raw files |
| Fabricated success ("tests pass") | PEV loop: only a real `process.spawn` + ToolResult counts; fabrication is detected, logged, and folded back |
| Weak planning | Architect/editor split: route planning to the strongest available model (or the human, via plan mode) and let the small model do what it's good at — local, constrained edits |
| One-size prompts tuned on frontier models | Per-model tuning profiles: prompts/tool descriptors/verification profiles are config, hashed into config_version, tunable per model by auto-evolve against rig scores |

**Reference model matrix (v0 support targets, all via Ollama / llama.cpp / LM Studio / any OpenAI-compatible endpoint):**

| Tier | Reference models (2026-07) | Hardware | Support bar |
|---|---|---|---|
| Floor | Qwen2.5-Coder-7B, Qwen3-8B | 8 GB VRAM / CPU | Completes AC1-class read/explain tasks; graceful degradation, never destructive |
| **Primary target** | Qwen2.5-Coder-14B, DeepSeek-R1-14B-distill, gpt-oss-20b | 12–16 GB | **The CLAUDE.md working agreement: every feature is tested here. If it only works on a frontier model, it's not done** |
| Sweet spot | Devstral Small 24B, Qwen 3.6-27B, Qwen3-Coder-30B-A3B | 24 GB / 32 GB Mac | Full AC3-class feature-branch workflows solo |
| Open flagship | Qwen3-Coder-Next (80B-A3B), GLM-5.x, Kimi K2.x (API or big local) | server / API | Competitive with frontier harness runs |
| Frontier API | Claude / GPT / Gemini current | API | Parity-within-noise goal, not the wedge |

**Why this wedge is winnable (evidence):** the Terminal-Bench 2.x program measured a 17% resolution-rate swing for the same model across scaffolds, and the June-2026 Self-Harness work lifted pass rates 40.5→61.9, 23.8→38.1, 42.9→57.1 on three models via harness changes alone. Scaffold quality matters most exactly where models are weakest — and that's the tier every mainstream harness ignores.

---

## 7. Skills & plugins: the compatibility contract

Requirement (user-stated, promoted to platform FR): **auto must support "all skills and plugins"** — meaning the ecosystems people already have, not just an in-house format. Concretely:

### 7.1 Native extensibility surfaces (kernel SPEC-05, all manifest-declared, all effect-classified)
| Surface | What it is |
|---|---|
| **Extensions** | Full trait packages (tools, compilers, providers, context providers, renderers) — autocode itself is one |
| **Skills** | Prompt packs + optional scripted steps + optional resources, loadable per-project or globally; the unification of lowrescoder's recipes/SOPs/strategy-overlays |
| **Hooks** | Pre/post tool-call + lifecycle, declared in manifest, effect-classified like everything else |
| **Slash commands** | Contributed via the SlashCommand extension point |
| **MCP (consume)** | Any MCP server, pinned on descriptor-set hash, descriptors sanitized as untrusted, every tool mapped to an effect class |
| **MCP (serve)** | auto's whole tool surface exposed as an MCP server — any *other* harness can drive auto with identical trace evidence |

### 7.2 Ecosystem compatibility adapters (FR-PLAT-SKILLS, v0.x)
| External format | Compatibility level | Mechanism |
|---|---|---|
| **AGENTS.md / CLAUDE.md** | Full, v0 | Read natively as pinned memory fragments (already FR-AC-4); never rewritten except via staged hunk |
| **Anthropic-style skills** (`SKILL.md` folders: frontmatter description + body + scripts/resources) | Full, v0.x | Adapter maps SKILL.md → auto skill: frontmatter → trigger metadata, body → prompt pack, bundled scripts → `command-plan` proposals that stage like any other command (a skill can *never* bypass policy — an honesty upgrade over ecosystems where skill scripts run ambient) |
| **Claude Code plugins** (slash commands, subagent defs, hooks, MCP bundles) | High, v0.x | Each plugin component maps to the corresponding native surface; incompatible components are listed at install, never silently dropped |
| **Goose recipes** | High, v0.x | Recipe YAML → auto skill with parameterized steps |
| **MCP servers** (the de-facto plugin standard) | Full, v0 | Native (§7.1) |
| **Aider conventions** (`.aider.conf`, repo-map expectations) | Import assist, v1 | One-shot config migrator |

**The differentiating rule:** imported skills and plugins get *more* safety than in their home ecosystem, not less — every script a skill wants to run is an effect, banded and staged like everything else, and skill installs surface their recommended policy as a diff the user must explicitly apply. "Supports all skills" without "inherits all their ambient authority."

### 7.3 Verification
- VC-PLAT-SK-1: a representative public SKILL.md (e.g., a document-generation skill) executes end-to-end with every script run appearing as a banded, traced effect.
- VC-PLAT-SK-2: a Goose recipe and a Claude Code plugin each import with a component-level compatibility report; nothing silently dropped.
- VC-PLAT-SK-3: a malicious skill (script attempting undeclared egress) is blocked by the EffectBroker and the block is visible in the trace.

---

## 8. Out-of-the-box contract ("pretty good with any model, day one")

`auto` must be excellent before any tuning. FR-PLAT-OOBE, all v0/v0.x, all testable:

1. **One-command install** (single static Rust binary + `curl | sh` and distro packages). No Node, no Python runtime required for the core. Install → first completed task in under 5 minutes on a clean Linux box (measured, §10.8).
2. **Zero-config model discovery.** On first run, probe localhost for Ollama / llama.cpp-server / LM Studio endpoints and standard env keys (OpenAI-compatible, Anthropic, Gemini, OpenRouter). Present what was found; one keystroke to pick.
3. **Model capability probe.** A 30-second automated probe classifies the selected model: native tool-calling quality, structured-output/grammar support, usable context length, instruction-following on the edit grammar. The probe selects the correct **prompt/grammar mode** automatically (native tool calls vs. constrained-decoding vs. XML-ish fallback) and the right default ladder configuration. No user should ever hand-tune JSON-mode flags to get a working agent.
4. **Sane default policy.** `workspace-write` sandbox + staged edits + auto-approved known test runners. Safe enough to trust, useful enough to not annoy. `read-only` and `danger-full-access` one flag away.
5. **Batteries included, nothing required.** tree-sitter grammars bundled; LSP servers auto-detected if present, regex fallback if not; git optional but enriching. Every degradation is graceful and stated.
6. **Works offline completely.** Airplane-mode test: with a local model, a full edit-test-commit workflow completes with zero packets leaving the machine (verified by network-namespace test in CI).
7. **Ships with a starter skill set** (curated, auditable): docs/readme writer, test-writer, refactor assistant, commit-message/PR skill — demonstrating the skills surface out of the box.

---

## 9. FOSS & non-commercial stance

- **License: Apache-2.0** (code), CC-BY-4.0 (docs), for every crate, extension, suite, and benchmark adapter. One deliberate clarification: *"FOSS" and "non-commercial license" are mutually exclusive* — OSI-approved licenses cannot forbid commercial use, and a PolyForm-Noncommercial-style license would make auto source-available, not FOSS, and would kill distro packaging and contributions. The correct reading of our stance, and the one this plan adopts: **the license is genuinely FOSS; the *project* is non-commercial** — no paid tiers, no hosted service, no telemetry, no ads, no CLA that enables relicensing, no open-core bait. If governance ever needs hardening against SaaS capture, the documented fallback is AGPL-3.0 for the kernel — a decision gate at v1.0, not before.
- **Zero telemetry, zero egress by default.** No analytics, no crash reporting without explicit opt-in per incident, no update phone-home (signed releases, user-initiated update checks). Verified continuously by the airplane-mode CI test (§8.6) — this is a *metric*, not a promise.
- **Reproducible builds** target from v0.x (pinned toolchain, vendored lockfiles, published checksums).
- **Open measurement.** Every number we publish ships with the harbor/rig config, seeds, model+quantization pins, and raw transcripts needed for a third party to reproduce it (§10.11). Claims that can't be re-run don't get published.
- **Governance:** public roadmap, ADRs in-repo, spec-amendment process (`spec-amend:` PRs) for kernel changes, DCO sign-off, semver on the extension ABI.

---
## 10. VERIFIABLE METRICS — the victory conditions

This section is the referee. Every claim of "better" below is (a) numeric, (b) reproducible by a third party from published configs, and (c) tied to a milestone gate. Metrics divide into **by-construction** (provable from the repo the day the feature lands) and **by-measurement** (earned on benchmarks at AC5+).

### 10.1 Principles
1. **Falsifiable or it doesn't count.** "Better DX" is not a metric; "install-to-first-solved-task p50 < 5 min on the published VM image" is.
2. **Same model, different harness.** Cross-harness capability comparisons are only valid at matched model + matched benchmark + matched k. We never compare our-model-A-in-auto vs their-model-B-in-X.
3. **Third-party referees preferred.** Terminal-Bench 2.1's verified leaderboard (harbor, `-k 5`) is the primary external referee; our AC5 harbor adapter exists precisely to submit there.
4. **Publish losses too.** The full result matrix ships, including cells where a competitor wins.

### 10.2 Benchmark suite (auto-rig suites; all runnable with one documented command)
| Suite | Source | Role |
|---|---|---|
| **TB-2.1-full** | Terminal-Bench 2.1 via harbor, k=5 | Primary external capability referee (terminal/agentic breadth) |
| **SWE-V-100** | Fixed, published 100-task stratified subset of SWE-bench Verified, run locally in containers | Repo-level bug-fixing capability; cheap enough to run per-model per-harness |
| **Aider-polyglot** | Aider's polyglot editing benchmark | Edit-format reliability across languages; the field's standard for editing skill |
| **RIG-EDIT** (ours) | 200 property-based editing scenarios (anchored edits, multi-file, stale-workspace, adversarial anchors) | Edit-pipeline correctness + small-model edit reliability, beyond what public suites cover |
| **RIG-HOLDOUT** (ours) | Private rotating task set, never used in tuning | Anti-overfitting control (§10.11) |

### 10.3 Headline metric: the Harness-Lift Protocol (HLP)
For each model *m* in a fixed panel and each harness *h* in a fixed panel, measure pass@1 (mean of k=5) on TB-2.1 and SWE-V-100.

- **Model panel:** {Qwen2.5-Coder-14B-Q4, gpt-oss-20b, Devstral-Small-24B, Qwen3-Coder-30B-A3B, Qwen 3.6-27B} (local tier, pinned quantizations) + {one open flagship via API, one frontier via API} (context tier).
- **Harness panel:** auto/autocode, Codex CLI, Claude Code (where the model is connectable), OpenCode, Goose, Forge Code, Pi, Aider, OpenHands, + **Mini-SWE-Agent / Terminus-2 as the minimal neutral baseline**.
- **HLP-1 (lift over baseline):** `score(m, autocode) − score(m, minimal-baseline)` — the value the harness itself adds.
- **HLP-2 (head-to-head):** `score(m, autocode) − max over competitors score(m, h)` at matched model.

**Victory conditions:**
- **V-CAP-1 (the flagship claim):** at every local-tier model, autocode's TB-2.1 pass@1 ≥ every competitor's by **≥5 points absolute with non-overlapping 95% CIs**, and HLP-1 lift ≥ +10 points on at least three of five local models.
- **V-CAP-2:** at the frontier tier, autocode within the 95% CI of the best competitor (parity; we don't claim wins where scaffold effects are known to be marginal).
- **V-CAP-3:** at least one verified public TB-2.1 leaderboard entry using autocode + an open-weight model, placing it as the top harness at its model size class.

### 10.4 Small-Model Retention Index (SMRI)
`SMRI(h) = score(best local ≤32B, h) / score(frontier reference model, h)` per harness, same benchmark.
- **V-CAP-4:** autocode has the **highest SMRI in the harness panel** on both TB-2.1 and SWE-V-100. This is the single number that captures "doesn't fall off a cliff locally."

### 10.5 Efficiency metrics (per solved task, from the event log — free instrumentation)
| Metric | Victory condition |
|---|---|
| **Tokens per solved task** (total in+out) | ≤ 0.6× the median competitor at matched model/benchmark (V-EFF-1) |
| **Cost per solved task** (API tier) / **wall-clock per solved task** (local tier) | Best or ≤1.1× best in panel (V-EFF-2) |
| **L1/L2 resolution share** — % of information-seeking turns answered at 0 model tokens | ≥40% on SWE-V-100 traces (V-EFF-3, unique to auto: nobody else can even measure this) |
| **KV-cache prefix hit rate** (from ContextPlan events) | ≥85% mean across turns in long sessions (V-EFF-4) |
| **Edit-apply first-try success** — proposals that compile+apply without retry | ≥90% frontier, ≥75% at 14B (V-EFF-5); competitors' whole-file rewrite failures make this a differentiating number |

### 10.6 Trust & honesty invariants (by-construction; CI-verified continuously, not benchmarked)
| Metric | Bar |
|---|---|
| **Undeclared effects escaped to a sandbox** | 0, ever (kernel VC-EF-2; fuzzed) |
| **Writes executed under read-only profile across a full TB run** | 0 (VC-AC-6 at benchmark scale) |
| **Fabrication detection** — injected "tests passed" claims without matching process.spawn | 100% flagged (VC-AC-8; adversarial suite) |
| **Wrong-site edits under ambiguous anchors** (RIG-EDIT adversarial set) | 0 applied (VC-AC-4) |
| **Stale-hunk application after workspace drift** | 0 (VC-AC-5) |
| **Maker/checker bypass on push/commit/rm** | 0 (VC-AC-7) |
| **Network egress in airplane-mode CI (local model, full workflow)** | 0 packets (V-TRUST-EGRESS) — the metric no "local mode" competitor currently passes cleanly |
| **Skill/plugin sandbox escape** (malicious-skill suite) | 0 (VC-PLAT-SK-3) |

**Publish these as a standing scoreboard vs. competitors' documented behavior** — free-form shell execution, ambient skill scripts, telemetry defaults — reproduced with published test scripts, stated neutrally.

### 10.7 Reproducibility metrics
| Metric | Bar |
|---|---|
| T1 replay success on arbitrary session logs | 100% |
| T2 replay coverage (share of tool/compiler steps deterministically re-executable) | ≥95% of non-provider steps |
| config_version bisection demo | A seeded prompt regression is localized to the exact config change in ≤ log₂(n) rig runs (documented walkthrough) |
| Third-party reproduction | ≥1 external party reproduces a published headline number within CI bounds before we advertise it (V-REPRO-EXT) |

### 10.8 UX / out-of-box metrics
| Metric | Bar |
|---|---|
| Install → first solved task (clean Linux VM, local model preinstalled) | p50 < 5 min, p90 < 10 min |
| Cold start to interactive prompt | < 300 ms (single static binary) |
| L1 tool answer latency | < 50 ms p95 |
| Model probe → correct mode selection | ≥95% correct across the model panel without user flags |
| Time-to-first-visible-action after user message | < 1 s with a warm local model |

### 10.9 Interop metrics
- **MCP parity (VC-AC-14):** an external harness driving autocode over MCP yields byte-identical banding + trace evidence to a native call. Demo: Claude Code drives autocode as an MCP server through a full staged-edit flow.
- **Skills compatibility rate:** ≥90% of a published corpus of 50 real-world SKILL.md skills + 20 Goose recipes import and execute (with policy staging) without modification.

### 10.10 Per-competitor definition of "better"
| vs | "Better" means, concretely |
|---|---|
| **Codex CLI** | V-CAP-1 at local tier (Codex is frontier-locked in practice); parity-within-CI at frontier (V-CAP-2); plus effects/replay/ContextPlan capabilities it lacks (demonstrated, not asserted) |
| **Claude Code** | V-CAP-1 at local tier; skills/plugins corpus runs on auto with staged safety (§7); open engine + MCP-parity so Claude Code itself can drive auto; SMRI win by default (it has no local story) |
| **OpenCode** | Beat on every local-tier cell (its home turf) + pass V-TRUST-EGRESS where it documentedly does not + staged-edit safety it lacks |
| **Goose** | Beat on local-tier capability + import its recipes (§7.2) + typed-effect trust it lacks |
| **Forge Code** | Beat on local-tier capability + efficiency panel (V-EFF-1/2) + trust scoreboard |
| **Pi** | Not a capability rival — the honest comparison is philosophical: match its minimalism at the kernel (auto-core LOC budget ≤ 2× Pi's core, tracked) while adding the trust/replay spine it deliberately omits |
| **Aider** | Beat on Aider-polyglot at matched local models (its home benchmark) + everything it lacks structurally (sandbox, staging, events) |
| **Cline / OpenHands** | Beat on TB-2.1 HLP at every panel model (published TB data already shows lighter scaffolds beating OpenHands; we must exceed the light scaffolds too, per V-CAP-1) |

### 10.11 Measurement protocol & anti-gaming rules
- Pinned everything: model version + quantization + runtime version + temperature + seeds + harness commit + task-set hash. All in a published `rig.lock`.
- k=5 per task; report mean pass@1 ± bootstrap 95% CI; leaderboard submissions follow harbor's official commands unmodified (no timeout/resource edits).
- **No benchmark-conditional behavior:** prompts and policies hash into config_version; the benchmark run's config_version must equal the shipping default's. CI diff-checks this.
- **Holdout discipline:** auto-evolve tunes only against RIG-* training suites; RIG-HOLDOUT and TB-2.1 are evaluation-only. A tuning run that improves training suites but regresses holdout is rejected automatically.
- Competitor harnesses run at their documented best-practice defaults, latest stable release, same containers, same model endpoints; configs published so anyone can contest fairness.

### 10.12 Falsification statement
If, 90 days after AC5, autocode does not satisfy V-CAP-1 (local-tier superiority with CIs) and V-CAP-4 (top SMRI), the thesis "harness design can make small local models genuinely competitive" is falsified for this design. We publish the full matrix and the analysis regardless of outcome, and the roadmap pivots on evidence (most likely: deeper constrained-decoding integration or per-model auto-evolve profiles) rather than narrative.

---

## 11. Honest assessment & risk register

**Will this be better than Codex, Forge, OpenCode, Goose, Pi et al.?** Split the claim:

- **Better by construction — yes, from the day each feature lands.** No competitor ships the combination of typed effects with broker-enforced declarations, three-band staging, inspectable per-turn context plans, hash-chained honest replay, config-version bisection, and zero-egress verification. These are checkable from the repo and CI, not debatable.
- **Better by measurement — winnable, at the tier we chose, and only there.** Published TB data cuts both ways: scaffold choice is often secondary to model choice at the frontier (so "beat Codex+GPT-5.5 on raw score" is the wrong fight and this plan doesn't pick it), but scaffold effects are double-digit for weaker/open models (so the local tier is genuinely up for grabs, and currently poorly contested). The plan's bet is concentrated exactly where the evidence says harness engineering pays.

| # | Risk | Likelihood | Mitigation |
|---|---|---|---|
| R1 | **Kernel-first sequencing burns months before any user-visible harness exists**; field moves meanwhile | High | Kernel M-milestones are small and gated; AC1 (read/explain agent) is demo-able early; competitive metrics re-baselined at AC5, not frozen today |
| R2 | **Constrained grammars underperform native tool-calling on models with strong tool training** | Medium | The capability probe (§8.3) picks per-model mode: native tool calls where they're strong, constrained decoding where they're not — the grammar is the floor, not a cage |
| R3 | **Local-model landscape shifts** (e.g., a 7B that makes harness help moot, or tool-calling gets universally good) | Medium | SMRI and HLP are relative metrics — they survive model churn; panel refreshes each release with pinned lockfiles |
| R4 | **Benchmark overfitting accusations** | Medium | §10.11 holdout discipline + config-version equality check + third-party reproduction gate (V-REPRO-EXT) |
| R5 | **Staging friction annoys power users** vs free-form competitors | Medium | DangerFullAccess collapses staging while keeping the trace; auto-approve lists for known runners; the default must feel fast (V-EFF metrics include latency) |
| R6 | **Solo/small-team scope** — kernel + harness + rig is a lot | High | Milestone gates are strictly sequential with red-gate stop rule; autoclip/autoide explicitly deferred; the build-agent workflow (CLAUDE.md + bundle docs) is designed for agent-accelerated development, dogfooding the thesis |
| R7 | **"Model > scaffold" holds even at small tier better than expected** | Low-Med | Then §10.12 fires: we publish the falsification and redirect effort to auto-evolve per-model tuning, where lift is still documented |
| R8 | **Skills-compat treadmill** (external formats evolve) | Medium | Adapters are versioned extensions, not kernel code; compatibility rate is a tracked metric, not a promise of totality |

---

## 12. Roadmap (strictly sequential, red-gate rule: never start a milestone with the prior gate failing)

| Phase | Milestones | Exit evidence |
|---|---|---|
| **Kernel** | M0 skeleton → M1 events/sessions → M2 effects/policy/sandbox → M3 context/providers/router → M4 MCP + conformance | All kernel VCs green; headless `auto --json` + MCP-server mode; P1 grep test permanent |
| **autocode core** | AC0 extension skeleton → AC1 read/search (first demo: "explain this codebase" on a 14B, all direct-safe) → AC2 edit pipeline + PEV → AC3 command/git/sessions | VC-AC-1…13; the AC2 exit task ("fix the failing auth test") on a 14B local model is the internal go/no-go for the small-model thesis — measured early, not at the end |
| **autocode full** | AC4 roles/subagents/TUI → AC5 interop + harbor adapter | VC-AC-14/15; first TB-2.1 lift number exists |
| **Measurement** | B1 full HLP matrix + SMRI (§10.3–10.4) → B2 third-party reproduction + public leaderboard submission → B3 publish scoreboard site + falsification review | V-CAP-*, V-EFF-*, V-REPRO-EXT adjudicated; §10.12 decision |
| **Compounding** | E1 auto-evolve on autocode traces (per-model profiles) → E2 skills-compat adapters GA → E3 autoclip (proves domain generality) | Rig-scored, holdout-gated improvement loop live |

Platform FRs added by this capstone (tracked like FR-AC): **FR-PLAT-SKILLS** (§7.2, v0.x), **FR-PLAT-OOBE-1…7** (§8, v0/v0.x), **FR-PLAT-GOV** (§9), **FR-PLAT-METRICS** (§10, lands with auto-rig/B1).

---

## 13. Summary scorecard — what "we built something better" will look like

1. **A public, verified TB-2.1 leaderboard entry**: autocode + open-weight model, top harness in its size class (V-CAP-3).
2. **A published matrix**: five local models × ten harnesses × two benchmarks, autocode winning every local column by ≥5 points with CIs (V-CAP-1), holding the best SMRI (V-CAP-4), at ≤0.6× tokens per solved task (V-EFF-1).
3. **A standing trust scoreboard**: zero undeclared effects / zero read-only writes / 100% fabrication detection / zero airplane-mode packets — continuously green in public CI, with competitor comparisons anyone can re-run (§10.6).
4. **A reproduction**: at least one third party independently confirming the headline numbers from `rig.lock` before we advertise them (V-REPRO-EXT).
5. **A living harness**: auto-evolve demonstrably improving autocode release-over-release on holdout suites — the property that makes every other number compound.

Anything less than 1–4 and we haven't proven "better"; we've asserted it. This plan is written so we never have to assert it.

---

## Appendix A — Relationship to the existing doc packages
- **Kernel package (SPEC-00…10, HLD/LLD):** authority for kernel internals; this capstone consumes it via the contract restated in autocode bundle doc 07.
- **autocode bundle (INDEX + 00–08 + CLAUDE.md):** authority for the coding harness build (FR-AC, VC-AC, AC0–AC5). This capstone adds no autocode-internal requirements except FR-PLAT-* above, which land in autocode/auto-rig without kernel changes.
- **Self-improvement plan:** authority for auto-evolve; §10.11 holdout discipline and config_version equality are the interface obligations this capstone imposes on it.

## Appendix B — Glossary (for the fresh reader)
**Effect** — a typed claim about what an action touches (fs.write, process.spawn, network.egress…), classified before execution. **Band** — the verdict: direct-safe / staged / denied. **Hunk** — a staged, anchored file change awaiting accept/reject. **Card** — a staged command/egress/repo operation awaiting approval. **ContextPlan** — the per-turn event listing exactly what entered/left the model's context and why. **config_version** — the content hash of prompts + context policy + tool descriptors; the key that makes harness changes bisectable experiments. **HLP / SMRI** — harness-lift protocol / small-model retention index (§10.3–10.4). **harbor** — the official Terminal-Bench 2.x runner accepting custom agents. **PEV** — plan-execute-verify: deterministic checks, not model self-assessment, decide correctness.
