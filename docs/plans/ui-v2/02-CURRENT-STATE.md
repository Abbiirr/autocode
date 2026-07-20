# AutoCode UI — Current-State Audit

Scope: the working product UI is the native GPUI desktop app in `ide-native/`
(binary `autocode-ide`). It links the `autocode` harness library (root crate,
`src/`), runs the harness WS server in-process, and talks to it as a WebSocket
JSON-RPC client per `IDE/PROTOCOL.md`. The old browser IDE in `IDE/` (Vite+TS)
is deprecated; only its protocol doc is still authoritative for the wire format.

All paths absolute. All line references against the tree as of this audit.

---

## 1. App architecture

### Crate layout (`ide-native/`)
- Standalone crate, deliberately **not** a Cargo workspace member. Root
  `Cargo.toml` is a single package `autocode` with no `[workspace]` table
  (`/home/bs01763/projects/ai/harnesses/auto-code/Cargo.toml:1-10`); `ide-native`
  has its own `Cargo.lock` and depends on the harness only via its public lib:
  `autocode = { path = ".." }` (`ide-native/Cargo.toml:27`). This preserves
  VC-AC-1 (no autocode→`auto-core` path) and keeps harness build resolution
  untouched (`ide-native/Cargo.toml:1-7` comment).
- Source files (`ide-native/src/`, `wc -l`):
  - `app.rs` (2783) — the entire application shell: all screens, sidebar,
    titlebar, state, and the kernel-event reducer.
  - `main.rs` (88) — window bootstrap + Tokio↔GPUI channel wiring.
  - `bridge.rs` (133) — spawns `serve()` + WS client on a dedicated runtime.
  - `rpc.rs` (137) — WebSocket JSON-RPC client run-loop.
  - `rpc_proto.rs` (148) — JSON-RPC 2.0 framing + inbound classification (unit-tested).
  - `intellisense.rs` (207) — editor completion/hover over `ide.symbols`.
  - `theme.rs` (216) — design tokens (Glass/Mono/Warm) ported from the mockup.
  - `build.rs` (22, crate root) — optional `libxkbcommon-x11.so` shim link path.

### Entry point / GPUI boot (`main.rs`)
- `main()` creates two **bounded** `flume` channels across the Tokio↔GPUI boundary:
  `to_ui` (`ClientMsg`, cap 1024) and `to_srv` (`String` request frames, cap 256)
  (`main.rs:27-28`). Bounded on purpose so an event burst or stalled UI applies
  backpressure instead of unbounded growth.
- Workspace = process CWD (`main.rs:31-37`); project name = the dir's file name.
- `bridge::spawn(...)` is called **before** the GPUI app runs (`main.rs:41-50`);
  the returned `Bridge` is kept alive for process lifetime as `_bridge`.
- `Application::new().run(...)` then `gpui_component::init(cx)` (`main.rs:52-54`),
  opens one window at fixed bounds 1440×900 (`main.rs:61-64`) with
  `TitlebarOptions { appears_transparent: true }` and `app_id "dev.autocode.ide"`
  (`main.rs:70-76`) — client-side decorations so the app draws its own glass
  titlebar (honoured on Wayland/macOS/Windows; X11 WMs keep server-side decor —
  `main.rs:67-69`).
- Root view is `Root::new(AutoCodeApp::new(...))` inside `cx.open_window`
  (`main.rs:78-86`).

### In-process harness server (`bridge.rs`)
- `serve()` binds a **fixed** port and reuses that value for its WS origin check,
  so port 0 is not usable. `pick_free_port()` binds `127.0.0.1:0`, reads the
  assigned port, drops the listener, and hands the concrete port to `serve()`
  (`bridge.rs:44-51`, `64-70`). There is a documented tiny TOCTOU window between
  probe and re-bind; loopback-only, absorbed by the client's connect-with-backoff
  (`bridge.rs:11-19`).
