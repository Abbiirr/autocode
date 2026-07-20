# UI v2 migration plan — review findings record

Two independent review passes were run over `03-UI-V2-MIGRATION-PLAN.md` (2026-07-11) before it
was revised. Pass 1 produced 11 findings; pass 2 independently re-verified every one against the
real source (all CONFIRMED) and added 4 new findings plus a minimal-edit list. All of it has been
applied to the plan; this file is the traceability record.

---

## Pass 1 — findings

1. **BLOCKER - M2.1 git mutation RPCs bypass the effect/review model.**  
   Plan section: `Task M2.1`, direct `git.stage` / `git.commit` subprocess handlers.  
   Evidence: `CLAUDE.md:11-14`, `02-AUTOCODE-ARCHITECTURE.md:30-38`, `04-AUTOCODE-TOOL-SURFACE.md:38-39`, `07-KERNEL-API-CONTRACT.md:14-25`. Repo mutations are supposed to go through `repo-op` -> repo compiler -> repo card, with maker/checker forced for commit/push.  
   Fix: make `git.status` / `git.diff` read-only only. Defer `git.stage` / `git.commit`, or implement them as audited repo-op review objects routed through the existing effect/banding/approval/session-log path.

2. **BLOCKER - M1.1 reducer sample reads event fields that do not exist.**  
   Plan section: `Task M1.1`, `context_plan` and `model_response` arms.  
   Evidence: `auto-events/src/event.rs:112-121` defines `ContextPlan` as loaded/pinned/summarized/evicted/tokens/headroom, not `title`/`steps`; `auto-events/src/event.rs:352-365` defines `ModelRequest`/`ModelResponse` without text; text chunks are `ModelChunk` at `event.rs:357-360`, and `PROTOCOL.md:58-60` says final text lands in `on_run_state.report.final_text`.  
   Fix: redesign M1.1 around the real schema. Render `ContextPlan` as context-budget/provenance data, keep final assistant text from `on_run_state`, and only add per-turn text if you intentionally fold `model_chunk` text events.

3. **MAJOR - M1.4 terminal pane cannot show stdout/stderr from current events.**  
   Plan section: `Task M1.4`.  
   Evidence: `auto-events/src/event.rs:257-262` and `event.rs:378-381` show `ToolResult` carries only `digest` and `is_error`; current UI only updates status from `outcome.is_error` in `ide-native/src/app.rs:560-573`. No command string or output excerpt is present in the event payload.  
   Fix: either add a safe artifact-read RPC keyed by `ToolOutcomeRef.digest`, or scope Terminal v0 to command status only. Do not promise scrollback/output until the server can resolve outcome artifacts.

4. **MAJOR - M2.2 fixed git request IDs are unsafe for out-of-order diffs/stages.**  
   Plan section: `Task M2.2`, `REQ_GIT_STATUS=12` through `REQ_GIT_COMMIT=15`.  
   Evidence: current code uses dynamic IDs for `fs.read` specifically to correlate out-of-order file responses (`ide-native/src/app.rs:37-39`, `app.rs:304-314`, `app.rs:781-794`). The plan sends many `git.diff {path}` requests through one fixed ID and does not guard stale responses.  
   Fix: allocate dynamic IDs for per-path `git.diff` / `git.stage`, track `pending_git_diff: HashMap<u64, path>`, and ignore responses that do not match the currently selected path.

5. **MAJOR - mutating RPC replay hardening is incomplete and mis-scoped.**  
   Plan section: Global constraint and M2/M5 mutating RPCs.  
   Evidence: `ide-native/src/rpc.rs:60-63` says queued outbound frames survive reconnect and mutating RPCs need a per-connection generation guard. The plan calls out only `git.commit` / `config.set` and says “see M4/M6” at `03-UI-V2-MIGRATION-PLAN.md:23`, but there is no M6, and `git.stage` is also mutating.  
   Fix: add the generation guard before M2, or make all M2 mutation buttons disabled until it exists. Treat `git.stage`, `git.commit`, `config.set`, and approvals as replay-sensitive.

6. **MAJOR - M3.1 cannot build as ordered.**  
   Plan section: `Task M3.1`.  
   Evidence: current `Screen` has no `Agents` (`ide-native/src/app.rs:62-71`) and `render_main` has no `render_agents` (`app.rs:2525-2535`). M3.1 says add the `Agents` arm pointing to `render_agents`, but `render_agents` is not added until M5.2.  
   Fix: either move M5.2 before M3.1, or have M3.1 route `Agents` to a temporary `simple_screen` and replace it in M5.2.

