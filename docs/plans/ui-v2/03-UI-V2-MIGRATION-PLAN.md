# AutoCode UI v2 Migration Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Migrate the native GPUI desktop IDE (`ide-native/`) to the AutoCode v2 mockup — a floating glass window whose Thread screen becomes a swappable multi-pane workspace with a live event timeline and review rail — while never bypassing the frozen kernel or the WS RPC boundary.

**Architecture:** `ide-native` is a standalone GPUI app (crate `autocode-ide`) that runs the harness WS server in-process (`bridge.rs`) and talks to it as a JSON-RPC-over-WebSocket client. All UI is one `AutoCodeApp` view in `app.rs`; screens are `match`-dispatched functions rendering from a single reducer-folded state; the model drives everything through typed harness RPC calls, and the harness projects the kernel event stream back as `on_event` notifications.

**Tech Stack:** Rust 2021 · `gpui = 0.2` (Zed framework) · `gpui-component = 0.5.1` (InputState code editor, TabBar, Breadcrumb, Theme) · `flume` bounded channels across the Tokio↔GPUI boundary · `serde_json` for wire framing · harness crate `autocode` (path dep, public lib only).

## Global Constraints

These bind every task. A step that appears to violate one is wrong — stop and re-scope.

- **Kernel is frozen.** autocode is an extension; it never edits `auto-core`. Needing a kernel capability ⇒ a `spec-amend:` PR against the kernel, never a private reach-in. No new dependency path from autocode into `auto-core` (VC-AC-1; CI enforces).
- **WS RPC is the only harness boundary.** The UI drives the harness exclusively through JSON-RPC methods in `src/server.rs` `dispatch()`. New *harness* RPC methods are allowed (autocode is ours); reaching around the server into kernel internals is not.
- **Approvals route through `approval.resolve` → `review::resolve`.** Maker is fixed `agent`, checker fixed `user:ide`; the server derives the staged command from the hash-chained log by `call_id`; self-approval → `-32090`. The WS layer *is* the maker/checker authority boundary. Never fabricate a "tests passed" / "approved" state without a real event.
- **Deterministic-first.** Any correctness signal (diagnostics, symbols, diff, git status) comes from a deterministic tool (tree-sitter/grep/git/pyflakes), never a model guess. `ide.diagnostics` is pyflakes-only for `.py` and empty otherwise — never invent squiggles.
- **No token streaming in v0.** Assistant text lands in `on_run_state.report.final_text`. `model_response` carries **no text** (only `correlation_id`/`finish`/`usage` — `auto-events/src/event.rs:361-365`); per-turn text deltas are `model_chunk` `ChunkDelta::Text` events (`event.rs:357-360`), which v0 does **not** fold. No live per-token typing without the gateway SSE upgrade — do not fake it.
- **Backpressure is real.** `to_srv` is bounded (cap 256) and `to_ui` (cap 1024); a redesign that floods requests or stalls the drain drops frames. Batch startup calls; do not poll in a render loop.
- **Build gotchas.** `ide-native` is a **standalone crate, deliberately not a Cargo workspace member** — do not add a `[workspace]` table (it changes harness feature-unification). It links `-lxkbcommon-x11`; `build.rs` adds `~/.local/lib/libxkbcommon-x11.so` to the search path when the `-dev` symlink is missing. **Do not set `RUSTFLAGS`** (it invalidates the harness build cache and can break the shim). Build/test from inside `ide-native/`.
- **Model-quality gate.** Any change that alters what the agent is asked to do (composer prompt, skill invocation, review request) must be exercised against a **~14B local model**, not only a frontier model — small-model quality is the product differentiator.
- **Reconnect gotcha.** Queued outbound frames survive a reconnect and re-flush (`rpc.rs:60-63`); safe for idempotent startup reads, but any mutating RPC (`git.stage`/`git.commit`/`config.set` — all deferred past v0) and `approval.resolve` must be guarded by the **per-connection generation guard** so a stale frame is not replayed onto a new session. That guard is **Task M0.4** and is a prerequisite for every deferred mutating follow-up. (There is no "M6" — the earlier reference to it was stale.)

---

## Milestone ordering (risk-first)

| # | Milestone | One-line scope | Risk |
|---|---|---|---|
| M0 | Design-token foundation | `DesignTokens` bridged onto gpui-component's global `Theme` (stable against `Theme::change`) so shell + editor can't drift; + per-connection RPC generation guard (M0.4) | Foundational; unblocks all |
| M1 | Thread multi-pane workspace + event reducer | Pane pool, split divider, transcript union expansion, fold the **real** event schema (`context_plan`/`usage_cost`/`review_*`), stream-gap catch-up + outbound backpressure, fix `on_approve` bug | **Highest core risk** |
| M2 | Review/diff rail + read-only git RPC | Read-only review/diff rail backed by 2 deterministic read-only git RPCs (`git.status`/`git.diff`); staging/commit **deferred** to an effect-routed follow-up | New-RPC (read-only) |
| M3 | Shell chrome | Titlebar v2 (menus, palette trigger, notifications), Sidebar v2 (Projects/Tasks/Active/Recent), screen registry, command palette, toasts | Structural |
| M4 | Editor chrome | Tab bar + breadcrumbs over the working `InputState.code_editor`; per-hunk banner (design-only) | Low |
| M5 | Screen build-out | Home v2, Agents grid, Automations (+RPC), Skills (+RPC), Settings editing (+RPC), overlays | Medium (3 new RPC) |

New RPC methods in v0 (all in `src/server.rs`, kernel untouched, all **read-only / deterministic**): **`git.status`, `git.diff`, `skills.list`, `automations.list`** (4 total), plus an **OPTIONAL** `artifact.read` (M1.4) for tool-output excerpts. Mutating methods **`git.stage`, `git.commit`, `config.set`** are **deferred** — they are repo-op / `config.mutate` effect-class writes (`EffectClass::ConfigMutate`, `event.rs:189`) that must route through the kernel effect/banding/maker-checker path (`07 §effects`), never a direct subprocess/file write from the server. Deferred surfaces (Terminal-as-PTY, interactive Browser, Best-of-N, Cloud, PR-open, token streaming, editable git/settings) are itemized in **Out of scope**.

---

# M0 — Design-token foundation & theme unification

**Why first / risk:** `02 §4` documents a live bug — the shell palette (`theme::Theme`) and the editor widget's palette (`gpui_component::Theme`) are two independent systems, so switching the titlebar variant re-skins the shell but not the code editor, and the `c_*` syntax tokens in `theme.rs` are defined-but-unused. Every later screen renders through these tokens, so unify them before building anything on top.

## Task M0.1 — Rename `Theme` → `DesignTokens` and document the CSS-variable mapping

**Files:**
- Modify `ide-native/src/theme.rs:16-185` (struct + `dark()`/`mono()`/`warm()`/`variant()`).
- Modify `ide-native/src/app.rs:23` (`use crate::theme::{Theme, dims}`), `:142` (`theme: Theme`), `:244` (`Theme::dark()`), `:906` (`Theme::variant(i)`), and every `let t = self.theme;` site (unchanged — field name stays `theme`).