- Runs on a **dedicated multi-thread Tokio runtime** in its own OS thread named
  `autocode-harness` (`bridge.rs:74-88`). Inside `rt.block_on`: `serve()` is
  spawned as a background task; `rpc::run(...)` (the client) runs to completion;
  then `server.abort()` (`bridge.rs:89-103`).
- `ide_dist` is intentionally a nonexistent path
  (`.autocode-ide-no-static-bundle`) — the native app serves no static bundle,
  and `ServeDir` 404s for `/` while `/ws` stays live (`bridge.rs:71-72`, verified
  by the `bridge_ws` integration test).
- No graceful shutdown: on window close the process exits and the OS reclaims the
  port/threads (`bridge.rs:31-34`).

### WS JSON-RPC client (`rpc.rs`)
- `ClientMsg` = `Connected` / `Disconnected(String)` / `Frame(Inbound)`
  (`rpc.rs:20-29`).
- `connect()` retries up to 40× at 100 ms so a just-spawned `serve()` has time to
  bind (`rpc.rs:33-44`).
- `run()` is a reconnect loop: connect → split socket → push `Connected` →
  spawn a **reader task** (forwards text frames via `to_ui.send_async().await`,
  ignores ping/binary, signals writer on close via a oneshot) → run a **writer
  loop** (`tokio::select!` `biased`, checks `stop_rx` before dequeuing so no frame
  is pulled for a dead socket) (`rpc.rs:64-137`).
- **Backpressure:** `to_ui` is bounded + drained on the GPUI executor; a stalled
  UI stops the socket being read and TCP backpressure propagates to the harness
  (`rpc.rs:46-63` doc).
- **Known reconnect gotcha (deferred):** queued outbound frames survive a
  reconnect and re-flush; safe for idempotent startup calls but mutating RPCs /
  approvals need a per-connection generation guard (`rpc.rs:59-63`).

### JSON-RPC framing (`rpc_proto.rs`)
- `request(id, method, params)` builds a frame (`rpc_proto.rs:16-24`).
- `parse()` classifies into `Response { id, result, error }` /
  `Notification { method, params }` / `Unknown` (`rpc_proto.rs:26-93`). Accepts
  both `u64` and `i64` ids for correlation robustness. `RpcError` + named reserved
  codes `-32090/-32091/-32092` (`rpc_proto.rs:45-58`). Unit-tested (`rpc_proto.rs:95-148`).

### Tokio↔GPUI bridge
- The GPUI side drains `to_ui` inside `AutoCodeApp::new` via `cx.spawn` +
  `recv_async().await`, calling `app.on_client_msg(...)` under `view.update`
  (`app.rs:229-241`). All GPUI mutation happens on the GPUI executor; Tokio never
  touches views. Outbound: the UI `try_send`s request frames into `to_srv`
  (`app.rs:288-302`); a full queue logs + drops (non-blocking).

---

## 2. Implemented screens / views

Screen enum: `Home, Thread, Editor, Automations, Skills, Settings`
(`app.rs:62-71`). Dispatch in `render_main` (`app.rs:2525-2536`). The top-level
`render` composes a desktop layer (base + corner glows) behind a translucent
window body = titlebar + (sidebar | main), plus two modal overlays
(`app.rs:2665-2743`).

