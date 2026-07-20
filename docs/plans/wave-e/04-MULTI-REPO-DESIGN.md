# One-window multi-repo — N-serve design

**Scope:** `ide-native` + serve-side design closing PATTERNS.md #23 / TODO.md E9 / system-capabilities
gap 6. Source-verified against t3code's `OrchestrationProject` schema and `Sidebar.tsx`
(`ui-research/t3code/CODE-REUSE.md`, reuse #1) — copying explicitly permitted for the data-model
shape; the UI is a translate into GPUI, not a port.

## 1. Where we actually are (read before designing)

`IDE/PROTOCOL.md` states the contract as **one `serve` = one workspace**: every RPC (`fs.*`,
`git.*`, `chat`, `config.get`) is workspace-bound, and `ServerState` (`src/server.rs:39-49`) holds
a single `workspace: PathBuf` set once at `serve()` start — there is no `workspace_id` on any
method. `ide-native/src/bridge.rs` spawns exactly one `serve()` in-process per app window, on a
probed loopback port (`bridge.rs:64-119`); `rpc.rs` is a single WS client to that one instance.
Today's "multi-repo" is `open_folder_at` (`ide-native/src/app.rs:3802`) re-executing the binary
with a new `current_dir` and calling `window.remove_window()` on the old one — literally spawning a
second OS process/window per repo, exactly the "multi-repo = multiple app windows" assumption
PATTERNS.md #23 flags us for overturning.

One layer down, `agent_dispatch`'s `create_params` (`src/server.rs:373-389`) already builds an
upstream `agent.create` frame with `workspace: {repo, isolation}` — but today `repo` is hardcoded
to `workspace.display()` (serve's own root); the comment is explicit: *"the IDE never names the
repo itself — the workspace is fixed at serve time."* The **agentd wire protocol accepts an
arbitrary `repo` path per session** (that's the daemon-layer capability); serve's proxy is what
pins it. So external-agent multi-repo is one line away from serve, and the daemon needs no change
at all — only native chat / `git.*` / `fs.*` (all `st.workspace`-bound) are the genuinely
single-workspace surfaces.

## 2. Options

**(a) N serve instances, one per opened project, all managed by the native app.** `bridge.rs`
spawns/connects a `Bridge` per opened project (each its own probed port, its own `ServerState`,
its own `rpc::run` WS client); the roster's PROJECTS section becomes a two-level tree — project →
its threads — mirroring `Sidebar.tsx`'s `projects` array + `SortableProjectItem`/`toggleProject`
almost exactly; every `fs.*`/`git.*`/`chat`/`config.get` call from the UI routes to the `Bridge`
owning the active project. No `IDE/PROTOCOL.md` RPC changes — each instance is still exactly the
one-workspace contract it is today. `agent.create` for worktree lanes can additionally target *any*
repo (not just the active project's), because the daemon-layer capability already supports it.

**(b) serve becomes multi-workspace natively.** Add `workspace_id` (or `repo`) as a parameter on
every RPC, `ServerState.workspace: PathBuf` becomes `workspaces: DashMap<WorkspaceId, PathBuf>`
(or similar), and the WS connection multiplexes N repos' events over one socket. Touches `fs.tree`,
`fs.read`, `fs.write`, `git.status`, `git.diff`, `git.commit`, `git.pr_create`, `chat`,
`session.list`, `session.events`, `ide.symbols`, `ide.diagnostics`, `config.get`,
`attachment.save` — essentially the whole protocol surface in `IDE/PROTOCOL.md`, each needing a
scoping param, a workspace-lookup-or-`-32092`-style error path, and new tests per method. The path
traversal guard (`tools.rs:136`, "path escapes workspace") would need to become
"escapes *its* workspace," multiplied across every workspace-scoped call.

**(c) status quo + external-only multi-repo.** Unpin `create_params`'s `repo` — let `agent.create`
accept an explicit `repo` param from the IDE instead of always substituting `workspace.display()`
— so worktree-isolated agent sessions can target any repo on disk via agentd, while native chat,
`git.*`, `fs.*` all stay bound to the one `serve` workspace as today. Smallest possible change
(one function, one new optional param, one PROTOCOL.md row) but partial by design: the IDE still
can't show a second repo's *file tree*, *native chat*, or *git status* in the same window — only
agent sessions can reach elsewhere. Does not touch the roster IA at all.

| | invariant fit | effort | closes the actual gap (native chat+fs+git for N repos, one window) |
|---|---|---|---|
| (a) N serve | clean — same one-workspace-per-instance contract repeated N times, no protocol change | medium: bridge/roster/routing work in `ide-native` only | yes |
| (b) multi-workspace serve | works but every RPC now carries a workspace param the kernel-facing contract never asked for; protocol churn is the CLAUDE.md-flagged risk ("prefer smaller surface") | large: touches ~15 RPCs + their tests | yes |
| (c) external-only | smallest, zero protocol risk | tiny: one param unpin | no — native surfaces stay single-repo |

## 3. Recommendation: (a)

(a) matches CLAUDE.md's "smaller surface, tighter policy default, more determinism" bias better
than (b): it reuses the *exact* one-workspace contract `IDE/PROTOCOL.md` already specifies and
`ServerState` already implements, N times, instead of teaching every RPC a new scoping dimension.
It is also what t3code actually ships — `OrchestrationProject.workspaceRoot` is per-project, not a
single server juggling N roots — so "N servers, one native shell" is the *source-verified* shape,
not a guess. (b) is not wrong, but strictly more invasive for the same user-visible outcome and
needs its own VC-AC suite per touched RPC; it's the fallback if resource cost (§6) makes (a)
untenable at scale. (c) is worth shipping regardless — a near-free unlock for worktree lanes on
other repos — but it's partial, never giving native chat/git/fs a second repo. Recommend **(a) as
the destination, with (c)'s single-line unpin landed first** as a zero-risk step (a) later subsumes.

## 4. Wave plan

**serve (no protocol change needed for (a) itself; (c) is a 1-line prerequisite):**
- Unpin `create_params` (`src/server.rs:384-387`): accept an optional `repo` in `agent.create`
  params, falling back to `workspace.display()` when absent (backward compatible, additive).
  `IDE/PROTOCOL.md` `agent.create` row gains `repo?` to its params.
- No other serve change: `ServerState`, `fs.*`, `git.*`, `chat`, `config.get`, `model.catalog`
  stay exactly as specified — each *instance* still owns one workspace, per the existing contract.

**native (`ide-native`) — the real work:**
- `bridge.rs`: generalize `Bridge` from a singleton to a per-project map (`HashMap<ProjectId,
  Bridge>` or similar), keyed by workspace path; `spawn()` becomes callable N times, each probing
  its own free port (`pick_free_port`, already per-call-safe). `open_folder_at` (`app.rs:3802`)
  stops re-executing the binary/closing the window — it instead calls the new
  `add_project(path)` which spawns an additional `Bridge` in the *same* process/window.
- `rpc.rs`: one `rpc::run` client task per `Bridge` (already the shape — just N instead of one),
  each pumping its own `to_ui`/`to_srv` `flume` pair. The UI's dispatch layer tags outbound
  requests with a `project_id` so responses route back to the right project's state slice —
  app-side bookkeeping, not a protocol change (each *wire* connection stays single-workspace,
  exactly as `IDE/PROTOCOL.md` promises today).
- **PROJECTS tree** (`app.rs:6056` `render_projects_section`): replace today's "current workspace
  + flat recent-projects list that opens a new window" with a real two-level tree, data model
  translated from t3code's `OrchestrationProject` (`id, title, workspaceRoot, defaultModel,
  scripts`) into a native `Project { id, title, root: PathBuf, bridge_port, sessions: Vec<...> }`.
  Copy-direct: the schema shape. Translate: `Sidebar.tsx`'s drag-reorder behavior
  (`SortableProjectItem`, `reorderProjects`, `toggleProject`) into GPUI's own list/drag primitives
  — no React code ports, only the collapsible/reorderable/add-repo *behavior* transfers.
- **Session → project routing**: `self.sessions` (one flat list today) becomes keyed by
  `project_id`; `open_thread`/`session.list`/`session.events` go to that project's `Bridge`.
  Active-project selection determines which `Bridge` native chat, `fs.*`, and the editor target —
  one at a time, per the existing chat/editor model, just switchable without a process restart.
- **Per-project git cards**: `git.status`/`git.diff` results cached per `project_id` (mirrors
  today's single cache, just keyed); the branch pill and review rail read the active project's
  cached result, refreshed on switch and on its own event stream.
- **`config.get`/`model.catalog` multiplexing**: no server change needed — the native side calls
  both once per newly-added project and caches per `project_id`, same TTL discipline the server
  already applies internally (`ServerState.catalog`, ~10 min) so switching doesn't refetch.
- **Add-repo affordance**: a directory picker calling `add_project(path)` instead of spawning a
  process — a gap t3code itself doesn't fully solve either (CODE-REUSE.md notes "no 'add repo'
  wizard found" in the checkout); native file-picker + `spawn` is enough, no new backend.

**What ports over vs. translates:** `OrchestrationProject` schema shape — copy-direct (rename
fields). `Sidebar.tsx` project-list behavior — translate to GPUI. t3code's server-side
multi-project storage (Effect-TS CQRS, SQL-backed) — **not** reused; no persisted registry needed,
just an in-memory `Vec<Project>` plus the existing `recent_projects` persistence in `app.rs`
extended to store full `Project` records instead of bare paths.

## 5. VC tests needed

- **VC-AC-19** — `agent.create {repo: "<other-repo>", isolation:"worktree"}` creates a worktree
  lane in `<other-repo>`, not the serve workspace; omitted `repo` still falls back to
  `workspace.display()` (regression guard on the existing behavior). Unblocks (c) standalone.
- **VC-AC-20** — `ide-native` integration: `add_project(path)` spawns a second `Bridge` on a
  distinct port without tearing down the first; both remain independently responsive to
  `config.get` (mirrors the existing `bridge_ws` test, doubled).
- **VC-AC-21** — session/RPC routing: opening a thread under project B while project A's chat is
  mid-run does not cross-deliver `on_event`/`on_run_state` notifications between projects (each
  `Bridge`'s `to_ui` channel is asserted to only ever carry that project's `session_id`s).
- **VC-AC-22** — project-close/window-close releases its `Bridge` (thread + port) without killing
  sibling projects' bridges or the process (extends the existing "process exit reclaims the port"
  note in `bridge.rs` to the now-plural case).

## 6. Risks (honest)

- **Port management**: N loopback ports, each probed with the same TOCTOU window `bridge.rs`
  already documents as "negligible on loopback" for one instance — at N≈5-10 concurrent projects
  the collision probability is still low but no longer provably negligible; the retry-on-bind-
  failure work `bridge.rs` already defers ("the clean long-term fix is an additive `serve_on
  (listener, …)`") is worth doing sooner, not eventually, once N grows past a handful.
- **Resource cost of N serves**: each `serve()` is a full Tokio multi-thread runtime on its own OS
  thread (`bridge.rs:83-97`) plus its own `ServerState` (mutexes, run table, memoized catalog) — 8
  projects open is 8 idling runtimes. Likely fine at rest but unmeasured; needs a bench, and a
  policy of lazily spawning a project's `Bridge` on first activation, not eagerly per roster entry.
- **Event-stream multiplexing**: each project's `on_event`/`on_agent_event` stream is already
  isolated *because* it's a separate WS connection — the risk is native-side: the GPUI executor
  now juggles N `rpc::run` receivers instead of one, and a backgrounded project must not starve the
  active one (the existing bounded-channel backpressure in `rpc.rs` needs to hold under N
  concurrent producers, not just one).
- **Graceful shutdown**: `bridge.rs` already defers this for one instance ("a follow-up once the
  harness exposes a shutdown handle"); N instances make it more urgent, since closing one project
  tab should not require exiting the whole app.
- **agentd session accounting**: with (c)'s unpin, one agentd daemon hosts worktree lanes across
  unrelated repos; `agent.list`/`agent.checkpoints` are already `session_id`-scoped so this should
  be transparent, but it is unexercised against heterogeneous repos in one run — worth a smoke pass.