**Interfaces:**
- Produces `pub struct DesignTokens { … }` (same fields as today's `Theme`), `impl DesignTokens { fn dark()->Self; fn mono()->Self; fn warm()->Self; fn variant(usize)->Self }`.
- Consumes nothing new.

Steps:
- [ ] Rename the struct `Theme` → `DesignTokens` in `theme.rs`; keep all field names (`desk`, `win`, `glass`, `panel`, `panel2`, `hover`, `sel`, `line`, `line2`, `t1..t3`, `acc`, `acc_ink`, `acc_soft`, `ok*/warn*/err*`, `c_kw..c_gh`, `radius`, `radius_lg`). Keep `dims`. The mockup CSS-variable → field mapping is already correct per `01 §1.1-1.3`; the values in `theme.rs:66-100` (dark) match `01 §1.1` byte-for-byte (`--desk #05060a`, `--win rgba(13,16,24,.82)`, `--acc #658dff`, syntax `--c-*`). Leave the values; only rename the type.
- [ ] Update the three `Theme::` references in `app.rs` (`:23`, `:244`, `:906`) and the field type (`:142`) to `DesignTokens`.
- [ ] Fix the one stale geometry token: set `dims::TITLEBAR_H` from `46.0` → `40.0` (`theme.rs:212`) — v2's titlebar is 40px (`01 §6.3`), v1 was 46px.
- [ ] `cd ide-native && cargo build` → compiles clean (rename only).
- [ ] **Human implementer:** commit `M0.1 rename Theme→DesignTokens; titlebar 40px`.

## Task M0.2 — Bridge `DesignTokens` onto gpui-component's global `Theme`

**Files:**
- Modify `ide-native/src/theme.rs` (add `apply_to_gpui_component`).
- Modify `ide-native/src/app.rs:906` (variant-pill click) and `ide-native/src/main.rs:52-54` (after `gpui_component::init`).

**Interfaces:**
- Produces `impl DesignTokens { pub fn apply_to_gpui_component(&self, cx: &mut gpui::App) }` — writes our tokens into `gpui_component::Theme::global_mut(cx).colors` (`ThemeColor`) so the `InputState` editor, `TabBar`, `Breadcrumb`, popovers etc. adopt the shell palette.
- Consumes `gpui_component::Theme::global_mut(&mut App) -> &mut Theme` and its `colors: ThemeColor` (fields confirmed present in `gpui-component-0.5.1/src/theme/theme_color.rs`: `background`, `foreground`, `border`, `accent`, `accent_foreground`, `muted`, `muted_foreground`, `popover`, `popover_foreground`, `selection`, `input`, `ring`, `tab`, `tab_active`, `sidebar`, `scrollbar_thumb`, `success`, `danger`, `primary`, `primary_foreground`, `switch`, `progress_bar`, `caret`), plus `Theme::mode: ThemeMode` (`theme/mod.rs:47,217`).

**Overwrite hazard (plan review finding):** a naive `global_mut().colors = …` is unstable. `gpui_component::init` → `Theme::sync_system_appearance` → `Theme::change` calls `Theme::apply_config(&dark_theme)` which **rewrites `colors` and `highlight_theme` from the registry `ThemeConfig`** (`theme/mod.rs:129-170`, `schema.rs:645`). Any later `change` (a system light/dark flip) would silently revert our palette. **Chosen mechanism (smaller surface):** the app is dark-locked — we (a) apply the bridge in `main.rs` *after* `gpui_component::init` (so it runs after `change`), (b) pin `Theme::global_mut(cx).mode = ThemeMode::Dark` so the widget mode matches our single palette, (c) re-apply the bridge in the variant-switch handler, and (d) **never call `Theme::sync_system_appearance`/`Theme::change` ourselves again** — `init` is the only call site, so `colors` is not re-derived after boot. A future task that wires OS-appearance following MUST re-apply `apply_to_gpui_component` inside that observer (recorded in Out of scope). This avoids authoring a full `ThemeConfig` (~40 colors) in v0.

```rust
// theme.rs
impl DesignTokens {
    /// Push the shell palette into gpui-component's global Theme so the code editor and
    /// widgets stop drifting from the shell (fixes the 02 §4 split). Hsla conversions go
    /// through `Rgba::into`.
    pub fn apply_to_gpui_component(&self, cx: &mut gpui::App) {
        let c = &mut gpui_component::Theme::global_mut(cx).colors;
        c.background = self.win.into();
        c.foreground = self.t1.into();
        c.border = self.line.into();
        c.muted = self.panel.into();
        c.muted_foreground = self.t2.into();
        c.accent = self.acc.into();
        c.accent_foreground = self.acc_ink.into();
        c.primary = self.acc.into();
        c.primary_foreground = self.acc_ink.into();
        c.popover = self.glass.into();
        c.popover_foreground = self.t1.into();
        c.selection = self.sel.into();
        c.input = self.panel2.into();
        c.ring = self.line2.into();
        c.caret = self.acc.into();
        c.tab = self.panel.into();
        c.tab_active = self.sel.into();
        c.sidebar = self.panel.into();
        c.scrollbar_thumb = self.line2.into();
        c.success = self.ok.into();
        c.danger = self.err.into();
        c.switch = self.acc.into();
        c.progress_bar = self.acc.into();
    }
}
```

Steps:
- [ ] Add `apply_to_gpui_component` to `theme.rs` (above). Have it also pin the mode so the widget's own light/dark switch can't fight us:
```rust
// inside apply_to_gpui_component, before writing colors:
let theme = gpui_component::Theme::global_mut(cx);
theme.mode = gpui_component::ThemeMode::Dark; // dark-locked; keeps `change` from re-deriving a light palette
let c = &mut theme.colors;
// … field assignments as above …
```
- [ ] In `main.rs` after `gpui_component::init(cx)` (`:54`) — which internally runs `Theme::change` once — call `DesignTokens::dark().apply_to_gpui_component(cx);` so the editor boots on the shell palette *after* the registry config was applied. Do **not** add any later `Theme::sync_system_appearance`/`change` call; `init` is the only invocation, so our `colors` survive.
- [ ] In `app.rs:906` (variant-pill `onClick`), after `this.theme = DesignTokens::variant(i);` add `this.theme.apply_to_gpui_component(cx);` and `cx.notify();` so switching variants re-skins the editor too. (The click handler already has `&mut App` via `cx` — confirm the closure signature exposes it; if it only has `Context<Self>`, use `cx.deref_mut()`/the `&mut App` reachable from `Context`.)
- [ ] **Editor syntax colors:** gpui-component syntax highlighting is a separate `HighlightTheme` (not in `ThemeColor`). For v0, leave syntax colors as gpui-component's default (they already read as reasonable on the dark palette). Record a follow-up: map `c_kw..c_gh` onto the highlighter theme once the widget exposes a setter (do **not** block this milestone on it). Note the `c_*` fields stay `#![allow(dead_code)]` until then — this is an accepted, documented gap, not a regression.
- [ ] **Verify:** `cargo build` clean; run `cargo run` (from `ide-native/`); open a file in the Editor; click the Mono variant pill → the code editor background/foreground/selection change with the shell (previously they did not). Look at: editor gutter, selection wash, and a popover — all three should follow the variant.
- [ ] **VC:** manual — no automated VC gate for theming; this closes the `02 §4` drift bug. **Human implementer:** commit `M0.2 bridge DesignTokens onto gpui-component Theme`.

## Task M0.3 — Native equivalents for web-only effects (document + constants)

**Files:** Modify `ide-native/src/theme.rs` (`dims` + a new `fx` doc module); modify `ide-native/src/app.rs:2748` (`desk_glows`).

**Interfaces:** Produces `pub mod fx { … }` constants; no new runtime types.

Steps:
- [ ] **Backdrop blur → layered opacity.** GPUI 0.2.2 has no `backdrop-filter`. Keep the existing strategy (`02 §4`): translucent `win`/`glass`/`panel` fills over the desk, so ~18% of the desk gradient bleeds through and reads as glass. Add `pub mod fx { pub const POPOVER_BG_IS_GLASS: bool = true; }` as a documented marker and ensure every popover/menu/modal added later uses `t.glass` (not `t.win`) so translucency layers correctly. No real GPU blur in v0 — this is an accepted fidelity trade recorded in `theme.rs:4-10`.
- [ ] **Radial desk gradient → linear glows.** Keep `desk_glows` (`app.rs:2748`): two large soft linear gradients approximating the mockup's blue@75%/-10% + purple@8%/108% radials (`01 §1.1 --deskimg`). No change needed; confirm Mono returns `Vec::new()` (flat, per `01 §1.1` mono desk `#000`).
- [ ] **JetBrains Mono bundling.** The mockup fetches JetBrains Mono from Google Fonts (`01 §1.4`) — **never fetch at runtime** (`CLAUDE.md`/`01 §7`). Add the TTFs to `ide-native/assets/fonts/` (JetBrains Mono Regular/Medium/SemiBold + Italic 400), register them via GPUI's font loader at boot in `main.rs` (`cx.text_system().add_fonts(...)` with embedded bytes via `include_bytes!`), and add `pub const MONO_FAMILY: &str = "JetBrains Mono";` to `fx`. Every mono surface listed in `01 §1.4` (code, terminal log, file tree, tabs, diff, tool-call names, breadcrumb file, commit input, model ids, skill commands) must set `.font_family(fx::MONO_FAMILY)`.
- [ ] **Verify:** `cargo build`; `cargo run` → confirm code editor and file tree render in JetBrains Mono (compare glyph shapes to a browser-rendered mockup). If the font fails to load, GPUI falls back silently — check the tree/editor are monospaced, not proportional.
- [ ] **Human implementer:** commit `M0.3 bundle JetBrains Mono; document native fx constants`.

## Task M0.4 — Per-connection generation guard for mutating RPCs

**Why here / risk:** `rpc.rs:60-63` documents the open hazard: queued outbound frames survive a reconnect and re-flush into the *new* socket, so any mutating request enqueued just before a drop can be replayed against a fresh session. Every deferred mutating follow-up (`git.stage`/`git.commit`/`config.set`) **and** `approval.resolve` is replay-sensitive, so the guard is foundational — the M2/M5 mutating work is **blocked on this task**. Building it in M0 keeps the later effect-routed follow-ups from each re-inventing it.

**Files:**
- Modify `ide-native/src/rpc.rs` (thread a monotonic `connection generation` through the reader/writer; stamp it on reconnect).
- Modify `ide-native/src/app.rs` (carry the generation the UI last observed; drop mutating sends whose generation is stale).

**Interfaces:**
- Produces a `ClientMsg::Connected { generation: u64 }` (or a field on the existing connect message) emitted each time `rpc::run` establishes a socket, and a `conn_gen: u64` field on `AutoCodeApp`.
- Consumes it in `on_client_msg` to bump `self.conn_gen`; mutating helpers stamp the current `conn_gen` and the writer discards a frame whose stamped generation ≠ the live one.

Steps:
- [ ] In `rpc.rs`, increment a `generation: u64` each successful `connect(&url)` and send it to the UI (extend the existing `Connected`/`Disconnected` signalling — do not add a second channel). On reconnect, **drain the outbound queue of any frame stamped with a prior generation** before flushing, so a mutating request never crosses a socket boundary. Idempotent startup reads (`config.get`, `fs.tree`, `session.list`) are unstamped and still re-flush safely.
- [ ] In `app.rs`, add `conn_gen: u64` (init 0); update it whenever the connect signal arrives (`on_client_msg`, `app.rs:591`). Add a `send_mutating(&self, id, method, params)` wrapper that stamps `conn_gen` into the frame envelope and refuses to enqueue if a reconnect is mid-flight.
- [ ] Route `approval.resolve` (M1.2) through `send_mutating`; document that every deferred mutating RPC MUST use it.
- [ ] **Verify:** `cargo build`; force a reconnect (kill/restart the bridge socket) while a mutating request is queued and confirm it is dropped, not replayed (temporary log of dropped stale frames; remove before commit). `cargo test` (`rpc_proto`) green.
- [ ] **Human implementer:** commit `M0.4 per-connection generation guard for mutating RPCs`.

---

# M1 — Thread multi-pane workspace & event reducer

**Why second / risk:** This is the core of v2 (`01 §2.4`) and the highest behavioral risk: it reorganizes Thread into a swappable two-pane workspace, expands the transcript into the tagged-union rows of `01 §3.7`, folds the **real** unhandled event schema (`context_plan` budget, `usage_cost`, review lifecycle, `model_request`/`model_response` markers, turn markers — 7 arms, `02 §3`), adds live stream-gap catch-up + outbound backpressure handling, and fixes the `on_approve` session bug (`02 §6.B`). Everything the agent produces surfaces here.

## Task M1.1 — Expand the event reducer to fold the 9 unhandled event types

**Files:** Modify `ide-native/src/app.rs:81-91` (`ChatRow` enum), `:512-588` (`apply_event`), and add state fields to `AutoCodeApp` (`:141+`).

**Interfaces:**
- Consumes the tagged `Event` object at `params.envelope.kind` (already unwrapped by `on_notification`, `app.rs:830-831`), `type`-tagged snake_case. Field shapes are **verified against `auto-events/src/event.rs`** — no guessing:
  - `context_plan` (`event.rs:112-121`, `ContextPlan` flattened): `{loaded:[FragmentId], pinned:[FragmentId], summarized:[Summary], evicted:[[FragmentId,EvictReason]], tokens_by_class:{class:u32}, headroom:u32, cache_hit_estimate:f32}` — a **context-budget / provenance** record, **not** a checklist. There is no `title`/`steps`.
  - `model_request` (`event.rs:352-356`): `{provider, role, req_digest}` — an in-flight marker.
  - `model_response` (`event.rs:361-365`): `{correlation_id, finish, usage}` — **no text**. Final assistant text arrives only via `on_run_state.report.final_text` (`app.rs:845+`); do **not** synthesize an `Assistant` row here. (Per-turn `model_chunk` `ChunkDelta::Text` folding is deferred — Out of scope.)
  - `usage_cost` (`event.rs:415-419`): `{role, usage:{input_tokens,output_tokens,reasoning_tokens}, cost_micros:Option<u64>}`.
  - `review_proposed` (`event.rs:389-392`): `{review_id, kind:ReviewKind}` — `kind` is a snake_case string (`hunk`/`command_card`/…) or `{ext:"…"}`; **no `title`**.
  - `review_transition` (`event.rs:393-396`): `{review_id, to:ReviewState}` — `to` ∈ `proposed|staged|accepted|rejected|applied|discarded`.
  - `turn_started` `{input}` / `turn_completed` `{finish}`.
  Keep the defensive `.get(...).and_then(...)` discipline the reducer already uses.
- Produces new `ChatRow` variants and folds cost/context/review into new state.

```rust
// app.rs — ChatRow gains a context-budget card + thinking marker; Assistant already exists.
pub enum ChatRow {
    User(String),
    Assistant(String, Option<String>),      // final text (report.final_text), optional metrics line
    Tool(ToolRow),
    Context(ContextCard),                    // NEW — context_plan budget/provenance
    Thinking,                                // NEW — model_request in flight
    Activity(String),
}

/// Folded from `context_plan` (event.rs:112-121): what the context planner loaded/kept
/// vs. summarized/evicted, plus the token budget by class and cache-hit estimate.
#[derive(Clone, Debug, Default)]
pub struct ContextCard {
    pub loaded: usize,
    pub pinned: usize,
    pub summarized: usize,
    pub evicted: usize,
    pub headroom: u64,
    pub cache_hit_estimate: f32,
    pub tokens_by_class: Vec<(String, u64)>, // BudgetClassTag → tokens
}

// New AutoCodeApp fields (near :141):
//   usage: Usage,                 // running token/cost tally for the header badge
//   reviews: Vec<ReviewEntry>,    // review lifecycle for the review rail (M2 consumes)
#[derive(Clone, Copy, Default, Debug)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: u64,
    pub cost_micros: u64,
}
#[derive(Clone, Debug)]
pub struct ReviewEntry { pub review_id: String, pub kind: String, pub status: String }
```

New `apply_event` arms (append inside the `match ty` in `app.rs:516-586`):

```rust
"context_plan" => {
    // Context-budget / provenance card (real ContextPlan schema, event.rs:112-121).
    // Re-emitted each turn → replace the latest Context row.
    let count = |k: &str| ev.get(k).and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
    let tokens_by_class = ev.get("tokens_by_class").and_then(|v| v.as_object())
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_u64().unwrap_or(0))).collect())
        .unwrap_or_default();
    let card = ContextCard {
        loaded: count("loaded"),
        pinned: count("pinned"),
        summarized: count("summarized"),
        evicted: count("evicted"),
        headroom: ev.get("headroom").and_then(|n| n.as_u64()).unwrap_or(0),
        cache_hit_estimate: ev.get("cache_hit_estimate").and_then(|n| n.as_f64()).unwrap_or(0.0) as f32,
        tokens_by_class,
    };
    if let Some(ChatRow::Context(c)) = self.transcript.iter_mut().rev().find(|r| matches!(r, ChatRow::Context(_))) {
        *c = card;
    } else {
        self.transcript.push(ChatRow::Context(card));
    }
}
"model_request" => { if !matches!(self.transcript.last(), Some(ChatRow::Thinking)) { self.transcript.push(ChatRow::Thinking); } }
"model_response" => {
    // No text on this event (event.rs:361-365). Final assistant text arrives via
    // on_run_state.report.final_text (app.rs:845+). Just clear the in-flight marker.
    if matches!(self.transcript.last(), Some(ChatRow::Thinking)) { self.transcript.pop(); }
}
"usage_cost" => {
    if let Some(u) = ev.get("usage") {
        self.usage.input_tokens     += u.get("input_tokens").and_then(|n| n.as_u64()).unwrap_or(0);
        self.usage.output_tokens    += u.get("output_tokens").and_then(|n| n.as_u64()).unwrap_or(0);
        self.usage.reasoning_tokens += u.get("reasoning_tokens").and_then(|n| n.as_u64()).unwrap_or(0);
    }
    self.usage.cost_micros += ev.get("cost_micros").and_then(|n| n.as_u64()).unwrap_or(0);
}
"review_proposed" => {
    // `kind` is a snake_case string or {ext:"…"}; keep whatever string we can read.
    let kind = ev.get("kind").and_then(|k| k.as_str())
        .or_else(|| ev.get("kind").and_then(|k| k.get("ext")).and_then(|x| x.as_str()))
        .unwrap_or("generic_effect_card").to_string();
    self.reviews.push(ReviewEntry { review_id: str_field(ev, "review_id"), kind, status: "proposed".into() });
}
"review_transition" => {
    let rid = str_field(ev, "review_id");
    let to = ev.get("to").and_then(|t| t.as_str()).unwrap_or("").to_string();
    if let Some(r) = self.reviews.iter_mut().find(|r| r.review_id == rid) { r.status = to; }
}
"turn_started" => { /* marker only; elapsed timing tracked by the running flag */ }
"turn_completed" => { if matches!(self.transcript.last(), Some(ChatRow::Thinking)) { self.transcript.pop(); } }
```

Steps:
- [ ] Add the `ContextCard`/`Usage`/`ReviewEntry` types and the two new `ChatRow` variants (`Context`, `Thinking`).
- [ ] Add `usage: Usage` and `reviews: Vec<ReviewEntry>` fields to `AutoCodeApp` (init `Usage::default()` / `Vec::new()` at `:244+`; reset both in the same place the transcript is cleared on a new run).
- [ ] Append the 7 new `match` arms above to `apply_event`. Keep the existing 5 arms unchanged. Do **not** add an assistant-text arm to `model_response` — final text stays sourced from `report.final_text` (existing `on_run_state` path).
- [ ] Render the new rows: `ChatRow::Context` → a compact budget card (per-class token bars from `tokens_by_class`, `headroom`, `cache_hit_estimate` %, and `loaded/pinned/summarized/evicted` counts — muted `t.t3` labels, values `t.t1`); `ChatRow::Thinking` → animated dots + "Working…" (reuse the existing thinking treatment). Wire these into the transcript render loop in `render_thread` (`app.rs:1837+`).
- [ ] **Confirm on the wire:** the field shapes above are verified against `event.rs`, but ULID/enum serialization is worth a one-shot check — run the app against a real task and log one envelope of each new type (temporary `eprintln!` in `apply_event`); confirm `review_id` is a string, `to`/`kind` are snake_case strings, and `tokens_by_class` keys match `BudgetClassTag`. Remove the logging before commit.
- [ ] **Verify:** `cargo build`; `cargo run`; send a task to a **~14B local model** and confirm: a context-budget card appears if the run emits `context_plan`, the final assistant turn still renders from `report.final_text`, and the header usage badge (added in M1.6) increments from `usage_cost`. `cargo test` still green.
- [ ] **Human implementer:** commit `M1.1 fold context_plan/usage_cost/review/model events into reducer`.

## Task M1.2 — Fix the `on_approve` run_session bug

**Files:** Modify `ide-native/src/app.rs:408-421` (`on_approve`) and `ToolRow`/state so a `session_id` is carried per approval.

**Interfaces:** Consumes `ToolRow` + a new `active_session` fallback; Produces an `approval.resolve` call that works off the currently-viewed session, not only the live run.

**Bug (`02 §6.B`, `app.rs:409`):** `on_approve` early-returns unless `self.run_session` is `Some`, so approvals on a replayed/backgrounded session (where `run_session` is `None` because the run finished) silently no-op.

Steps:
- [ ] Add `session_id: String` to `ToolRow` (populated in `apply_event`'s `tool_call` arm from the enclosing envelope's `session_id`, which the reducer receives — thread it through `apply_event(&mut self, ev, session_id: &str)` and both call sites `on_notification`/`session.events` replay).
- [ ] Rewrite `on_approve` to resolve the session from the row, falling back to `run_session`:
```rust
fn on_approve(&mut self, call_id: String, decision: &'static str, cx: &mut Context<Self>) {
    let session_id = self.tool_row_mut(&call_id).map(|tr| tr.session_id.clone())
        .filter(|s| !s.is_empty())
        .or_else(|| self.run_session.clone());
    let Some(session_id) = session_id else { return };
    self.send_params(REQ_APPROVE, "approval.resolve",
        json!({ "session_id": session_id, "call_id": call_id, "decision": decision }));
    if let Some(tr) = self.tool_row_mut(&call_id) { tr.approval = Some(Some(decision.to_string())); }
    cx.notify();
}
```
- [ ] **Verify:** `cargo build`; reproduce by opening a past session with a staged approval (via the sidebar Recent list → `session.events` replay) and clicking Allow once — the server responds `{decision}` (not a dropped request). `cargo test` green.
- [ ] **Human implementer:** commit `M1.2 fix approval resolution off replayed sessions`.

## Task M1.3 — Multi-pane workspace layout (pane pool + split divider + pane picker)

**Files:** Modify `ide-native/src/app.rs:1837` (`render_thread`), add pane state to `AutoCodeApp`, add `render_pane`/`render_pane_picker`/split-drag helpers.

**Interfaces:**
- Produces `PaneLayout` state + `PaneKind` enum + `render_pane(kind, cx)` dispatcher.
- Consumes existing `render_thread` chat body, `render_editor` (`:2015`), and a new read-only command-log pane and Tools pane.

**Scope decision (per CLAUDE.md "What NOT to build"):** the mockup's pane pool is `{chat, editor, terminal, browser, tools}` (`01 §2.4`). v0 ships **Chat, Editor, Terminal-as-read-only-log, Tools**. The **Browser pane is deferred** (interactive browser QA beyond read-only snapshot is excluded) and the **Terminal is a read-only command-output log**, not a PTY (no interactive shell / `terminal.exec` — the "no PTY panel" exclusion). See Out of scope.

**Editor-pane file rail — deferred (plan review finding; smaller-surface choice):** the mockup shows a file explorer inside the Thread editor pane (`01 §2 / 01-MOCKUP-ANALYSIS.md:155-156`), but today the file tree renders only when the *global* `Screen::Editor` is active (`app.rs:1022-1028`); `render_editor` (`app.rs:2015-2147`) draws just the editor body. Rather than extract a new per-pane explorer now, v0 **defers the in-pane file rail**: the `Editor` pane reuses `render_editor` (body only), and files are opened from the sidebar Explorer / the command palette (M3.4 file mode). Recorded in Out of scope; the in-pane rail lands with a later `render_editor_pane` that owns its own tree.

```rust
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PaneKind { Chat, Editor, Terminal, Tools }

#[derive(Clone, Debug)]
pub struct PaneLayout {
    pub left: PaneKind,      // default Chat
    pub right: PaneKind,     // default Editor
    pub split: f32,          // 0.0..1.0 left-pane fraction, default 0.42
    pub single: bool,        // collapse to one pane
    pub picker_open: Option<PaneSide>, // which pane's "SHOW IN THIS PANE" menu is open
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PaneSide { Left, Right }
```

Component tree for `render_thread` (implements `01 §2.4` header + `01 §3.14` split handle):
```
render_thread
├─ thread header row  (back · title+meta · env pill · spacer · Split toggle · Swap · Review toggle [+68 −8])
└─ workspace row (flex, min_h_0)
   ├─ pane(Left)  width = split * avail        → render_pane(layout.left)
   ├─ split divider (6px, col-resize, onPointerDown = start_split)   [hidden if single]
   ├─ pane(Right) width = (1-split) * avail     → render_pane(layout.right)   [hidden if single]
   └─ review rail (order last, width review_w)   [if reviews_open — M2]
```
Each pane header carries a pane-picker button opening `render_pane_picker(side)` ("SHOW IN THIS PANE" list with a check on the active kind), plus a Swap button calling `swap_panes` (swaps `left`/`right`).

Steps:
- [ ] Add `PaneKind`, `PaneSide`, `PaneLayout` and a `panes: PaneLayout` field (default `{ left: Chat, right: Editor, split: 0.42, single: false, picker_open: None }`).
- [ ] Add `render_pane(&self, kind: PaneKind, cx) -> AnyElement` dispatching: `Chat` → existing thread transcript+composer body (extract the current `render_thread` body into `render_chat_pane`), `Editor` → `render_editor` (`:2015`), `Terminal` → `render_terminal_pane` (M1.4), `Tools` → `render_tools_pane` (M1.5).
- [ ] Add the split divider: a 6px absolutely-positioned strip, `cursor: col-resize`, hover `bg(t.acc_soft)`, `on_mouse_down` → `start_split` storing drag origin; on drag update `panes.split` clamped `0.2..0.8`. Follow the existing resize-handle pattern (sidebar/file-rail drags referenced in `01 §3.14`).
- [ ] Add `swap_panes` (`std::mem::swap(&mut panes.left, &mut panes.right)`) wired to the header Swap and each pane's Swap; add `render_pane_picker` popover using `t.glass`.
- [ ] Add the `single` toggle (header "Split" button) — when `single`, render only `left` full-width, hide divider + right pane.
- [ ] **Verify:** `cargo build`; `cargo run` → Thread shows Chat|Editor side by side; drag the divider to resize; Swap flips them; pane-picker sets Terminal into a pane. Send a task → transcript still streams in the Chat pane.
- [ ] **Human implementer:** commit `M1.3 Thread multi-pane workspace with split + pane picker`.

## Task M1.4 — Terminal pane as read-only command-status log

**Files:** Modify `ide-native/src/app.rs` (add `render_terminal_pane`), correlate `tool_call` → `tool_result` by `call_id` in `apply_event`.

**Interfaces:** Consumes existing `tool_call` (`{call_id, tool, args_digest}`) and `tool_result` (`{call_id, outcome:{digest, is_error}}`) events. **No new RPC; no PTY.**

**Constraint mapping + scope correction (plan review finding):** `ToolResult` carries **only `digest` + `is_error`** (`event.rs:257-262,378-381`); `ToolCall` carries a `tool` id and an `args_digest` — **no command string and no stdout/stderr text is on the wire** (the agent hashes output into the digest but exposes no artifact-read path, `agent.rs:327`). So v0 **cannot show scrollback**. Scope the Terminal to **command-status rows only**: one row per command-class tool call, showing the `tool` id and an Ok/Err dot from `is_error`, correlated by `call_id`. This is the deterministic record of what the agent ran and whether it failed — no fabricated output. The `$` input row from the mockup is rendered **disabled** with a tooltip "read-only in v0" (or omitted).

Steps:
- [ ] In `apply_event`, on `tool_call` push a `TermLine { call_id, tool, status: TermStatus::Running }` into `term_log: Vec<TermLine>`; on `tool_result` find the matching `call_id` and set `status` to `Ok`/`Err` from `outcome.is_error`. `TermStatus` ∈ `{Running, Ok, Err}` colored per `01 §3.8` (green `#6ee7b7`, red `#f87171`, gray `#94a3b8`, fg `#c9d1d9` on `#0b0d10`).
- [ ] `render_terminal_pane`: dark `#0b0d10` pane, header (sandbox label from `config.get`'s `sandbox`, e.g. "seatbelt"), the `term_log` status rows in JetBrains Mono (`tool` id + status dot), a blinking cursor block; input row rendered disabled. Do **not** render an output body — there is none in v0.
- [ ] **Verify:** `cargo build`; run a task that executes a command; switch a pane to Terminal → a status row appears per command with a pass/fail dot; the input row is inert; no fake stdout.
- [ ] **Human implementer:** commit `M1.4 read-only terminal command-status pane`.

## Task M1.4a — **OPTIONAL** `artifact.read` RPC for tool-output excerpts

**Status:** explicitly OPTIONAL; not required for the M1 gate. Only pick this up if command-output excerpts are wanted before the deferred Terminal-as-log follow-up. It is additive and read-only.

**Files:** Modify `src/server.rs` (add `artifact.read`); modify `ide-native/src/app.rs` (`render_terminal_pane` output excerpt).

**Interfaces:**
- Server: `artifact.read {digest, max_bytes?}` → `{text?: String, is_binary: bool, truncated: bool}` — resolves a `ToolOutcomeRef.digest` (and, later, a `ToolCall.args_digest`) against the harness artifact store and returns a bounded text excerpt. **Read-only, deterministic** (no kernel involvement; it reads an already-written artifact). Requires an artifact-store read path the harness does not expose today (`agent.rs:327`) — that read-path work is part of this optional task.
- Client: allocate a **dynamic** request id (shared `next_read_id` allocator, `app.rs:305`) keyed to the row's `call_id` in a `pending_artifact: HashMap<u64, Ulid>` so out-of-order excerpts land on the right row.

Steps:
- [ ] Add an artifact-store read accessor in the harness, then the `artifact.read` dispatch arm bounding the excerpt to `max_bytes` (default e.g. 8 KiB). Document in `PROTOCOL.md`.
- [ ] Client: on a `tool_result`, fire `artifact.read {digest}` under a dynamic id; on response, attach the excerpt to the matching `TermLine`. Guard stale responses via `pending_artifact`.
- [ ] **Verify:** harness `cargo test` (temp artifact round-trip); `cargo run` → a command row expands to its captured output excerpt.
- [ ] **Human implementer:** commit `M1.4a (optional) artifact.read RPC + terminal output excerpts`.

## Task M1.5 — Tools pane

**Files:** Modify `ide-native/src/app.rs` (add `render_tools_pane`).

**Interfaces:** Consumes: recent tool calls from the transcript (`ChatRow::Tool`), and static built-in/MCP tool descriptors. **No new RPC in v0** (MCP live status would need an `mcp.list` method — deferred; render built-ins statically).

Steps:
- [ ] `render_tools_pane` per `01 §2.11`/`§3` Tools layout: **RECENT TOOL CALLS** (derive from the last N `ChatRow::Tool` rows: name, target, status dot colored by `ToolStatus`), **BUILT-IN TOOLS** grid (static list: read, edit, command, search — descriptions hardcoded), **MCP SERVERS** grid rendered from a static "none configured" state with a note that live MCP status is deferred (see Out of scope).
- [ ] **Verify:** `cargo build`; switch a pane to Tools → recent tool calls mirror the transcript's tool rows.
- [ ] **Human implementer:** commit `M1.5 Tools pane (recent calls + built-ins)`.

## Task M1.6 — Thread header: environment pill, review toggle, usage badge

**Files:** Modify `ide-native/src/app.rs` thread header (top of `render_thread`).

**Interfaces:** Consumes `self.usage`, `self.config` (sandbox/mode), `self.reviews`; Produces the header row of `01 §2.4`.

Steps:
- [ ] Render the header row: back button, thread title + meta, an **environment pill** (Local/Worktree/Cloud — seed label from `config.get`'s `sandbox`; dropdown is display-only in v0 since env switching needs kernel support — see Out of scope), spacer, **Split** toggle (M1.3), **Swap**, **Review** toggle showing the aggregate diff stat `+{add} −{del}` once M2 populates it (else hidden), and a **usage badge** rendering `self.usage` (`{input}+{output} tok · ${cost}` from `cost_micros`).
- [ ] **Verify:** `cargo build`; header shows env pill + usage badge that increments during a run.
- [ ] **Human implementer:** commit `M1.6 Thread header: env pill, review toggle, usage badge`.

**M1 verification gate:** `cargo build` && `cargo test` green; `cargo run` → Thread is a working two-pane workspace; a live run against a ~14B local model surfaces plan/assistant/tool/cost; approvals resolve on both live and replayed sessions. VC checks: existing `rpc_proto` unit tests and `bridge_ws` integration test still pass; no new VC-AC gate is introduced (UI-only + reducer). Do not proceed to M2 with this red.

---

# M2 — Review rail & git RPC

**Why third / risk:** The review rail (`01 §2.5`) is the largest **new-RPC** surface — the current UI has no dedicated review/PR screen (`02 §2`), only inline approval cards. It needs deterministic git data the harness does not yet expose. This is the riskiest server work; keep every new method deterministic (real `git` subprocess, never a model guess) so a "staged/committed" claim is always backed by a real process.

## Task M2.1 — New RPC: `git.status`, `git.diff`, `git.stage`, `git.commit`

**Files:** Modify `ide-native/../src/server.rs` — add 4 arms to `dispatch()` (`server.rs:150-276`) and 4 handler fns; reuse `st.workspace`.

**Interfaces (server side):**
| Method | Params | Result | Screen |
|---|---|---|---|
| `git.status` | `{}` | `{files:[{path, added:u64, deleted:u64, staged:bool}]}` | Review rail file list |
| `git.diff` | `{path?}` | `{diff: String}` (unified; whole worktree if `path` omitted) | Review rail diff viewer |
| `git.stage` | `{path, staged:bool}` | `{ok:bool}` (`git add` / `git reset -- <path>`) | Review rail checkbox |
| `git.commit` | `{message, idempotency_key}` | `{committed:bool, sha?:String}` or `-32092` | Review rail commit button |

- Consumes `std::process::Command::new("git")` rooted at `st.workspace`. Parse `git status --porcelain=v1` (staged/unstaged), `git diff --numstat` (added/deleted per file), `git diff [--cached] [-- path]` (unified text). **Deterministic; no kernel involvement** — git is a repo tool, and per P1 the kernel never learns what a repo is, so this lives entirely in autocode's server (allowed).
- `git.commit` is the only mutating one: it must be **idempotent under reconnect replay** (`rpc.rs:59-63`). Take an `idempotency_key` (UUID from the UI); the server keeps a small `HashSet<String>` of applied keys in `ServerState` and no-ops a repeat, returning the prior sha.

```rust
// server.rs — new dispatch arms (after "ide.diagnostics"):
"git.status"  => git_status(st, tx, id),
"git.diff"    => git_diff(st, tx, id, p),
"git.stage"   => git_stage(st, tx, id, p),
"git.commit"  => git_commit(st, tx, id, p).await,
```
```rust
fn git_status(st: &Arc<ServerState>, tx: &Sender, id: Option<Value>) {
    // `git status --porcelain=v1 -z` + `git diff --numstat` (unstaged) + `--cached --numstat`.
    // Build [{path, added, deleted, staged}]; respond_err(ERR_UNKNOWN) if not a git repo.
    // (full impl: spawn git in st.workspace, parse porcelain XY codes for staged=index side)
}
```
Add `applied_commits: Mutex<std::collections::HashSet<String>>` to `ServerState` (`server.rs:30-35`) for `git.commit` idempotency.

Steps:
- [ ] Add the 4 dispatch arms + handlers to `server.rs`. Root every `git` invocation at `st.workspace`; on a non-git workspace, `git.status`/`git.diff` return empty results (not an error) so the rail degrades gracefully; `git.commit` errors `-32092`.
- [ ] Add `applied_commits` to `ServerState` and its idempotency check in `git_commit`.
- [ ] Add these 4 methods to `IDE/PROTOCOL.md`'s method table (keep the doc authoritative for the wire format).
- [ ] **Verify (server):** from the harness crate root, add a unit/integration test that inits a temp git repo, writes a file, calls `git.status`/`git.diff`/`git.stage`/`git.commit` through `dispatch()`, and asserts shapes + that a duplicate `git.commit` with the same key returns the same sha. `cargo test` (harness) green.
- [ ] **Human implementer:** commit `M2.1 git.status/diff/stage/commit RPC (deterministic)`.

## Task M2.2 — Review rail UI (staging, diff, commit) + client wiring

**Files:** Modify `ide-native/src/app.rs` — add `render_review_rail`, review state, request consts.

**Interfaces:**
- Produces `ReviewRail` state and `render_review_rail(cx)`.
- Consumes `git.status`/`git.diff`/`git.stage`/`git.commit` results; new request-id consts `REQ_GIT_STATUS=12, REQ_GIT_DIFF=13, REQ_GIT_STAGE=14, REQ_GIT_COMMIT=15` (`app.rs:26-36`).

```rust
#[derive(Clone, Debug, Default)]
pub struct ReviewRail {
    pub open: bool,               // toggled from the Thread header Review button (M1.6)
    pub width: f32,               // default 340 (01 §2.5 reviewW)
    pub files: Vec<GitFile>,      // git.status
    pub diff: Option<String>,     // git.diff (selected file)
    pub selected: Option<String>, // selected file path
    pub commit_msg: String,       // commit-message input
    pub findings: Vec<ReviewFinding>, // from self.reviews (M1.1) + review lifecycle
}
#[derive(Clone, Debug)]
pub struct GitFile { pub path: String, pub added: u64, pub deleted: u64, pub staged: bool }
#[derive(Clone, Debug)]
pub struct ReviewFinding { pub severity: String, pub file: String, pub title: String }
```

Component tree (implements `01 §2.5`):
```
render_review_rail
├─ header "Environment" + source-control actions (Changes / branch / refresh)
├─ file list  (per GitFile: [x] stage checkbox · path (mono) · +added −deleted)   → git.stage on toggle
├─ "AutoCode review" findings  (from self.reviews: severity pill · file · title)   [read-only in v0]
├─ diff viewer  (selected file's git.diff, +/− prefixed mono lines colored via t.ok/t.err)
└─ footer: commit-message input (mono) + commit button
```

**Scope decision:** the mockup's footer button is a 3-state PR machine (`Commit staged & open PR → Opening PR… → PR #131 open`, `01 §2.5`). v0 ships **commit only** (real `git.commit`); **PR-open is deferred** (needs a git-host integration that does not exist — see Out of scope). The button reads "Commit staged" and, after success, shows the returned sha. Per-line diff comment threads and reviewer-feedback blocks are **deferred** (they need a review-comment store the harness lacks) — render the diff read-only.

Steps:
- [ ] Add the request consts (`REQ_GIT_STATUS=12`..`REQ_GIT_COMMIT=15`) and `ReviewRail`/`GitFile`/`ReviewFinding` types; add `review: ReviewRail` to `AutoCodeApp`.
- [ ] On opening the Review rail (header toggle from M1.6), fire `git.status` (and `git.diff` for the first/selected file). Handle the responses in `on_response` (`app.rs:606+`) by matching the new req ids and populating `self.review`.
- [ ] Wire the stage checkbox → `git.stage {path, staged}` then re-fetch `git.status`; file click → `git.diff {path}`; commit button → `git.commit {message, idempotency_key: uuid}` (generate a fresh key per press; on success clear `commit_msg`, re-fetch `git.status`, and toast "Committed {sha}").
- [ ] Populate `findings` from `self.reviews` (M1.1) so the "AutoCode review" section reflects the kernel review lifecycle already on the wire.
- [ ] Render the rail as the right-most flex child in `render_thread`'s workspace row (M1.3), width `review.width`, only when `review.open`.
- [ ] **Verify:** `cargo build`; `cargo run` in a git workspace with local changes → open Review → files list with +/− counts; stage a file; view its diff; type a message; Commit → sha toast, list refreshes. Re-pressing Commit with no new changes is a safe no-op.
- [ ] **VC:** the new git RPC tests (M2.1) gate this; UI is manual. **Human implementer:** commit `M2.2 review rail: staging + diff + commit`.

**M2 verification gate:** harness `cargo test` (incl. new git tests) green; `ide-native` `cargo build`/`cargo run` shows a working stage→diff→commit loop; approvals still route via `approval.resolve`. Do not proceed with this red.

---

# M3 — Shell chrome (titlebar, sidebar, screen registry, command palette, toasts)

**Why fourth:** structural but lower-risk than M1/M2; it reshapes navigation and adds overlays that the remaining screens hang off.

## Task M3.1 — Screen registry expansion

**Files:** Modify `ide-native/src/app.rs:62-71` (`Screen` enum), `:2525-2536` (`render_main`).

**Interfaces:** Produces the expanded `Screen` enum + dispatch.

```rust
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen { Home, Thread, Editor, Agents, Automations, Skills, Settings }
// Cloud is intentionally absent — deferred (see Out of scope).
```

Steps:
- [ ] Add `Agents` to `Screen`; add its arm to `render_main` (→ `render_agents` from M5.2). Keep the rest.
- [ ] **Verify:** `cargo build` clean.
- [ ] **Human implementer:** commit `M3.1 add Agents screen to registry`.

## Task M3.2 — Titlebar v2

**Files:** Modify `ide-native/src/app.rs:888` (`render_titlebar`); add menu/notification state.

**Interfaces:** Consumes new state `menu_open: Option<MenuId>`, `notif_open: bool`, `notifs: Vec<Notif>`; Produces the 40px titlebar of `01 §2.1`.

```rust
#[derive(Clone, Copy, PartialEq, Eq)] pub enum MenuId { File, View, Help }
#[derive(Clone, Debug)] pub struct Notif { pub kind: String, pub title: String, pub body: String, pub read: bool }
```

Layout (left→right, `01 §2.1`): sidebar toggle (Ctrl+B) · back/forward · **AutoCode** wordmark · menu bar (File/View/Help, each a `t.glass` dropdown) · draggable region with the centered **command-palette trigger** (a search pill, opens M3.4) · notifications bell (unread badge) · window min/max/close (keep the existing traffic-light dots; on Linux/X11 server-side decor still applies per `main.rs:67-69`). Retain the Glass/Mono/Warm variant pills (fold them into the View→Appearance submenu to declutter, or keep as a compact group).

Steps:
- [ ] Add `MenuId`/`Notif` + fields (`menu_open`, `notif_open`, `notifs` seeded empty). File menu: New Chat / Open Folder (existing modal) / Settings / Exit. View menu: Sidebar/Review/Explorer toggles + Appearance (variant pills). Help: static.
- [ ] Add the centered command-palette trigger pill (Ctrl+P) → sets `palette_open = true` (M3.4).
- [ ] Add the notifications bell + dropdown (`toggle_notif`, unread count from `notifs`); render empty state until a notification source exists (notifications are display-only in v0; no push channel — see Out of scope).
- [ ] **Verify:** `cargo build`; titlebar is 40px, menus open/close on click and close on outside-click, palette pill opens the palette.
- [ ] **Human implementer:** commit `M3.2 titlebar v2 (menus, palette trigger, notifications)`.

## Task M3.3 — Sidebar v2

**Files:** Modify `ide-native/src/app.rs:1056` (`render_thread_sidebar`).

**Interfaces:** Consumes `self.sessions` (`session.list`) + nav state; Produces the grouped sidebar of `01 §2.2`.

Steps:
- [ ] Restructure into: **New thread** (Ctrl+N) · **Search threads** input (existing) · primary nav list (Threads/Agents/Automations/Skills/Settings → set `self.screen`) · scroll region with **ACTIVE** (running sessions) and **RECENT** (past sessions from `session.list`) row components (status dot + title + meta + hover `⋯`). **PROJECTS/TASKS grouping is display-scaffolding only in v0** — the harness exposes sessions, not project/task groups; render ACTIVE/RECENT for real and omit PROJECTS/TASKS until a grouping RPC exists (do not fabricate groups).
- [ ] Keep the account footer chip (`render_compute_footer`, `:1219`) — static copy is fine.
- [ ] Add a right-edge drag handle to resize (`start_sidebar`, updates `dims`-seeded `sidebar_w` state), per `01 §3.14`.
- [ ] **Verify:** `cargo build`; nav switches screens (incl. Agents); Active/Recent populate from `session.list`; sidebar resizes.
- [ ] **Human implementer:** commit `M3.3 sidebar v2 (nav + active/recent + resize)`.

## Task M3.4 — Command palette overlay

**Files:** Modify `ide-native/src/app.rs` render root (`:2734-2743`, add as an overlay child); add palette state.

**Interfaces:** Produces `palette_open/palette_query/palette_idx/palette_items`; Consumes a static command registry + `fs.tree` for file mode.

```rust
#[derive(Clone)] pub struct PaletteItem { pub label: String, pub run: PaletteAction }
#[derive(Clone, Copy)] pub enum PaletteAction { Goto(Screen), OpenFolder, NewThread, ToggleReview, OpenFile /* file mode uses the query */ }
```

Steps:
- [ ] Add palette state + a centered-top modal overlay (dim backdrop `rgba(0,0,0,.34)`, `t.glass` card, `01 §2.11`): search input, item list with active-index highlight (`t.sel`), footer hints. Keyboard: ↑/↓ move `palette_idx`, Enter runs `items[idx].run`, Esc closes.
- [ ] Two modes: command (static registry: Go to Home/Thread/Editor/Agents/Automations/Skills/Settings, New thread, Open folder, Toggle review) and file (`/`-prefixed query filters `self.files` from `fs.tree`, Enter → `fs.read` + open in Editor).
- [ ] Render it as an overlay child in the top-level `render` (alongside the existing modals at `:2741-2742`).
- [ ] **Verify:** `cargo build`; Ctrl+P opens palette; typing filters; Enter navigates; Esc closes; file mode opens a file in the Editor.
- [ ] **Human implementer:** commit `M3.4 command palette overlay`.

## Task M3.5 — Toast stack

**Files:** Modify `ide-native/src/app.rs` render root; add `toasts: Vec<Toast>`.

**Interfaces:** Produces `push_toast(&mut self, msg)` + a bottom-right stack (`01 §3.13`).

Steps:
- [ ] Add `Toast { msg: String, born: Instant }` + `toasts: Vec<Toast>`; `push_toast` appends; a timer (via `cx.spawn` + executor sleep) drops toasts after ~3s. Render a bottom-right, `pointer-events: none`, `t.glass` pill stack with a check icon.
- [ ] Wire existing success moments to toasts: file saved (`REQ_FS_WRITE` response, `app.rs:750`), commit (M2.2). Replace the ad-hoc `editor_status` string where a toast is clearer.
- [ ] **Verify:** `cargo build`; saving a file / committing shows a toast that fades.
- [ ] **Human implementer:** commit `M3.5 toast stack`.

**M3 gate:** `cargo build`/`cargo test` green; `cargo run` → full nav via sidebar + palette, titlebar menus, toasts on save/commit.

---

# M4 — Editor chrome (tabs, breadcrumbs)

**Why fifth / low risk:** the editor already works (`InputState.code_editor` + line numbers + harness completion/hover, `02 §2`). v2 adds a tab bar and breadcrumbs (`01 §2.4` Editor) around the *unchanged* editor widget. Keep the working core; add chrome only.

## Task M4.1 — Multi-tab bar over the editor

**Files:** Modify `ide-native/src/app.rs:2015` (`render_editor`); add open-tabs state.

**Interfaces:** Consumes `gpui_component::TabBar` (`gpui-component-0.5.1/src/tab/`); Produces `open_tabs: Vec<OpenTab>` + `active_tab: usize`.

```rust
#[derive(Clone, Debug)] pub struct OpenTab { pub path: String, pub lang: &'static str, pub dirty: bool }
```

Steps:
- [ ] Add `open_tabs: Vec<OpenTab>` + `active_tab: usize`. Opening a file (from tree / palette) pushes-or-activates a tab; closing removes it. Today the editor holds a single `editor: Option<Entity<InputState>>` — v0 keeps **one live `InputState`** and re-`default_value`s it on tab switch (a full per-tab editor pool is deferred; note this so behavior is honest: switching tabs reloads content, unsaved edits in a non-active tab are not preserved — mark the active tab dirty and warn on switch, or keep a per-tab content cache in `OpenTab`).
- [ ] Render a `TabBar` above the editor: mono 11px labels, active tab `t.sel`, dirty dot = 7px `t.warn` circle (`01 §3.6`), close affordance per tab.
- [ ] Track dirty: compare the editor's current value to the loaded content on change; set `open_tabs[active].dirty`.
- [ ] **Verify:** `cargo build`; open two files → two tabs; switching swaps content; editing shows a dirty dot; Save clears it.
- [ ] **Human implementer:** commit `M4.1 editor tab bar`.

## Task M4.2 — Breadcrumbs

**Files:** Modify `ide-native/src/app.rs` (editor header).

**Interfaces:** Consumes `gpui_component::Breadcrumb`/`BreadcrumbItem`; Produces a path breadcrumb from `editor_path`.

Steps:
- [ ] Render a `Breadcrumb` under the tab bar: split `editor_path` on `/` into `BreadcrumbItem`s (dirs muted `t.t3`, file mono `t.t1`). Symbol-level breadcrumbs (function/class) are **deferred** — they need a document-symbol index the current `ide.symbols` (workspace-wide, not per-file-outline) does not provide cheaply; show path-only.
- [ ] **Verify:** `cargo build`; opening a nested file shows its path breadcrumb.
- [ ] **Human implementer:** commit `M4.2 editor breadcrumbs`.

## Task M4.3 — Per-hunk accept/reject banner (design-only placeholder)

**Files:** Modify `ide-native/src/app.rs` (editor header region).

**Interfaces:** Renders the `01 §2.4` inline-edit / per-hunk banner **as inert chrome** — there is no Cmd+K inline-edit RPC in v0.

Steps:
- [ ] Render the per-hunk banner shell (accept/reject-all bar) only when the editor is showing agent-proposed changes — which in v0 it never does directly, so gate it behind `false` / a `has_pending_hunks` flag that is always false, with a code comment: "inline-edit hunks require an edit-cr preview RPC (deferred, see Out of scope)". This keeps the visual slot without faking behavior.
- [ ] **Verify:** `cargo build`; banner does not appear (flag false) — the point is the render code exists and compiles for when the RPC lands.
- [ ] **Human implementer:** commit `M4.3 per-hunk banner scaffold (inert)`.

**M4 gate:** `cargo build`/`cargo test` green; editor has tabs + breadcrumbs; completion/hover still work (regression check the `ide.symbols` providers).

---

# M5 — Screen build-out (Home, Agents, Automations, Skills, Settings, overlays)

**Why last:** these depend on the shell (M3) and the shared token/component work; two need small new RPC methods.

## Task M5.1 — Home v2

**Files:** Modify `ide-native/src/app.rs:1390` (`render_home`).

**Interfaces:** Consumes `self.composer`, `self.model`, `self.sessions`; Produces the `01 §2.3` centered launch pad.

Steps:
- [ ] Restructure to a centered 820px column: hero "What are we coding next?" + subtitle · **large composer card** (`t.glass`, `t.line2`, `radius_lg`) reusing the existing `InputState` multi-line composer + toolbar (add `+`, permission pill, `@`/`/Skills`, model/mode pickers, round Send) · quick-action chips (keep the 3 `SUGGESTIONS`, `app.rs:211-215`) · **ACTIVE NOW** + **RECENT** lists from `self.sessions`.
- [ ] The `/Skills` popover consumes `skills.list` (M5.4) once available; until then keep it empty/disabled.
- [ ] **Verify:** `cargo build`; Home matches the mockup layout; sending a task opens the Thread and streams.
- [ ] **Human implementer:** commit `M5.1 Home v2 launch pad`.

## Task M5.2 — Agents grid

**Files:** Modify `ide-native/src/app.rs` (add `render_agents`).

**Interfaces:** Consumes `self.sessions` + live `on_run_state`/`self.running`/`self.usage`; Produces the `01 §2.7` grid over **local** runs. **No new RPC** — Agents is a projection of existing session + run state.

Steps:
- [ ] `render_agents`: header "{n} running" (count of active runs), a 2-col card grid where each card = session title, model (`self.model`), elapsed (from run start), status pill, current step (latest `PlanStep::Now` label if any), a **progress bar** (done/total plan steps), diff stat (from M2 `git.status` totals, if available), Pause (→ `cancel {run_id}`) / Open (→ open Thread on that session). Cloud VM agents are **out of scope** — this grid is local worktrees/runs only.
- [ ] **Verify:** `cargo build`; start a run → it appears as a running Agent card; Pause cancels it; Open jumps to the Thread.
- [ ] **Human implementer:** commit `M5.2 Agents grid over local runs`.

## Task M5.3 — Automations screen + `automations.list` RPC

**Files:** Modify `src/server.rs` (add `automations.list`); modify `ide-native/src/app.rs` (add `render_automations`, replace the `simple_screen` stub at `:2530-2532`).

**Interfaces:**
- Server: `automations.list {}` → `{automations:[{name, schedule, description, enabled, last_run?}]}` read from a workspace config file (e.g. `.autocode/automations.toml`); returns `[]` if absent. **Read-only** — the actual scheduling/trigger engine is out of scope (CLAUDE.md doesn't ship a scheduler in v0); this only *lists* configured automations.
- Client: new req const `REQ_AUTOMATIONS_LIST=18`.

Steps:
- [ ] Add `automations.list` to `dispatch()` + a handler that reads/parses `.autocode/automations.toml` (deterministic file read; no engine). Document it in `PROTOCOL.md`.
- [ ] `render_automations` per `01 §2.8`: rows with an **inert** on/off toggle (display-only — toggling would need a scheduler; render state from the file, warn that enabling is deferred), name, schedule badge (mono), description, last-run line. Expandable run history is deferred (no run store).
- [ ] **Verify:** harness `cargo test` (add a temp-file list test); `cargo build`/`run` → Automations lists file-configured entries or an empty state.
- [ ] **Human implementer:** commit `M5.3 automations.list RPC + Automations screen`.

## Task M5.4 — Skills screen + `skills.list` RPC

**Files:** Modify `src/server.rs` (add `skills.list`); modify `ide-native/src/app.rs` (add `render_skills`, replace the `simple_screen` stub at `:2533`).

**Interfaces:**
- Server: `skills.list {}` → `{skills:[{name, description, read_only:bool}]}` from `crate::skills::load_skills(&st.workspace)` + `builtin_skills()` (`src/skills.rs:61,112`; `Skill{name,description,body,read_only}`). Omit `body` from the list (fetch on demand later if a Skill editor lands).
- Client: new req const `REQ_SKILLS_LIST=16`.

Steps:
- [ ] Add `skills.list` to `dispatch()` calling `skills::load_skills` + `builtin_skills()`, mapping to `{name, description, read_only}`. Document in `PROTOCOL.md`.
- [ ] `render_skills` per `01 §2.9`: 2-col card grid, `/command` in mono accent (`t.acc`), description, meta, a Run affordance (inserts `/name` into the composer + opens Thread). New-skill / Record-&-replay / Skill-editor modals are **deferred** (skill creation needs a `skills.write` RPC — Out of scope).
- [ ] Wire the composer `/Skills` popover (Home + Thread) to `skills.list` results.
- [ ] **Verify:** harness `cargo test`; `cargo run` → Skills lists real harness skills; `/` popover shows them; against a ~14B local model, running a skill inserts the right `/name` and the agent honors it.
- [ ] **Human implementer:** commit `M5.4 skills.list RPC + Skills screen`.

## Task M5.5 — Settings editing + `config.set` RPC

**Files:** Modify `src/server.rs` (add `config.set`) and `src/config.rs` (add a serializer/writer — today `Config` is `Deserialize`-only, no save path, per `src/config.rs:56`); modify `ide-native/src/app.rs:2189` (`render_settings`).

**Interfaces:**
- Server: `config.set {model?, planner?, editor?, rounds?, sandbox?, approval?}` → `{ok:bool, summary}`; patches the workspace config file and re-loads. Only these scalar fields are settable (no policy/kernel surface). **Guard against reconnect replay** — `config.set` is idempotent by nature (last-write-wins with identical values), so no key needed, but apply on the harness side atomically (write temp + rename).
- Client: new req const `REQ_CONFIG_SET=17`.

Steps:
- [ ] Add a `Config::save(&self, workspace)` writer in `config.rs` (serialize the settable scalars to the config TOML; do not clobber unknown keys — read-modify-write the file, or add `#[derive(Serialize)]` and round-trip). Keep it deterministic and local.
- [ ] Add `config.set` to `dispatch()`: parse provided fields, load current `Config`, apply the patch, `save`, respond with the new `summary`. Document in `PROTOCOL.md`.
- [ ] Rewrite `render_settings` (`:2189`) from read-only into editable per `01 §2.10` (scope to what maps to `config.set`): **MODEL & HARNESS** (model list segmented — reuse `model.list`; reasoning/rounds), **PERMISSIONS** (sandbox/approval segmented). THEMES section drives the existing variant switch (Glass/Mono/Warm). MCP/Rules/Memories/Plan-usage sections are **deferred** (each needs its own RPC — Out of scope); render them read-only or omit. Each edit fires `config.set` and toasts on success.
- [ ] **Verify:** harness `cargo test` (temp-workspace round-trip: set → reload → assert); `cargo run` → change model/rounds/sandbox in Settings, confirm `config.get` reflects it after and the composer picks up the new default.
- [ ] **Human implementer:** commit `M5.5 config.set RPC + editable Settings`.

## Task M5.6 — Approval cards & remaining overlays polish

**Files:** Modify `ide-native/src/app.rs` (transcript approval rendering; Skill-editor / Best-of-N / Record modals as inert or deferred).

**Interfaces:** Consumes existing `ToolRow.approval`; Produces the richer approval card of `01 §3.7 isApproval`.

Steps:
- [ ] Upgrade the inline approval card (already functional via `on_approve`) to the mockup's look: warn icon, "Approval needed", command in a mono box (from the tool target/tier), Waiting/Approved/Denied pill, Allow-once (Enter) / Deny (Esc), expandable output. Keep the resolve path unchanged (`approval.resolve`).
- [ ] Best-of-N, Skill-editor, Record-&-replay modals: **deferred** (see Out of scope). Do not add stubs that imply working behavior; leave them out of the UI entirely.
- [ ] **Verify:** `cargo build`; against a ~14B local model, trigger a staged effect → the richer approval card renders and Allow/Deny resolve correctly (real `approval_decision` event returns).
- [ ] **Human implementer:** commit `M5.6 richer approval cards`.

**M5 gate:** harness `cargo test` (git + automations + skills + config round-trip) green; `ide-native` `cargo build`/`cargo run` → every screen in the M3.1 registry renders real data or an honest empty state; all mutating RPC (`git.commit`, `config.set`) is replay-safe.

---

## Verification per milestone (summary)

Every milestone's gate is: **buildable + runnable**. From `ide-native/`: `cargo build` (with the `libxkbcommon-x11` shim on Linux; **no `RUSTFLAGS`**), `cargo test` (keeps `rpc_proto` unit tests + `bridge_ws` integration test green), then `cargo run` and drive the milestone's flow by hand. Server-side RPC milestones (M2, M5.3-5.5) additionally require a harness-crate `cargo test` with a temp-workspace/temp-git integration test proving the new method's shape and (for mutations) idempotency. Milestones that change what the agent is asked to do (M1 reducer, M5.1 Home, M5.4 Skills, M5.6 approvals) must be exercised against a **~14B local model**. Applicable VC checks: **VC-AC-1** (no autocode→`auto-core` path — unchanged; every new method stays in `src/server.rs`), **VC-AC-7** (maker/checker on approvals — unchanged; `approval.resolve` path untouched). No milestone introduces a new VC-AC gate; the work is UI + additive harness RPC.

---

## Out of scope (deferred, with reasons tied to CLAUDE.md v0 exclusions)

- **Interactive terminal / PTY panel.** CLAUDE.md "What NOT to build: … PTY panel". The mockup's Terminal pane (`01 §2.7`) maps to a **read-only command-output log** (M1.4) fed by existing `tool_result` command outcomes — not a shell. No `terminal.exec` RPC.
- **Interactive Browser pane + annotation pins.** CLAUDE.md excludes "browser QA beyond read-only snapshot". The mockup's Browser pane (`01 §2.6`) with device sizes / annotate / inspect is deferred; at most a read-only snapshot later.
- **PR-open / git-host integration.** The review rail's `Commit & open PR` state machine (`01 §2.5`) needs a git-host API that does not exist in the harness. v0 ships **commit only** (M2.2); PR creation and reviewer-feedback/per-line comment threads are deferred (no review-comment store).
- **Best-of-N modal.** Parallel same-task multi-model runs (`01 §2.11`) need a multi-run orchestration surface; not core to the coding loop.
- **Cloud screen / cloud VM agents.** Cloud-hosted parallel agents (`01 §2.6`) need remote VM infra; Agents (M5.2) covers **local** runs only. Cloud is dropped from the `Screen` registry.
- **Token streaming / live typing.** `PROTOCOL.md` v0 ceiling: no `on_token`; text lands in `report.final_text` + `model_response`. No faked per-token typing (Global Constraints).
- **Inline-edit (Cmd+K) hunk apply.** Needs an `edit-cr` preview RPC; M4.3 ships the inert banner slot only.
- **Skill authoring / Record-&-replay / MCP live status / Rules / Memories / Plan-usage / Notifications push / project-task grouping.** Each needs its own harness RPC (`skills.write`, `mcp.list`, `rules.*`, `memories.*`, a scheduler, a notification channel, a grouping source) that does not exist; v0 renders honest read-only states or omits them rather than fabricating data (deterministic-first / no-fabrication constraint).
- **Frameless floating-window inset + real backdrop blur.** GPUI 0.2.2 lacks radial gradients and true `backdrop-filter`; the glass look stays approximated by layered translucency (M0.3), and the window fills the frame rather than the mockup's 20px desktop inset (X11 keeps server-side decor anyway, `main.rs:67-69`).

---

## Notes / factual corrections to 01 & 02 (do not edit those docs)

- `02 §4` / `theme.rs:212` had `TITLEBAR_H = 46.0` (a v1 value). v2 is **40px** (`01 §6.3`); M0.1 corrects it.
- `02 §2` lists the `Screen` enum without `Agents`; M3.1 adds it. Cloud is deliberately not added.
- gpui-component **0.5.1** (not 0.5 generic) provides `Theme::global_mut`, `ThemeColor` (fields verified in `src/theme/theme_color.rs`), `TabBar` (`src/tab/`), and `Breadcrumb` (`src/breadcrumb.rs`) — the M0.2/M4 tasks depend on these exact APIs.
- `Config` is `Deserialize`-only today (`src/config.rs:56`) with **no save path**; M5.5 must add one before `config.set` can persist.