| Screen / view | Render fn | Real vs stub | State held |
|---|---|---|---|
| **Titlebar** | `render_titlebar` (`app.rs:888`) | Real. Traffic-light dots, project name, Home/Editor tabs, **Glass/Mono/Warm** variant pills, a connection dot (`render_conn_dot`, `app.rs:1002`). | `variant`, `screen`, `conn` |
| **Thread nav sidebar** | `render_thread_sidebar` (`app.rs:1056`) | Real. New-thread, search box, nav items Threads/Automations/Skills/Settings, Active/Recent session lists (from `session.list`), compute footer (`render_compute_footer`, `app.rs:1219`, static copy). | `sessions`, `search_query`, `running` |
| **File-tree EXPLORER** | `render_file_tree_sidebar` (`app.rs:1248`) | Real. Nested dir tree built from flat `fs.tree` relpaths (`build_tree`/`flatten`, `app.rs:2589-2622`); expand/collapse; click file → `fs.read`. Swaps in only on the Editor screen (`render_sidebar`, `app.rs:1023-1032`). | `files`, `expanded_dirs` |
| **Home** | `render_home` (`app.rs:1390`) | Real. "What are we coding next?" composer (multi-line `InputState`), attach/Skills/mode/model pills, 3 hardcoded suggestion chips (`SUGGESTIONS`, `app.rs:211-215`), Recent-threads cards → open past session. | `composer`, `model`, `models`, `sessions` |
| **Thread** | `render_thread` (`app.rs:1837`) | Real. Agent transcript: user rows, assistant rows (+metrics), tool-activity rows with inline **approval cards** (Allow once / Deny → `approval.resolve`); composer bar (`render_composer_bar`, `app.rs:1968`); Stop/Cancel. Read-only when replaying a past session (`viewing_past`). | `transcript`, `running`, `run_id`, `run_session`, `viewing_past`, `last_seq` |
| **Editor** | `render_editor` (`app.rs:2015`) | Real editor, partial chrome. `gpui-component` `InputState::code_editor(lang)` + line numbers + harness completion/hover providers (`app.rs:2671-2688`); **single** tab (no multi-tab/breadcrumbs); Save → `fs.write`; Problems panel + status bar from `ide.diagnostics`. Empty state "Select a file". | `editor`, `editor_path`, `editor_lang`, `diagnostics`, `editor_status` |
| **Settings** | `render_settings` (`app.rs:2189`) | Real (read-only). Live `config.get` values: Model/Planner/Editor/Rounds/Sandbox/Approval as a static list. No editing controls. | `config` |
| **Automations** | `simple_screen(...)` (`app.rs:2530-2532`) | **Stub.** Title + "No automations yet" empty card. No backing RPC. | none |
| **Skills** | `simple_screen(...)` (`app.rs:2533`) | **Stub.** Title + "Skills surface from the harness" empty card. No backing RPC. | none |
| **Open-Folder modal** | `render_open_folder_modal` (`app.rs:2241`) | Real. Type an absolute path → relaunch this binary rooted there. | `open_folder`, `show_open_folder`, `open_folder_error` |
| **Project picker** | `render_project_picker` (`app.rs:2348`) | Real. Current project / recent projects / pick a folder; recents persist to `~/.autocode-ide/recent-projects` (`app.rs:2544-2572`). | `recent_projects`, `show_project_picker` |

**No dedicated Review/PR screen exists** — approvals are inline cards in the
Thread only. The Review/PR rail, plan-checklist card, tool-row diff/terminal
bodies, multi-tab/breadcrumbs, and inline diagnostic squiggles are called out as
not-yet-built in `ide-native/README.md:88-91`.

### Event reducer
`apply_event` (`app.rs:512-588`) folds kernel envelope `kind` objects into
transcript rows; handles `tool_call`, `effect_classified` (reads
`band.band == "staged-for-review"` → stages an approval card), `tool_result`,
`approval_decision`, `error`. Shared by the live `on_event` path
(`on_notification`, `app.rs:816-885`) and `session.events` replay
(`app.rs:721-738`). Notable: it does **not** render `turn_started`,
`model_request`, `model_response`, `usage_cost`, `review_proposed`,
`review_transition`, `context_plan`, `turn_completed` — assistant text comes only
from `on_run_state.report.final_text` (v0 ceiling, no token streaming).

---

## 3. Harness protocol surface

Wire contract: `IDE/PROTOCOL.md`. Server dispatch: `src/server.rs`
`dispatch()` (`server.rs:143-277`), served at `/ws` by `serve()`
(`server.rs:37-57`).

