# 07 — Kernel API Contract (what autocode builds against)

This doc makes the autocode bundle **self-contained**: it restates exactly the parts of the `auto` kernel that autocode consumes, so you don't need the full kernel package open to understand or build autocode. It is a faithful summary of the kernel specs (SPEC-00…10) and the HLD/LLD blueprint — the kernel is the authority; if they ever conflict, the kernel specs win.

## 0. The rule that governs everything
autocode is an **extension**. It composes a coding harness entirely from kernel primitives and **may not change the kernel**. If a feature seems to need a kernel change, that is a kernel *spec amendment* (a `spec-amend:` PR), never a private reach-in. CI enforces this: autocode has no dependency path into `auto-core` (only the public trait crates), and the kernel's own P1 grep test guarantees `auto-core` contains no coding concepts (`git|diff|repo|ffmpeg|lsp`).

## 1. The eleven kernel primitives autocode uses
Session · Turn loop · Context fragment · Tool · Effect · Compiler · Review object · Provider · Event · Policy · Extension. autocode contributes Tools, Context providers, Compilers, Review renderers, Prompts/skills, Providers (optional), Slash commands, Hooks — and declares Effects and recommended policy snippets. It never holds authority.

## 2. Effect model (SPEC-04) — the vocabulary autocode's tools declare
**Effect classes (10, closed):** `fs.read` · `fs.write` · `process.spawn` · `network.egress` · `artifact.write` · `session.mutate` · `config.mutate` · `provider.call` · `mcp.call` · `ui.prompt`.
**Risk tiers (ordered):** `read-only` < `workspace-write` < `external-egress` < `system-mutate` < `irreversible`.
**Every effect resolves to exactly one Band:** `DirectSafe` (execute in sandbox) · `StagedForReview{review_kind}` (becomes a review object) · `PolicyDenied{reason}` (machine-readable, folded back to the model as an observation so it can re-plan).
**EffectSpec = a tool's audited claim** (class, max_tier, scope template, requires_user_approval). The kernel **EffectBroker enforces at emission**: a tool emitting an effect outside its declared EffectSpecs raises `PolicyViolation` and it never reaches a sandbox. This is why "zero undeclared side effects" is real, not aspirational. autocode's job: declare every tool's effects truthfully in the manifest.

## 3. Policy model (SPEC-03) — how autocode's actions get gated
**Two orthogonal axes** (never conflated): `SandboxMode` ∈ {ReadOnly, WorkspaceWrite, DangerFullAccess} = what's *possible*; `ApprovalPolicy` ∈ {Never, OnRequest, Untrusted, Granular{…}} = when to *pause*. Plus an egress allowlist and writable/readable roots.
**Layering:** org > user > project > session, **tighten-only** fold, deny-overrides. Extension "recommended policy snippets" are NOT a layer — they surface at install as a diff the user must explicitly apply.
**Approvals:** per-effect ApprovalCards (N-step proposal ⇒ N cards; approving card i authorizes only effect i). Maker/checker (two distinct approvers) configurable for system-mutate/irreversible — autocode forces it for `git push`/`git commit`/`rm`.
**What this means for autocode:** under `read-only`, every mutating tool is denied-with-reason; under `workspace-write` (the default), edits/commands stage for review; under `danger-full-access`, staging collapses to direct execution — still fully traced.

## 4. Tool / Compiler / Review traits (the three autocode implements most)
- **Tool:** id, versioned+hashed descriptor (name, description, input/output JSON Schema), declared effects, `call(args, ctx)`. **`ToolCtx` is the only way a tool touches the world** — it brokers effects, emits events, resolves secret *handles*, exposes cwd. A tool has no ambient filesystem/network access; everything is brokered and sandboxed. This is what makes autocode's 51 tools safe by construction.
- **Compiler (proposer/compiler pattern):** takes a typed `Proposal` (closed grammar), validates deterministically, produces an `Artifact` whose effects are then banded. Pure + deterministic ⇒ replay tier 2. The kernel knows only the trait; **autocode owns the grammars** (`autocode.edit.v1`, `autocode.command.v1`, `autocode.repo.v1`) — the kernel never sees a hunk or a diff (P1 preserved).
- **Review object:** one lifecycle (`Proposed → Staged → Accepted|Rejected → Applied|Discarded`), many renderers. autocode contributes hunk / command-card / egress-card / repo-card renderers. Trace evidence for an approval is identical across TUI / headless / MCP — that's what makes audit client-independent.