7. **MAJOR - Editor pane reuses a screen renderer that depends on the wrong sidebar model.**  
   Plan section: `Task M1.3`, `Editor -> render_editor`.  
   Evidence: current file tree appears only when the whole app screen is `Editor` (`ide-native/src/app.rs:1023-1028`); `render_editor` itself renders only the editor body/empty state (`app.rs:2015-2147`). In Thread, the global sidebar remains thread navigation, so the editor pane has no explorer despite the mockup requiring one (`01-MOCKUP-ANALYSIS.md:155-156`).  
   Fix: extract an editor-pane renderer that includes its own file rail, or explicitly defer the file rail inside Thread and update the mockup coverage notes.

8. **MAJOR - M5.2 Agents grid over “all running tasks” has no state model.**  
   Plan section: `Task M5.2`.  
   Evidence: UI prevents a second run while `self.running` is true (`ide-native/src/app.rs:369-372`), and app state holds only one `run_id` / `run_session` (`app.rs:176-179`). `SessionInfo` has no running/model/progress fields (`app.rs:115-121`).  
   Fix: either scope Agents to one current run card, or first introduce `active_runs: HashMap<run_id, ...>` and remove the single-run UI assumption.

9. **MAJOR - gpui-component root API names are wrong for TabBar/Breadcrumb.**  
   Plan sections: `Task M4.1`, `Task M4.2`, note at line 680.  
   Evidence: `gpui-component` exposes modules in `lib.rs:25` and `lib.rs:61`, but only re-exports `theme::*` at `lib.rs:87`. `TabBar` is under `gpui_component::tab` (`tab/mod.rs:1-5`, `tab/tab_bar.rs:14-16`); `Breadcrumb` / `BreadcrumbItem` are under `gpui_component::breadcrumb` (`breadcrumb.rs:11-20`).  
   Fix: update the plan to use `gpui_component::tab::{Tab, TabBar}` and `gpui_component::breadcrumb::{Breadcrumb, BreadcrumbItem}`.

10. **MINOR - M5.4 will duplicate built-in skills.**  
    Plan section: `Task M5.4`, server interface.  
    Evidence: `skills::load_skills` already starts with `builtin_skills()` and overlays global/project skills (`src/skills.rs:111-118`). The plan says call `load_skills(&st.workspace)` plus `builtin_skills()` (`03-UI-V2-MIGRATION-PLAN.md:615`).  
    Fix: call only `skills::load_skills(&st.workspace)`.

11. **MINOR - several referenced anchors/names are stale.**  
    Plan sections: `Task M2.2`, `Task M3.5`.  
    Evidence: there is no `on_response`; responses are handled in `on_client_msg` starting at `ide-native/src/app.rs:591`. The successful `REQ_FS_WRITE` response is at `app.rs:765-772`, while `app.rs:750` is the save-error branch.  
    Fix: rename these anchors to the current function/lines so implementers patch the right code.

**Verdict:** not executable as written. The plan has accurate current-state anchors in many places, and the `on_approve` bug at `ide-native/src/app.rs:408-420` is real, but M2’s mutation design violates the harness authority model, and M1’s reducer/terminal tasks depend on event fields that are not on the wire. Those must be corrected before implementation starts.
---

## Pass 2 — adjudication + new findings

Read-only pass completed. I did not write files and did not run any git command.

**Adjudication Table**
1. **CONFIRMED** — M2.1 adds direct `git.stage` / `git.commit` server handlers and says “no kernel involvement” ([03-UI-V2-MIGRATION-PLAN.md](/home/bs01763/projects/ai/harnesses/auto-code/docs/plans/ui-v2/03-UI-V2-MIGRATION-PLAN.md:353), [line 358](/home/bs01763/projects/ai/harnesses/auto-code/docs/plans/ui-v2/03-UI-V2-MIGRATION-PLAN.md:358)). The contract says effects must be declared/banded and repo mutations go through `repo-op` / repo cards with maker/checker for commit/push ([07-KERNEL-API-CONTRACT.md](/home/bs01763/projects/ai/harnesses/auto-code/07-KERNEL-API-CONTRACT.md:14), [line 20](/home/bs01763/projects/ai/harnesses/auto-code/07-KERNEL-API-CONTRACT.md:20), [04-AUTOCODE-TOOL-SURFACE.md](/home/bs01763/projects/ai/harnesses/auto-code/04-AUTOCODE-TOOL-SURFACE.md:39)).