### Client → server RPC methods (all 12)
| Method | Params | Result | Server | UI uses? |
|---|---|---|---|---|
| `chat` | `{text, model?, profile?, rounds?}` | `{run_id, session_id}` | `server.rs:151,280-384` | ✅ `send_chat` (`app.rs`, `REQ_CHAT`) |
| `cancel` | `{run_id}` | `{cancelled}` (+ synth `on_run_state` cancelled) | `server.rs:152-167` | ✅ Stop button (`REQ_CANCEL`) |
| `session.list` | `{}` | `{sessions:[{id,events,chain_ok,label}]}` | `server.rs:169-186` | ✅ sidebar (`REQ_SESSION_LIST`) |
| `session.events` | `{session_id, from_seq?}` | `{events:[envelope…]}` | `server.rs:187-207` | ✅ replay (`REQ_SESSION_EVENTS`) |
| `model.list` | `{}` | `{models:[…]}` (LiteLLM) | `server.rs:208-217` | ✅ model picker (`REQ_MODEL_LIST`) |
| `config.get` | `{}` | `{summary,model,planner,editor,sandbox,approval,rounds}` | `server.rs:218-233` | ✅ Settings + composer seed (`REQ_CONFIG_GET`) |
| `fs.tree` | `{}` | `{files:[relpath…]}` (walk, cap 4000) | `server.rs:234-237` | ✅ EXPLORER (`REQ_FS_TREE`) |
| `fs.read` | `{path}` | `{content}` | `server.rs:238-244` | ✅ open file (dynamic ids 100+) |
| `fs.write` | `{path, content}` | `{written, bytes}` | `server.rs:245-261` | ✅ Save (`REQ_FS_WRITE`) |
| `ide.symbols` | `{prefix?, limit?}` | `{symbols:[{name,kind,path,line}]}` | `server.rs:262-269` | ✅ go-to-symbol + editor completion/hover |
| `ide.diagnostics` | `{path}` | `{diagnostics:[{line,severity,message}]}` (pyflakes for `.py`, else empty) | `server.rs:270-273` | ✅ Problems panel (`REQ_DIAGNOSTICS`) |
| `approval.resolve` | `{session_id, review_id, call_id, decision}` | `{decision}` or `-32090` | `server.rs:274,386-452` | ✅ approval card (`REQ_APPROVE`) |

Unknown method → `-32601` (`server.rs:275`). Reserved errors: `-32090`
self-approval refused, `-32091` path outside workspace, `-32092` unknown
run/session (`server.rs:26-28`).

### Server → client notifications (both)
| Method | Params | UI uses? |
|---|---|---|
| `on_event` | `{session_id, seq, envelope}` — verbatim kernel `EventEnvelope` | ✅ but only 5 of ~14 event types are folded into rows |
| `on_run_state` | `{run_id, session_id, state, report?}` | ✅ drives running flag + final assistant text/metrics |

### Available-but-underused surface
- **All 12 RPC methods are wired** by the native UI. The gap is *event coverage*,
  not method coverage: `on_event` carries `turn_started`, `model_request`,
  `model_response`, `usage_cost`, `review_proposed`, `review_transition`,
  `context_plan`, `turn_completed` (per `PROTOCOL.md:44-49`) that the reducer
  currently drops (`app.rs:516-587`).
- `report` fields `finished`, `tool_calls`, `edits`, `commands`, `events` exist
  (`server.rs:454-469`) but only `rounds/tokens/wall_ms/chain_ok/final_text` are
  surfaced (`app.rs:849-878`).
- `approval.resolve` accepts a `review_id` param in the doc, but the server
  derives everything from `call_id` and ignores client-supplied maker/review_id
  (`server.rs:410-437`); the UI sends only `session_id/call_id/decision`
  (`app.rs:408-420`).

---

## 4. Styling / theming today

