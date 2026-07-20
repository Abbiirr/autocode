# Per-model metadata: kernel spec-amend vs. autocode-side catalog

**Recommendation up front:** this does **not** need a kernel spec-amend. Build it as an
autocode/`serve`-side addition to `IDE/PROTOCOL.md`. The rest of this doc is the analysis that
justifies picking the smaller path over the more obvious-looking kernel amendment.

## 1. The gap, precisely

`design/UI-SPEC-V3.md` §9.2 wants a context-window-usage ring (Cursor "◔ 12%", Codex's context
ring) — needs a per-model **context-window size** to turn token counts into a percentage.
`temp-research/system-capabilities.md` gap 4 confirms by full-text search: `model.list` returns
`{models: [string…]}` — bare strings — and `agent.profiles`' `model:{flag, default, options[]}`
carries only an `id` per option. Neither `07-KERNEL-API-CONTRACT.md` §6 (Provider layer) nor
`IDE/PROTOCOL.md` names a context-window/max-output/pricing field anywhere. V3 §9.2 already ships
the honest fallback (cost meter now, real data; omit the % ring until metadata exists) — this
doc is about closing that gap properly, not about whether to fake it meanwhile (never).

## 2. Why a kernel amendment looks tempting — and why it's the wrong size

The kernel already owns "Provider layer (SPEC — provider)": per-role bindings
(planner/executor/judge/compactor), model aliases (`coding`/`fast`/`thinking`/`vision`/`tools`/
`big`/`local`), response-chunk recording. It's natural to reach for "add fields to that same
layer." But the contract doc is explicit about what that layer is *for*: **routing**, not a
model capability registry. §6's own text: "Model aliases map onto these bindings" — aliases are
config that says which model plays which role, not a data source about what a model can do.

Three reasons this particular metadata should not migrate into the kernel:

- **Scale mismatch with P9 (small core, sparse specialists).** Models are gateway pass-through
  ids — the fleet a LiteLLM-style gateway can route to is open-ended (hundreds of ids, changing
  weekly). Making the kernel the source of truth for context-window/pricing per id means the
  kernel now owns fetching, caching, and versioning a third-party catalog it has no other reason
  to touch. That is exactly the kind of scope creep P1/P9 exist to block.
- **The data already has an authoritative owner, and it isn't autocode either.** The gateway
  (LiteLLM or equivalent) is already the thing autocode calls for every `provider.call` effect,
  and it already returns real, exact per-call cost (`usage_cost.cost_micros`) — better data than
  any static price table, because it's measured, not looked up. Most LiteLLM-compatible gateways
  also expose a `/model/info`-style endpoint carrying `max_tokens`/`max_input_tokens`/
  `input_cost_per_token` etc. per model id. The kernel has no reason to sit between autocode and
  that endpoint — it isn't a `provider.call` (no prompt, no completion, no cost) and isn't an
  effect that needs banding (read-only metadata lookup, `fs.read`-shaped in spirit, not
  `network.egress` against the user's workspace).
- **`model.list`'s bare-string design is itself a signal.** The kernel deliberately keeps models
  opaque ids at its boundary — it is not in the business of describing them. Growing that surface
  to carry capability metadata would be the kernel quietly acquiring domain opinions about
  models, the same category of mission creep P1 forbids for "what a repo is."

## 3. The smaller path: autocode-side catalog + gateway probe

Add to `IDE/PROTOCOL.md` (autocode's own client↔server surface, not a kernel RPC):

```
model.catalog | {} | { models: [ { id, context_window?, max_output_tokens?, pricing? } ] }
```

Sourcing, in priority order, all **within `serve`** (no kernel change):
1. **Gateway probe.** If the configured gateway exposes a model-info endpoint, `serve` queries
   it once at startup and caches it in-process (same 60s-memoize pattern already used for
   `agent.health`'s upstream `profiles.health` proxy — reuse, don't invent).
2. **Bundled static fallback.** A small `autocode`-maintained JSON table
   (`model-catalog.json`, id → context_window/max_output) for well-known ids, for gateways that
   don't expose an info endpoint. Ship it as autocode config, versioned alongside the binary —
   explicitly *not* a kernel concern (`config_version` per SPEC-02/07 §7 already only hashes
   {prompts + context policy + tool descriptors}; this file sits outside that hash, same as
   `ui-prefs.json` today).
3. **Honest absence.** An id present in neither source returns no `context_window` field —
   the client omits the ring for that model rather than guessing (same "0 = omit, don't fake"
   discipline as §1's `TaskPlan` doc and V3 §9.2's own stated fallback).

`pricing?` is optional and lower priority than the other two fields: `usage_cost` already gives
autocode *exact* realized cost per call without needing a static price table at all (V3 §9.1,
the #1 WIRE item, ships independent of this). Static pricing is only useful pre-flight (e.g. "est.
$X before you send"), a nice-to-have, not required for the cost meter which is already real.

## 4. What this means for the two consumers named in V3

- **Cost meter (§9.1):** unaffected — already sourced from real per-call `usage_cost`, no
  metadata dependency, ships regardless of this doc.
- **Context-window ring (§9.2):** unblocked by `model.catalog.context_window`, no kernel change
  needed. `context_plan.headroom`/`tokens_by_class` (already `[HAVE]` in the Plan rail) remains
  the honest token-headroom number in the meantime and stays useful even after the ring ships —
  they answer different questions (assembly headroom vs. total window %).

## 5. Recommendation

Build `model.catalog` as a `serve`-side addition to `IDE/PROTOCOL.md`, sourced from a gateway
probe with a bundled static fallback, honest-omit on unknown ids. **No `spec-amend:` PR against
the kernel.** This keeps the Provider layer's "models are opaque routing targets" property
intact, avoids the kernel acquiring a maintenance burden for third-party catalog data it has no
other use for, and reuses an existing memoization pattern (`agent.health`) instead of a new one.
If a future need genuinely requires the *kernel itself* to reason about context-window size
(e.g. compaction budget calculations that currently work in token counts only) that would be a
different, narrower amendment to SPEC-06's context pipeline — not this one, and not needed for
anything in V3 today.

## 6. Acceptance

- **VC-AC-17 (autocode-only, conformance; numbered to follow `01-SPEC-AMEND-PLAN-EVENT.md`'s
  VC-AC-16 if both land):** `model.catalog` never returns a fabricated
  `context_window` for an id absent from both the gateway probe and the static table — field is
  omitted, not guessed or defaulted to a placeholder number.
- No kernel-side VC test — there is nothing to amend in the kernel's verification suite.
