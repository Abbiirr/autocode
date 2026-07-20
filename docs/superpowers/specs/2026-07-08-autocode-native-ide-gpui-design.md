# AutoCode Native IDE (GPUI) — Design

**Date:** 2026-07-08
**Status:** M0–M3 implemented & verified (crate `ide-native/`); M4–M7 planned
**Replaces:** `IDE/` (Vite + TypeScript + CodeMirror browser IDE)

## Implementation status (2026-07-08)

- **M0 ✅** native GPUI window opens on Ubuntu (`gpui` + `gpui-component` + `autocode`
  link into one binary).
- **M1 ✅** harness `serve()` runs in-process on a dedicated Tokio runtime; WS JSON-RPC
  client; live `config.get`; bounded channels; Codex-reviewed (writer frame-loss,
  backpressure, id-parse fixed).
- **M2 ✅** glassy 3-pane shell (titlebar/sidebar/center/right) matching the design; live
  `fs.tree` file list; live connection + model.
- **M3 ✅** code editor via `gpui-component` (`InputState.code_editor(lang)` +
  `Input::new`): tree-sitter highlighting + GPU wheel-scroll both verified at runtime
  (the original defect, fixed); Codex-reviewed (concurrent-open correlation race fixed
  with per-open ids + wanted-path guard).
- **Caveats:** physical file-row *click* uses the canonical GPUI pattern and its
  open→read→render path is proven (auto-open), but couldn't be *scripted* here (the WM
  repositions/resizes the window across monitors; only real XTEST scroll landed). M4
  (Windows) needs a toolchain not present here. M5 (agent chat) needs live model/gateway
  access to verify an end-to-end turn.
- **Build note:** needs `libxkbcommon-x11.so`; `build.rs` picks up a
  `~/.local/lib/libxkbcommon-x11.so` shim if the `-dev` package is absent. Never set
  `RUSTFLAGS` for the link fix (invalidates the whole dep cache) — use `LIBRARY_PATH` or
  the shim.

## Problem

The current IDE is a browser app (Vite + TypeScript + CodeMirror 6) served by
`autocode serve`. It has real defects — broken scrolling, unreliable syntax
highlighting — and the user wants a **native, cross-platform (Windows + Ubuntu)
Rust IDE**, built the way Zed is built, that looks like the `AutoCode.dc.html`
design and has the coding harness integrated.

## Locked decisions (2026-07-08, after Codex review)

- **Milestone order: Hybrid** — thin vertical slice first (bridge round-trip → glass
  shell + 3-pane layout → editor), so it *looks right and works* early, then deepen.
- **Integration: WS boundary** — in-process `serve()` + local WebSocket JSON-RPC client.
- **Editor: `gpui-component` 0.5.1** (longbridge) — ships a code editor with tree-sitter
  highlighting + scrollbars; verified compatible with crates.io `gpui 0.2.2` (single
  `gpui` in the lockfile, no git pin). Custom glass styling layered on top.
- **Design fidelity: Pragmatic approximation** — exact palette/layout/spacing/type and
  the dark glassy feel; heavy `backdrop-blur` approximated with layered translucency
  where blur is costly/unsupported per platform.

## Decision

Build a new native desktop app on **GPUI** — Zed's own GPU-accelerated Rust UI
framework — published on crates.io as `gpui = "0.2"`. GPUI gives native GPU text
shaping and scrolling (directly fixing the two reported defects), and the
blur/gradient/shadow primitives needed to reproduce the glassy `AutoCode.dc.html`
look. This is literally "how Zed works."

The existing Rust harness is **not modified**. The native app reuses the harness
exactly as it stands today.

## Architecture

```
┌─────────────────────────────────────────────────────────┐
│  autocode-ide  (new binary crate, GPUI app)             │
│                                                          │
│  ┌────────────┐   in-process   ┌──────────────────────┐ │
│  │ GPUI views │◄──WS JSON-RPC──│ autocode::server::   │ │
│  │ (UI layer) │   127.0.0.1    │ serve() on bg tokio  │ │
│  └────────────┘                └──────────┬───────────┘ │
│         ▲                                  │ (lib dep)   │
└─────────┼──────────────────────────────────┼────────────┘
          │                                  ▼
   native window                    autocode harness lib
   (X11/Wayland/Win)          (agent, tools, sessions, policy)
```

### Integration boundary — reuse, don't rewrite