- **Custom token struct, not gpui-component's theme.** `theme::Theme`
  (`theme.rs:16-62`) is a plain struct of `Rgba`/`Hsla` tokens ported 1:1 from the
  mockup CSS vars, with three variants `dark()`/`mono()`/`warm()`
  (`theme.rs:64-185`) selected by `Theme::variant(i)` (`theme.rs:177-185`). Views
  read `self.theme` and call GPUI style setters directly (`div().bg(t.win)`, etc.).
- **Variant switch is shell-only.** Clicking a titlebar pill sets
  `self.theme = Theme::variant(i)` (`app.rs:906`) — it does **not** update
  gpui-component's global `Theme`. Consequence: the code editor widget
  (`InputState`) is themed by `gpui_component::init(cx)`'s default
  (`main.rs:54`), independent of the shell palette. The syntax tokens defined in
  `theme.rs` (`c_kw/c_ty/c_fn/c_st/c_nu/c_cm/c_pn/c_gh`, `theme.rs:49-58`) are
  **defined but unused** — grep shows zero `c_*` references in `app.rs`. Editor
  syntax colors come from gpui-component, not from these tokens.
- **Geometry:** `dims` module — `RADIUS 10`, `RADIUS_LG 16`, `WINDOW_INSET 20`,
  `TITLEBAR_H 46`, `SIDEBAR_W 242`, `FILE_RAIL_W 196` (`theme.rs:206-216`). Per-
  variant radii also live on the theme (`radius`, `radius_lg`).
- **Fonts:** no explicit font-family setup found — relies on GPUI/gpui-component
  default font stack. Type is expressed only via GPUI helpers (`text_2xl`,
  `text_xs`, `font_weight`).
- **"Glass" treatment:** approximated, not real backdrop-blur. The window body is
  painted at 82%-opaque `win` over a `desk` base with two large soft
  linear-gradient corner glows (`desk_glows`, `app.rs:2746-2782`); ~18% of the
  desk bleeds through to read as glass (`app.rs:2711-2740`). GPUI 0.2.2 has no
  radial gradient / blur, so linear gradients stand in (`app.rs:2746-2747`
  comment; design decision in `theme.rs:4-10`). Mono variant returns no glow
  (`app.rs:2753`).

---

## 5. Constraints & gotchas (for a UI overhaul)

1. **Kernel invariants (CLAUDE.md) — the hard ceiling.** The UI must never bypass
   typed proposals/effects: it may only drive the harness through the WS RPC
   surface. Approvals must route through `approval.resolve` → `review::resolve`
   (maker fixed `agent`, checker fixed `user:ide`, server derives command from the
   hash-chained log by `call_id`; self-approval → `-32090`) — the WS layer **is**
   the maker/checker authority boundary (`server.rs:386-452`,
   `PROTOCOL.md:10-14`). New UI features may add *harness* RPC methods (autocode is
   ours) but must never reach into `auto-core` or fabricate a "tests passed"
   claim without a real event.
2. **`serve()` port/origin coupling.** Fixed port reused for the WS same-origin
   check, so port-0 is impossible; the UI must pre-probe a free port
   (`pick_free_port`) — leaving a TOCTOU window absorbed only by connect-backoff
   (`bridge.rs:11-19,44-70`). Any origin the WS client presents must satisfy
   `is_local_origin(origin, port)` — 127.0.0.1/localhost/[::1] on that exact port
   (`server.rs:64-91`). No graceful shutdown handle exists; the clean fix is an
   additive kernel `serve_on(listener, …)` (spec-amend, not a reach-in).
3. **gpui-component API limits + theme split.** The editor is `gpui-component 0.5`
   `InputState`; it themes from gpui-component's global `Theme`, which the shell's
   variant switch does not touch — so a redesign must decide whether to bridge the
   custom palette onto gpui-component's `Theme` or keep two systems. Single-tab
   editor only; no multi-tab/breadcrumbs/diff/inline-squiggle primitives today.
   GPUI 0.2.2 lacks radial gradient / true backdrop-blur, so "glass" is faked.