2. **CONFIRMED** — The plan reads `context_plan.steps/title` and `model_response.text` ([03 plan](/home/bs01763/projects/ai/harnesses/auto-code/docs/plans/ui-v2/03-UI-V2-MIGRATION-PLAN.md:173), [line 196](/home/bs01763/projects/ai/harnesses/auto-code/docs/plans/ui-v2/03-UI-V2-MIGRATION-PLAN.md:196)). Actual `ContextPlan` has `loaded/pinned/summarized/evicted/tokens_by_class/headroom/cache_hit_estimate`; `ModelResponse` has only `correlation_id/finish/usage`; text chunks are `ModelChunk` deltas ([event.rs](/home/bs01763/projects/ai/auto-harness/crates/auto-events/src/event.rs:112), [line 357](/home/bs01763/projects/ai/auto-harness/crates/auto-events/src/event.rs:357), [line 361](/home/bs01763/projects/ai/auto-harness/crates/auto-events/src/event.rs:361)). Current agent puts final text only in `report.final_text` ([agent.rs](/home/bs01763/projects/ai/harnesses/auto-code/src/agent.rs:292), [server.rs](/home/bs01763/projects/ai/harnesses/auto-code/src/server.rs:454)).

3. **CONFIRMED** — `ToolResult` carries only `digest` and `is_error` ([event.rs](/home/bs01763/projects/ai/auto-harness/crates/auto-events/src/event.rs:257), [line 378](/home/bs01763/projects/ai/auto-harness/crates/auto-events/src/event.rs:378)). The current app only flips status from `outcome.is_error` ([app.rs](/home/bs01763/projects/ai/harnesses/auto-code/ide-native/src/app.rs:560)). The agent hashes the command output into the digest but does not expose an artifact-read path ([agent.rs](/home/bs01763/projects/ai/harnesses/auto-code/src/agent.rs:327)).

4. **CONFIRMED** — Existing `fs.read` uses dynamic IDs plus `pending_reads` / `wanted_path` because responses can arrive out of order ([app.rs](/home/bs01763/projects/ai/harnesses/auto-code/ide-native/src/app.rs:37), [line 304](/home/bs01763/projects/ai/harnesses/auto-code/ide-native/src/app.rs:304), [line 781](/home/bs01763/projects/ai/harnesses/auto-code/ide-native/src/app.rs:781)). M2.2 proposes one fixed `REQ_GIT_DIFF=13` and no pending path guard ([03 plan](/home/bs01763/projects/ai/harnesses/auto-code/docs/plans/ui-v2/03-UI-V2-MIGRATION-PLAN.md:390), [line 423](/home/bs01763/projects/ai/harnesses/auto-code/docs/plans/ui-v2/03-UI-V2-MIGRATION-PLAN.md:423)).

5. **CONFIRMED** — The plan’s reconnect warning names only `git.commit` / `config.set` and even points to non-existent “M6” ([03 plan](/home/bs01763/projects/ai/harnesses/auto-code/docs/plans/ui-v2/03-UI-V2-MIGRATION-PLAN.md:23)). M2.1 incorrectly says only `git.commit` mutates, but `git.stage` runs `git add` / `git reset` ([03 plan](/home/bs01763/projects/ai/harnesses/auto-code/docs/plans/ui-v2/03-UI-V2-MIGRATION-PLAN.md:355), [line 359](/home/bs01763/projects/ai/harnesses/auto-code/docs/plans/ui-v2/03-UI-V2-MIGRATION-PLAN.md:359)). `rpc.rs` explicitly says mutating RPCs / approvals need a per-connection generation guard ([rpc.rs](/home/bs01763/projects/ai/harnesses/auto-code/ide-native/src/rpc.rs:60)).