`autocode::server::serve(workspace, port, ide_dist)` is already a public library
function exposing the full IDE contract (`IDE/PROTOCOL.md`): JSON-RPC 2.0 over a
WebSocket at `/ws`. The native app:

1. On launch, picks a free loopback port and spawns `serve(...)` on a background
   Tokio runtime (own thread). No separate server process for the user to manage;
   single binary.
2. Runs a WebSocket JSON-RPC **client** against `ws://127.0.0.1:PORT/ws`, speaking
   the exact methods already defined: `chat`, `cancel`, `session.list`,
   `session.events`, `model.list`, `config.get`, `fs.tree`, `fs.read`, `fs.write`,
   `ide.symbols`, `ide.diagnostics`, `approval.resolve`; and consumes `on_event` /
   `on_run_state` notifications.

**Why the WS boundary instead of calling the harness directly:** it keeps the UI
decoupled from harness internals, reuses the tested, documented contract, preserves
maker/checker on the live path (approvals route through `review::resolve` server
side), and lets the UI be developed/tested against the same protocol the current
IDE uses. The `ide_dist` argument is passed as an empty/nonexistent dir — the WS
API works regardless (per `serve`'s contract); the native app serves no static
files.

### Invariant compliance
- autocode is unchanged: the IDE is a **downstream consumer** of the harness lib +
  its public WS protocol. No kernel changes; no reach into `auto-core`.
- The `unsafe_code = "deny"` lint lives in the harness package and is unaffected;
  the new crate sets its own lints (GPUI requires `unsafe` internally — it's a
  dependency, not our code).

### Crate layout — standalone, not a workspace member (revised per review)
The root is a **single package**, not a workspace. Adding a `[workspace]` table is
*not* neutral — it changes dependency resolution, feature unification, and lockfile
behavior for the existing harness build (review finding). So `ide-native/` is a
**standalone crate with its own `Cargo.lock`**, depending on the harness via
`autocode = { path = ".." }`. `cargo build`/`cargo test` at the root are completely
unchanged; the harness build is not disturbed. The new crate depends only on the
public `autocode` crate (which itself has no `auto-core` path), so no dependency
path from the kernel/harness side into `ide-native` exists.

```
ide-native/
  Cargo.toml         # deps: gpui, autocode (path=".."), tokio, tokio-tungstenite, serde_json, anyhow
  src/
    main.rs          # window bootstrap, spawn serve(), open root view
    app.rs           # root App view: window chrome, screen router, shared state
    theme.rs         # design tokens ported from AutoCode.dc.html (colors, radii, blur, type)
    rpc.rs           # WS JSON-RPC client → typed request/notification channel into GPUI
    bridge.rs        # spawn autocode::server::serve on bg runtime; port selection
    ui/
      titlebar.rs    # traffic lights, project/branch chip, view tabs, theme toggle, avatar
      sidebar.rs     # New thread, search, thread list / nav
      editor.rs      # code editor: native scroll + tree-sitter/syntect highlight, tabs
      chat.rs        # thread transcript, composer, event → row projection, approval cards
      review.rs      # review rail (staged hunks / approvals)
      statusbar.rs   # connection, model, session, tokens
      screens/       # home.rs, automations.rs, skills.rs, settings.rs
```

## Design system (from AutoCode.dc.html)

Ported verbatim into `theme.rs` as a `Theme` struct with light/dark variants. Dark
tokens (the default):

- Surfaces: `--desk #05060a`, `--win rgba(13,16,24,.82)`, `--glass rgba(20,24,36,.85)`,
  `--panel rgba(255,255,255,.035)`, `--panel2 .055`
- Lines: `--line rgba(255,255,255,.075)`, `--line2 .14`
- Text: `--t1 #edf0f7`, `--t2 #9aa3b8`, `--t3 #5f6880`
- Accent: `--acc #658dff`, `--acc-ink #070b16`, `--acc-soft rgba(101,141,255,.16)`
- Status: `--ok #42d392`, `--warn #f0b34e`, `--err #f26d78`
- Syntax: kw `#b990ff`, type `#6fd4e8`, fn `#82aaff`, string `#9ad98f`, num `#f2b46d`,
  comment `#5c6579`, punct `#ccd5e8`
- Geometry: `--r 10px`, `--r-lg 16px`, `--blur 20px`, window shadow
  `0 32px 90px rgba(0,0,0,.6)`, glass `backdrop-filter: blur(28px) saturate(1.25)`
- Type: JetBrains Mono for code; system UI stack for chrome (bundle JetBrains Mono
  so no network fetch — matches the current IDE's font policy)

Window chrome: a floating rounded-16px glass panel inset 20px on a radial-gradient
desktop, custom titlebar with macOS-style traffic lights.

## Screens (from the design, 9 total)

Titlebar · Sidebar · Home · Thread (chat) · Editor · Review rail · Automations ·
Skills · Settings. The primary working surface is the three-pane Editor/Thread
layout; the secondary screens (Home, Automations, Skills, Settings) are routed via
the titlebar view tabs.

## The editor (the core of the fix)

The reported defects are scrolling and syntax highlighting, so the editor gets the
most rigor:

- **Native scrolling** via GPUI's `uniform_list` / scroll handle — GPU-driven,
  not DOM.
- **Syntax highlighting** deterministic-first, matching the harness doctrine: use
  `tree-sitter` grammars (Rust, Python, JS/TS, Markdown) to produce highlight spans
  mapped to the theme's syntax token colors; `syntect` is the fallback if a
  tree-sitter integration proves heavier than budget. 0 model tokens.
- Tabs, dirty indicator, `Ctrl/Cmd+S` → `fs.write`, line numbers, selection.
- Intellisense (later milestone) reuses `ide.symbols` (0-token structural index),
  same as the current IDE.

## Operational architecture (added per review — the real risk surface)

**Server lifecycle & port (finding: TOCTOU + shutdown).** The existing
`serve(workspace, port, ide_dist)` binds a *fixed* port and uses that same `port`
value for its WebSocket **origin check** (`is_local_origin(o, st.port)`) — so port 0
cannot be passed (the client and the origin check must agree on the real port).
Bootstrap approach: the app binds `TcpListener::bind(("127.0.0.1", 0))` itself to
discover a free port, closes it, and passes that port to `serve()`, **with
retry-on-bind-failure** to absorb the tiny TOCTOU window (loopback-only, low risk).
Proper follow-up (autocode is ours to extend — only the *kernel* is frozen): add an
*additive* `serve_on(listener, workspace, ide_dist, shutdown_rx)` that owns a
pre-bound listener, knows its real local port for the origin check, and supports
`axum::serve(..).with_graceful_shutdown(..)`. Until then, clean process exit relies
on the OS reclaiming the loopback port and runtime threads on window close.

**Tokio ↔ GPUI threading bridge (finding: unspecified).** WS I/O runs on a dedicated
multi-thread Tokio runtime (own thread). Frames are decoded there and pushed as
typed `ServerMsg` values onto an `mpsc` channel. The GPUI side owns the receiver and
drains it on the **GPUI executor** (a foreground task via `cx.spawn`), mutating view
entities only there. Rule: no blocking waits from GPUI into Tokio; no GPUI state
mutation from Tokio threads. Outbound requests are enqueued onto a second channel the
Tokio task writes to the socket.

**Event replay & reconnect (finding: catch-up rules).** On connect: `config.get`,
`model.list`, `fs.tree`, then `session.list`; when a session is opened,
`session.events{from_seq}` for backfill, then live-merge `on_event` deduped by `seq`
(never double-apply). On WS drop: status bar shows disconnected, exponential-backoff
reconnect, re-backfill from the last applied `seq`.

**Failure domains (finding: shared process).** The harness runs in-process, so a
harness panic/CPU-starvation can affect the UI. Mitigations: dedicated multi-thread
runtime for `serve`; a `catch_unwind`/log boundary around the spawned server task;
the UI treats bridge loss as a first-class disconnected state with reconnect, never a
crash.

**`ide_dist` tolerance (finding: contract risk).** `serve` builds
`ServeDir::new(&ide_dist)`; tower-http's `ServeDir` does not fail construction on a
missing dir (it 404s), so `/ws` is available regardless. This is made an explicit
**M1 acceptance test**, not an assumption.

## Editor architecture (added per review — bigger than "uniform_list + tree-sitter")

A real code editor is a subsystem, staged so each stage is shippable:

- **E1 (read + scroll + highlight):** immutable text buffer (rope/`SumTree`), line
  layout via GPUI text shaping, GPU scroll (vertical + horizontal), tree-sitter
  highlight spans → theme colors, selection rendering, mouse hit-testing, line
  numbers. Read-only. *This alone replaces the broken CodeMirror scroll/highlight.*
- **E2 (editing):** cursor movement, keyboard input, multi-line edits, undo/redo,
  clipboard, dirty state, `Ctrl/Cmd+S` → `fs.write`, save-conflict detection
  (re-read + compare before overwrite).
- **E3 (advanced, later/optional):** IME/dead keys, find, diagnostics gutter
  (`ide.diagnostics`), completion UI over `ide.symbols` with explicit triggers and
  deterministic-only limits, large-file virtualization tuning.

Fidelity note (finding: overconfident claims): GPUI *enables* smooth scroll and clean
glyph rendering, but scroll/highlight **correctness comes from E1's implementation**,
not from the framework for free. Blur/backdrop effects are treated as **optional
polish**, confirmed per-platform, not load-bearing.

## Milestones (Hybrid order — vertical slice first, then deepen)

- **M0 — GPUI spike (DONE).** `gpui = "0.2"` builds/links a window binary on this Ubuntu
  host (verified, exit 0). `gpui-component 0.5.1` compat verified. Scaffold the standalone
  `ide-native` crate; open a bare native window.
- **M1 — Harness bridge + lifecycle proof.** `bridge.rs` (probe-port + retry) spawns
  `serve` on a dedicated runtime; `rpc.rs` WS client + Tokio→GPUI mpsc; one full round
  trip (`config.get`); prove `ide_dist`-missing tolerance; prove clean exit (close window
  → process exits, port released). *(Exit: live `config.get` value shown; documented
  shutdown.)*
- **M2 — Glass shell + 3-pane layout.** `theme.rs` tokens (pragmatic glass); titlebar
  (traffic lights, project chip, view tabs, theme toggle); sidebar + center + right panes
  at the design's proportions; file tree from `fs.tree`. *(Exit: looks like the design in
  dark mode, live file tree.)*
- **M3 — Editor E1 in the center pane.** `gpui-component` code editor: `fs.read` open,
  GPU vertical+horizontal scroll, tree-sitter highlighting (Rust/Py/JS/MD → theme colors),
  selection, line numbers. Read-only. *(Exit: open a large Rust file, scroll smoothly,
  correct colors — the original bug, killed.)*
- **M4 — Windows smoke test.** `rustup target add` + `cargo check`/build for Windows
  (best-effort here; document blockers if GPUI's Windows backend needs MSVC).
- **M5 — Editing (E2) + Chat/agent.** Editor editing/save (`fs.write`, save-conflict
  check); composer → `chat`; `on_event`/`on_run_state` → transcript rows (port
  `reducer.ts` semantics, pure Rust unit test); approval cards → `approval.resolve`
  with maker/checker.
- **M6 — Secondary screens.** Home, Review rail, Automations, Skills, Settings.
- **M7 — Editor E3 + packaging.** IME/find/diagnostics/completion, font bundling, builds.

## This session's scope

Bootstrap **M0 (done) → M1 → M2 → M3** (the Hybrid vertical slice): a native window that
spins up the harness in-process, completes a live WS round trip with clean shutdown,
renders the glassy 3-pane shell with a live file tree, and opens a real file in a
GPU-scrolled, tree-sitter-highlighted editor — proving the hard risks *and* showing the
design *and* demonstrating the scroll/highlight fix. `IDE/` (TS) stays as fallback until
parity, then retires.

## Testing / verification

- Deterministic UI logic (event → transcript-row projection, path confinement echo,
  RPC framing) is unit-tested in pure Rust modules, mirroring `reducer.test.ts`.
- The GPUI app is verified by running it (native window) and driving flows — not by
  self-report. A "connected/loaded" claim requires an observed WS exchange.
- `/codex:review` is run frequently on the diffs as the build progresses (user
  directive).

## Risks & fallbacks

- **GPUI ↔ Rust 1.93 compatibility / build weight** — de-risked by the M0 spike
  *before* committing project code. If `gpui = "0.2"` cannot build here, stop and
  report with the error; discuss git-pinned GPUI or an alternate framework rather
  than silently switching.
- **Network access for crate fetch** — the spike also proves crates are fetchable.
- **Design fidelity of heavy blur** — GPUI supports it; if a specific effect is
  unavailable in 0.2, approximate with layered translucency and note the deviation.
- **Scope** — a from-scratch native IDE is a multi-session build; the milestones make
  partial progress shippable and the TS IDE remains the fallback during transition.