4. **Standalone crate, no workspace.** `ide-native` depends on `autocode` by path
   with its own `Cargo.lock`; adding a `[workspace]` would change harness
   resolution/feature-unification (`ide-native/Cargo.toml:1-27`). Also a Linux
   build shim: GPUI links `-lxkbcommon-x11`; `build.rs` adds
   `~/.local/lib/libxkbcommon-x11.so` to the search path when the `-dev` symlink is
   missing (`ide-native/build.rs`, `README.md:34-49`).
5. **v0 protocol ceilings.** No token streaming (`on_token`): assistant text only
   lands in `on_run_state.report.final_text` (`PROTOCOL.md:56-60`), so no live
   typing effect without a gateway/SSE upgrade. Backpressure is real (bounded
   channels) — a redesign that floods `to_srv` (cap 256) or stalls the `to_ui`
   drain will drop requests / stall the socket. Reconnect replays queued outbound
   frames (needs a generation guard before adding more mutating RPCs —
   `rpc.rs:59-63`). `ide.diagnostics` is deterministic-only (pyflakes/`.py`, else
   empty) — never invent squiggles the harness didn't report.

---

## 6. Gap list

### A. Harness exposes it — UI doesn't surface it yet (no new RPC needed)
- **Rich event timeline.** `on_event` carries `turn_started`, `model_request`,
  `model_response`, `usage_cost`, `review_proposed`, `review_transition`,
  `context_plan`, `turn_completed` — the reducer folds only 5 types
  (`app.rs:516-587`). A plan-checklist card (`context_plan`), per-turn cost
  (`usage_cost`), and review lifecycle (`review_*`) are all already on the wire.
- **Report detail.** `tool_calls`, `edits`, `commands`, `finished`, `events` in
  the run report are unused in the UI (`server.rs:454-469` vs `app.rs:849-878`).
- **Tool-row bodies.** `tool_result.outcome` carries more than the is_error bool
  the UI reads (`app.rs:560-573`) — diff/terminal output bodies could render from
  existing `tool_result` payloads.
- **`session.events` for any past thread** is wired but shows only tool/effect
  rows (text turns aren't in the log) — a fuller replay could still surface more
  of the existing envelope fields.

### B. UI features that would need NEW harness RPC methods (server extensions — allowed, autocode is ours; only the kernel is frozen)
- **Settings editing.** `config.get` is read-only; a live Settings editor needs a
  `config.set`/`config.update` method (none exists — `server.rs:218-233`).
- **Skills screen.** Currently a stub; needs a `skills.list` (and maybe
  `skills.get`) method to enumerate the harness's skills (`src/skills.rs` exists
  but is not exposed over WS).
- **Automations screen.** Stub; needs scheduled/triggered-run methods
  (`automations.*`) — nothing on the WS surface today.
- **Review / PR rail.** A dedicated review surface (beyond inline approval cards)
  would want a `review.list` / staged-diff fetch method; today the only review
  interaction is `approval.resolve` on a live session.
- **Multi-file / diff view + apply.** `fs.write` writes one file; a diff-preview /
  multi-file apply flow would want batch or diff-oriented methods.
- **Model metadata.** `model.list` returns bare strings; a richer model picker
  (context window, cost, local-vs-cloud reachability) needs an extended
  `model.info`.
- **Token streaming.** Live assistant typing needs the `on_token`/`ModelChunk`
  upgrade path noted in `PROTOCOL.md:56-60` (gateway SSE → events).
- **New-thread session identity for approvals off the live run.** `on_approve`
  uses `self.run_session` (`app.rs:409`), so approvals only work on the current
  run — resolving a staged review on a replayed/backgrounded session would need
  the UI to carry the session_id explicitly (client-side fix, no new RPC).