6. **CONFIRMED** — Current `Screen` has no `Agents` ([app.rs](/home/bs01763/projects/ai/harnesses/auto-code/ide-native/src/app.rs:62)); `render_main` has no `render_agents` arm/function ([app.rs](/home/bs01763/projects/ai/harnesses/auto-code/ide-native/src/app.rs:2525)). M3.1 says to route to `render_agents`, which is not added until M5.2 ([03 plan](/home/bs01763/projects/ai/harnesses/auto-code/docs/plans/ui-v2/03-UI-V2-MIGRATION-PLAN.md:451), [line 587](/home/bs01763/projects/ai/harnesses/auto-code/docs/plans/ui-v2/03-UI-V2-MIGRATION-PLAN.md:587)).

7. **CONFIRMED** — File tree is only selected by global `Screen::Editor` in `render_sidebar` ([app.rs](/home/bs01763/projects/ai/harnesses/auto-code/ide-native/src/app.rs:1022)); `render_editor` itself renders editor body/status only ([app.rs](/home/bs01763/projects/ai/harnesses/auto-code/ide-native/src/app.rs:2015)). The mockup expects a file rail inside the Thread editor pane ([01-MOCKUP-ANALYSIS.md](/home/bs01763/projects/ai/harnesses/auto-code/docs/plans/ui-v2/01-MOCKUP-ANALYSIS.md:156)).

8. **CONFIRMED** — UI blocks a second run while `self.running` is true ([app.rs](/home/bs01763/projects/ai/harnesses/auto-code/ide-native/src/app.rs:368)); state has one `run_session` / `run_id` ([app.rs](/home/bs01763/projects/ai/harnesses/auto-code/ide-native/src/app.rs:174)); `SessionInfo` has only `id/label/events` ([app.rs](/home/bs01763/projects/ai/harnesses/auto-code/ide-native/src/app.rs:115)). M5.2 promises a grid of active runs with model/progress/cancel ([03 plan](/home/bs01763/projects/ai/harnesses/auto-code/docs/plans/ui-v2/03-UI-V2-MIGRATION-PLAN.md:589)).

9. **CONFIRMED** — `gpui-component` exposes `tab` and `breadcrumb` modules, but root only re-exports `theme::*`; `TabBar` is under `gpui_component::tab`, `Breadcrumb` under `gpui_component::breadcrumb` ([lib.rs](/home/bs01763/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/gpui-component-0.5.1/src/lib.rs:25), [line 61](/home/bs01763/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/gpui-component-0.5.1/src/lib.rs:61), [line 87](/home/bs01763/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/gpui-component-0.5.1/src/lib.rs:87); [tab_bar.rs](/home/bs01763/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/gpui-component-0.5.1/src/tab/tab_bar.rs:14); [breadcrumb.rs](/home/bs01763/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/gpui-component-0.5.1/src/breadcrumb.rs:11)).

10. **CONFIRMED** — `load_skills` already starts with `builtin_skills()` and overlays global/project skills ([skills.rs](/home/bs01763/projects/ai/harnesses/auto-code/src/skills.rs:111)). M5.4 says to call `load_skills` plus `builtin_skills()` ([03 plan](/home/bs01763/projects/ai/harnesses/auto-code/docs/plans/ui-v2/03-UI-V2-MIGRATION-PLAN.md:615), [line 619](/home/bs01763/projects/ai/harnesses/auto-code/docs/plans/ui-v2/03-UI-V2-MIGRATION-PLAN.md:619)).

11. **CONFIRMED** — There is no `on_response`; response handling is in `on_client_msg` ([app.rs](/home/bs01763/projects/ai/harnesses/auto-code/ide-native/src/app.rs:591)). The `REQ_FS_WRITE` success branch is lines 765-772, while 750 is the save-error branch ([app.rs](/home/bs01763/projects/ai/harnesses/auto-code/ide-native/src/app.rs:750), [line 765](/home/bs01763/projects/ai/harnesses/auto-code/ide-native/src/app.rs:765)).

**New Findings**
- **BLOCKER — `config.set` repeats the same authority-model bypass as git.** M5.5 proposes a direct `config.set` file mutation in `src/server.rs` / `src/config.rs` ([03 plan](/home/bs01763/projects/ai/harnesses/auto-code/docs/plans/ui-v2/03-UI-V2-MIGRATION-PLAN.md:630), [line 635](/home/bs01763/projects/ai/harnesses/auto-code/docs/plans/ui-v2/03-UI-V2-MIGRATION-PLAN.md:635)). The kernel contract has a closed `config.mutate` effect class and says tools touch the world only through brokered effects ([07-KERNEL-API-CONTRACT.md](/home/bs01763/projects/ai/harnesses/auto-code/07-KERNEL-API-CONTRACT.md:12), [line 24](/home/bs01763/projects/ai/harnesses/auto-code/07-KERNEL-API-CONTRACT.md:24)). Either defer editable Settings or route it through an audited config-mutation review/event path.