## 5. Context pipeline (SPEC-06) — how autocode injects repo knowledge
autocode provides `ContextProvider`s that each turn return **Fragments** with declared: source, priority, budget class, **cache stability** (StablePrefix/SemiStable/Volatile), eviction (Pin/Compactable/Evictable/Ttl), provenance.
- Repo map ⇒ SemiStable, Elastic budget.
- AGENTS.md/CLAUDE.md memory ⇒ StablePrefix, **Pin** (never summarized away by the kernel's compaction contract).
- Working set ⇒ Volatile, each addition an event with a reason.
- Todo/task state ⇒ Pin.
The kernel assembles a **cache-stable prefix (append-only across turns, KV-cache-preserving) + volatile suffix**, and emits a **ContextPlan event every turn** (loaded/pinned/summarized/evicted+reasons, tokens by class, headroom, cache-hit estimate). This inspectability is a headline autocode differentiator and it comes free from the kernel.

## 6. Provider layer (SPEC — provider) — how autocode routes models
Per-role bindings: `planner` / `executor` / `judge` / `compactor` can each use a different model. autocode's architect/editor split and 4-layer deterministic-first ladder are **Router configuration**, not new code. Response chunks are recorded by default (enables replay tier 3). Model aliases (`coding`/`fast`/`thinking`/`vision`/`tools`/`big`/`local`) map onto these bindings.

## 7. Session, events, replay (SPEC-02/07/09) — what autocode gets for free
- **Event log:** append-only, hash-chained, NDJSON. Every autocode action is an event; correlation ids link ToolCall→EffectClassified→ApprovalDecision→ToolResult.
- **Session tree:** cheap branching (fork at any event), checkpoints at stable boundaries. autocode pairs kernel checkpoints with git worktree state = combined restore points.
- **config_version:** content-hash of {prompts + context policy + tool descriptors}. **autocode's one obligation flowing back to the kernel:** declare its prompts/context-policy/tool-descriptors as versioned config so config_version is real and diffable — the tax that makes future auto-evolve and regression bisection possible.
- **Replay tiers:** T1 trace (always), T2 deterministic-tool (autocode's compilers qualify), T3 provider-cached. No tier claims replay of an uncached LLM call.

## 8. MCP bridge (SPEC-08) — how autocode consumes and serves tools
MCP is **untrusted by default**: servers pinned on descriptor-set hash (hash change ⇒ tools disabled until re-approved), descriptors sanitized and treated as untrusted content, every MCP tool mapped to an effect class, every call policy-classified. autocode **consumes** external MCP servers under these rules and **serves** its own tool surface (policy-granted) so any external harness (Claude Code, Codex, OpenCode) can drive autocode with identical trace evidence.

## 9. Extension manifest (SPEC-05) — how autocode declares itself
TOML manifest: identity (name, publisher, semver), targeted kernel ABI range, contributed surfaces, and **per-tool effect/risk/scope declarations** + recommended policy snippets. The manifest is a **claim sheet the kernel policy compiler audits** — autocode declares, the kernel decides. Registry validation checks: ABI range, runtime effects ⊆ manifest declarations, effectless-tools-must-be-pure, tool-id namespacing, snippets-as-diffs-never-auto-applied.

## 10. The design principles autocode inherits (must hold)
P1 kernel stays domain-agnostic · P2 only the policy compiler decides · P3 everything is an event · P4 boundary design beats approval dialogs · P5 honest guarantees only · P6 deterministic-first as routing policy · P7 extensions carry ambition, kernel enforces trust · P8 standards (MCP/OTel) as sidecars · P9 small core, sparse specialists · P10 the harness is a tested product.