- **MAJOR — Theme bridging is only a direct color overwrite, not a stable gpui-component theme integration.** The plan mutates `Theme::global_mut(cx).colors` directly ([03 plan](/home/bs01763/projects/ai/harnesses/auto-code/docs/plans/ui-v2/03-UI-V2-MIGRATION-PLAN.md:70), [line 80](/home/bs01763/projects/ai/harnesses/auto-code/docs/plans/ui-v2/03-UI-V2-MIGRATION-PLAN.md:80)). gpui-component initializes a registry and calls `Theme::sync_system_appearance`, which calls `Theme::change`; `Theme::change` applies registry configs back into colors/highlight theme ([lib.rs](/home/bs01763/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/gpui-component-0.5.1/src/lib.rs:97); [theme/mod.rs](/home/bs01763/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/gpui-component-0.5.1/src/theme/mod.rs:21), [line 149](/home/bs01763/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/gpui-component-0.5.1/src/theme/mod.rs:149); [schema.rs](/home/bs01763/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/gpui-component-0.5.1/src/theme/schema.rs:645)). The plan should either install/update a real `ThemeConfig` or explicitly state the bridge must be re-applied after any gpui-component theme change.

- **MAJOR — Live stream gap recovery is not implemented before adding denser event folding.** The server says a lagged broadcast client should catch up via `session.events(from_seq)` ([server.rs](/home/bs01763/projects/ai/harnesses/auto-code/src/server.rs:338); [auto-session store.rs](/home/bs01763/projects/ai/auto-harness/crates/auto-session/src/store.rs:300)). The native client only drops duplicate/older seqs and never detects `seq > last + 1` to fetch the gap ([app.rs](/home/bs01763/projects/ai/harnesses/auto-code/ide-native/src/app.rs:822)). Add gap detection before folding high-frequency events.

- **MAJOR — `to_srv` drops outbound requests silently enough that M2/M5 controls can lie.** The channel is bounded at 256 ([main.rs](/home/bs01763/projects/ai/harnesses/auto-code/ide-native/src/main.rs:26)), and `send_params` only logs and returns false on overflow ([app.rs](/home/bs01763/projects/ai/harnesses/auto-code/ide-native/src/app.rs:292)). M2/M5 add click-driven diff/stage/config request bursts; the plan needs pending state, coalescing/debounce, disabled controls while pending, and user-visible failure when enqueue fails.

No new blocker found for `InputState::code_editor` itself: it exists and current code already uses it correctly ([input/state.rs](/home/bs01763/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/gpui-component-0.5.1/src/input/state.rs:452); [app.rs](/home/bs01763/projects/ai/harnesses/auto-code/ide-native/src/app.rs:2673)).

**Minimal Plan Edits**
1. Make M2 read-only for now: keep only `git.status` / `git.diff`; defer `git.stage` / `git.commit` until they are repo-op review objects with effect/banding/session-log evidence and replay guards.

2. Rewrite M1.1 around the real event schema: `context_plan` as context-budget/provenance, `usage_cost` as usage, final assistant text only from `on_run_state.report.final_text`; do not read `model_response.text`.

3. Scope M1.4 Terminal v0 to command status only, or add a real artifact-read RPC keyed by `ToolOutcomeRef.digest`.

4. Add dynamic request IDs and stale-response guards for per-path git diff/stage-like operations.

5. Move `render_agents` before M3.1, or make M3.1 route `Agents` to `simple_screen` until M5.2.

6. Either add an editor-pane file rail inside Thread or explicitly defer that mockup requirement.

7. Rework M5.2 as a single current-run card unless `active_runs` state and server/UI run metadata are added.

8. Fix gpui-component imports and theme bridging details; use module imports and account for `Theme::change` overwriting direct color mutations.

9. Defer `config.set` or implement it as an audited `config.mutate` review/effect path with replay hardening.

10. Add live event gap catch-up and outbound backpressure handling before folding denser streams or adding rapid UI controls.