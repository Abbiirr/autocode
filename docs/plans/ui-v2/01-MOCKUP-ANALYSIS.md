# AutoCode v2 UI Mockup — Structural Analysis

Source: `design/AutoCode v2.dc.html` (1973 lines read; **file is truncated at exactly 262 144 bytes / 256 KB**).
Companion loader `design/support.js` is the dc-runtime only and is not part of the design.
Comparison baseline (v1): `IDE with intellisense redesign/AutoCode.dc.html` (137 919 bytes, complete).

This document is written for engineers porting the design to a **native GPUI (Rust / Zed framework) desktop app**. Web-specific techniques that need native equivalents are flagged inline with **[NATIVE]**.

---

## 0. Format primer & the truncation problem

The file is a "design component" (`.dc.html`): a single `<x-dc>` markup tree using a small template dialect, plus a `<script type="text/x-dc" data-dc-script>` block holding a `class Component extends DCLogic`.

Template dialect (all appear throughout the markup):
- `{{ expr }}` — interpolated binding (text, style fragment, or handler reference).
- `onClick="{{ fn }}"`, `onKeyDown`, `onInput`, `onChange`, `onPointerDown`, `onMouseEnter/Leave`, `ref` — event bindings to methods on the component.
- `<sc-if value="{{ flag }}" hint-placeholder-val="{{ default }}">…</sc-if>` — conditional block. `hint-placeholder-val` is the value the static preview assumes.
- `<sc-for list="{{ arr }}" as="x" hint-placeholder-count="N">…</sc-for>` — list repeat; `hint-placeholder-count` is the preview row count.
- `style-hover="…"` / `style-active="…"` — pseudo-state style overlays (runtime-applied, not CSS `:hover`).

**Truncation impact (critical):** The markup tree closes cleanly (`</x-dc>` at line 1918) and is fully readable. The `data-dc-script` block starts at line 1919 but is **cut off mid-way through the `mono` color palette** (line 1973 ends at `dark: { desk:'#000000', deskim`). Only two things survive from the script:
1. the initial `state = { … }` object (lines 1921-1964), and
2. the start of `pal()` returning the `glass` (dark+light) palette and the beginning of `mono` (lines 1966-1973).

**Every event-handler method (`openCmd`, `toggleSidebar`, `sendHome`, streaming/typing logic, `paletteKey`, etc.) is absent from the file.** So Section 4 (interactions) is reconstructed from handler *names*, the `state` object, and the markup's conditional structure — not from real implementations. When porting, behavior must be inferred/redesigned; there is no authoritative JS to translate. v1 (`AutoCode.dc.html`) **is** complete and shares most handler names, so it is the best available reference for intended behavior of shared components.

---

## 1. Design tokens

All tokens are declared inline on the `body` selector (line 17), not in `:root`. They are the CSS fallback set; the live theme is re-applied at runtime via `{{ themeVars }}` on the app root (line 34) from the `pal()` palette table (lines 1967-1973). Three "directions" (`glass`, `mono`, `warm`) × two themes (`dark`, `light`) are declared as props (line 1919 `data-props`), but only `glass.dark` and `glass.light` are fully present in the (truncated) `pal()`; `mono`/`warm` are cut off.

### 1.1 Color / surface tokens (body line 17 = `glass.dark`)

| Token | Value | Role |
|---|---|---|
| `--desk` | `#05060a` | Desktop base fill behind the window |
| `--deskimg` | two `radial-gradient`s (blue @75%/-10%, purple @8%/108%) | Desktop ambient glow **[NATIVE: layered radial gradients]** |
| `--win` | `rgba(13,16,24,.82)` | Window body fill (semi-transparent over desk) |
| `--panel` | `rgba(255,255,255,.035)` | Panel/rail fill (sidebar, cards) |
| `--panel2` | `rgba(255,255,255,.055)` | Raised panel / input fill |
| `--glass` | `rgba(20,24,36,.85)` | Popover / menu / modal fill |
| `--hov` | `rgba(255,255,255,.06)` | Hover background |
| `--sel` | `rgba(101,141,255,.13)` | Selected row / active tab tint |
| `--line` | `rgba(255,255,255,.075)` | Hairline border |
| `--line2` | `rgba(255,255,255,.14)` | Stronger border (modals, focus) |
| `--t1` | `#edf0f7` | Primary text |
| `--t2` | `#9aa3b8` | Secondary text |
| `--t3` | `#5f6880` | Tertiary / muted text, line numbers |
| `--acc` | `#658dff` | Accent (brand blue) |
| `--acc-ink` | `#070b16` | Ink on accent fills |
| `--acc-soft` | `rgba(101,141,255,.16)` | Accent tint (badges, user bubble) |
| `--ok` | `#42d392` | Success green |
| `--ok-soft` | `rgba(66,211,146,.12)` | Success tint |
| `--warn` | `#f0b34e` | Warning amber |
| `--warn-soft` | `rgba(240,179,78,.13)` | Warning tint |
| `--err` | `#f26d78` | Error red |
| `--err-soft` | `rgba(242,109,120,.12)` | Error tint |

### 1.2 Shape / effect tokens

| Token | Value | Role |
|---|---|---|
| `--blur` | `20px` | Popover/panel backdrop blur radius **[NATIVE: backdrop-filter blur — see below]** |
| `--r` | `10px` | Standard corner radius |
| `--r-lg` | `16px` | Large radius (cards, modals, composer) |
| `--shadow` | `0 32px 90px rgba(0,0,0,.6)` | Window / modal drop shadow |

Window frame (line 36) uses a heavier `backdrop-filter:blur(28px) saturate(1.25)` than the `--blur` token. The desktop is `position:fixed;inset:0` with the app window inset 20px (`inset:20px`) — a floating rounded 16px window over an ambient gradient desktop, i.e. a frameless custom-titlebar app.

### 1.3 Syntax-highlight tokens (used in Editor / peek / completion)

| Token | Value | Meaning |
|---|---|---|
| `--c-kw` | `#b990ff` | keyword (`import`, `const`, `return`) |
| `--c-ty` | `#6fd4e8` | type (`Session`, `Date`) |
| `--c-fn` | `#82aaff` | function name |
| `--c-st` | `#9ad98f` | string / template literal |
| `--c-nu` | `#f2b46d` | number |
| `--c-cm` | `#5c6579` | comment |
| `--c-pn` | `#ccd5e8` | plain code text |
| `--c-gh` | `#67718a` | ghost/suggestion text (AI completion) |

### 1.4 Fonts

- UI font (body, line 16): `-apple-system, BlinkMacSystemFont, 'SF Pro Text', 'Segoe UI', system-ui, sans-serif`. **[NATIVE: system font stack — pick platform default].**
- Monospace: **JetBrains Mono** (webfont, line 12 Google Fonts `@0,400;0,500;0,600;1,400`, incl. italic 400). Used for: code editor, terminal, file tree names, tab labels, diff lines, tool-call names/args, breadcrumb file, path chips, commit-msg input, `@`/`/` affordances, model ids, skill commands, schedule badges, MCP server names, PR loc references. **[NATIVE: bundle JetBrains Mono; do not fetch from Google Fonts.]**

### 1.5 Keyframe animations (lines 23-28) **[NATIVE: reimplement as native animations]**

`spin` (loaders), `blink` (text cursors), `pulse` (busy dots), `fadeUp` (popover/modal entrance, `opacity+translateY(6px)`), `dots` (thinking indicator scale bounce), `shimmer` (declared; skeleton loaders, `background-position` sweep).

### 1.6 Scrollbars & selection

Custom thin scrollbars (`::-webkit-scrollbar` 10px, translucent thumb, lines 20-22) and `::selection` blue tint (line 18). **[NATIVE: style scroll + selection natively.]**

---

## 2. Screen inventory

The app is a single window: **Titlebar** (always) + **Body** = **Sidebar** (collapsible) + **Main**. Main shows exactly one primary view driven by `state.view` (`isHome`/`isThread`/`isCloud`/`isAgents`/`isAutomations`/`isSkills`/`isSettings`). Overlays (palette, best-of-N, modals, toasts) float above regardless of view.

### 2.1 Titlebar (line 39, `data-screen-label="Titlebar"`, height 40px)
Purpose: window chrome + global nav + global search/command entry.
Contents left→right: sidebar toggle (Ctrl+B) · back/forward · **AutoCode** wordmark · menu bar (**File** / **View** / **Help**, each opening a dropdown) · draggable region (`-webkit-app-region:drag`) containing the centered **command-palette trigger** (search pill, Ctrl+P) · notifications bell (unread badge) · window min/max/close buttons.
Dropdowns: File menu (New Chat, Open Folder, Settings, Exit — lines 50-59), View menu (Sidebar/Explorer/Terminal panel/Review rail checkboxes, Reset layout, Appearance — lines 60-71), Open-a-project popover (recent dirs — lines 74-94), Notifications popover (lines 109-129).

```
┌───────────────────────────────────────────────────────────────────────┐
│ ▣ ‹ ›  AutoCode  File View Help      [🔍 Search files…  Ctrl P]   🔔 _ ▢ ✕│
└───────────────────────────────────────────────────────────────────────┘
```

### 2.2 Sidebar (line 141, `data-screen-label="Sidebar"`, resizable, default `sidebarW:242`)
Purpose: thread/project navigation + account.
Structure (top→bottom): **New thread** button (Ctrl+N) · **Search threads** input · primary nav list (`nav`) · scroll region with sections **PROJECTS** (collapsible groups → tasks, with busy/running dots + badges), a "show more" toggle, **TASKS** (flat checklist), **ACTIVE** (threads w/ status dot + badge + per-row `⋯` menu → Rename/Duplicate/Archive; inline rename input), **RECENT** (same row component) · footer account chip (avatar "A", "abbiirr · Pro · local-first", settings gear) · right-edge drag handle to resize.

```
┌──────────────┐
│ [+ New thread]│
│ [🔍 Search]   │
│ nav items…    │
│ PROJECTS   +  │
│  ▸ proj ● …   │
│ TASKS         │
│ ACTIVE ●●     │
│ RECENT ●●●    │
│──────────────│
│ (A) abbiirr ⚙ │
└──────────────┘
```

### 2.3 Home (line 272, `data-screen-label="Home"`)
Purpose: launch pad ("What are we coding next?"). Centered column, max-width 820px.
Structure: hero heading + subtitle · **large composer card** (textarea, attachment chips, toolbar row: add-menu `+`, permission-mode pill, `@` mention, `/` Skills, Web-search cycle, spacer, Mode picker, Model picker, round Send) with 5 anchored popovers (working-directory picker, skills, mention-file, mode, model+reasoning) · quick-action chips (`quickChips`) · **ACTIVE NOW** list · **RECENT** list. Rows link to threads.

```
        What are we coding next?
   ┌───────────────────────────────────┐
   │ textarea…                          │
   │ [+][⚠ perm]  @ /Skills 🌐Web   Mode Model (↑)│
   └───────────────────────────────────┘
   ( chip )( chip )( chip )
   ACTIVE NOW  ▸ row ▸ row
   RECENT      ▸ row ▸ row ▸ row
```

### 2.4 Thread (line 458, `data-screen-label="Thread"`) — the core workspace
Purpose: run a coding task; chat transcript beside a live workspace pane. This is the most complex screen.
Header (line 461): back · thread title + meta · **environment pill** (Local/Worktree/Cloud, dropdown `envOptions`) · spacer · Split-view toggle · Swap · **Review** toggle (with `+68 −8` diff stat).
Body = a horizontal split of two panes from a shared pool `{ chat, editor, terminal, browser, tools }` (`state.paneL='chat'`, `paneR='editor'`), a draggable **split divider** (line 1267), and an optional **Review rail** (`order:5`, right).

Panes (each has a header with a pane-picker menu "SHOW IN THIS PANE" + Swap):
- **Chat** (line 496): transcript + composer. Transcript rows (`rows`) are a tagged union — see 3.7. Working indicator, subagent-delegation cards, approval cards, plan cards, tool-call accordions, answer paragraphs, thinking dots. Composer (line 765): queue strip, subagent pills strip, goal strip, textarea, attachment chip, toolbar (add, permission, /Skills, Goal toggle, voice, Mode, Model, Send), and the same 5 popovers as Home.
- **Editor** (line 876): file rail (EXPLORER tree, collapsible/resizable) + editor column: **Cmd+K inline-edit bar**, **per-hunk accept/reject banner**, tab strip (dirty dots), **"TRY" IntelliSense tour chips**, breadcrumbs, code with line numbers & syntax colors, and inline IntelliSense demos: **hover card**, **peek-definition window**, **ghost-text completion (Tab to accept)**, **signature help**, **error diagnostic + completion dropdown** (wavy underline → autocomplete popup with detail pane), status bar (branch, problems, suggestions).
- **Terminal** (line 1119): dark `#0b0d10` pane, header (sandbox: seatbelt, approval pill), scrollback (colored ANSI-like lines: vitest run, apply-patch, pass), blinking cursor, input row (`$`).
- **Browser** (line 1154): URL bar, device-size segmented control, **Annotate** mode (drop numbered pins → mention in chat), Inspect, open-external; renders an in-app "Book a session" preview page; annotations list footer.
- **Tools** (line 1221): **RECENT TOOL CALLS** list, **BUILT-IN TOOLS** grid, **MCP SERVERS** grid (status dots).

```
Thread header: ‹ Title · meta  (●Worktree▾)      [Split][Swap][Review +68−8]
┌───────────────┬─┬────────────────────────┬──────────────┐
│ Chat pane     ║ ║ Editor / Term / Browser ║ Review rail  │
│  transcript   ║ ║  (swappable pane)       ║  (optional)  │
│  …            ║ ║                         ║  files/diff  │
│  [composer]   ║ ║                         ║  PR/reviews  │
└───────────────┴─┴────────────────────────┴──────────────┘
```

### 2.5 Review rail (line 1274, `data-screen-label="Review rail"`, right, resizable `reviewW:340`)
Purpose: staging, diff review, AI review findings, commit/PR, reviewer feedback. Titled "Environment". Sections: source-control actions (Changes/Local/branch/Commit-or-push) · staged file list (checkbox stage, +add/−del counts) · "Ask AutoCode to review" CTA → **AutoCode review** findings cards (severity pill, file, dismiss) · **inline diff viewer** with per-line comment threads (`+` to comment, author avatars, "Send to agent") · footer: commit-message input + state-driven button (`Commit staged & open PR` → `Opening PR…` → `PR #131 open`) + **Reviewer feedback** block (changes-requested, per-review Address/Reply, "Address all with AutoCode").

### 2.6 Cloud (line 1414, `data-screen-label="Cloud"`)
Purpose: cloud-hosted parallel agents. Sections: **ENVIRONMENTS** (3-col grid of repo/branch/status cards) · **RUNNING IN PARALLEL** (task rows with live dots) · **REVIEW QUEUE** (finished work with result summary + Review action).

### 2.7 Agents (line 1493, `data-screen-label="Agents"`)
Purpose: unified grid of all running tasks (local worktrees + cloud VMs). 2-col card grid: title, env/model/elapsed, status pill, current step, **progress bar**, diff stat, files, Pause/Open. Header shows "{n} running".

### 2.8 Automations (line 1529, `data-screen-label="Automations"`)
Purpose: scheduled / event-driven agent runs. Rows with an on/off **toggle switch**, name, schedule badge (mono), "N new" unread badge, description, last-run line, expandable **Run history** (per-run status pill, result, mark-read, archive).

### 2.9 Skills (line 1583, `data-screen-label="Skills"`)
Purpose: reusable slash-commands. Header actions: **Record & replay**, **New skill**. 2-col card grid: `/command` (mono accent), Edit, Run, description, meta.

### 2.10 Settings (line 1618, `data-screen-label="Settings"`, max-width 720)
Purpose: workspace defaults. Sections: **THEMES** (Theme + Direction segmented controls) · **MODEL & HARNESS** (model list + reasoning-effort segmented) · **PERMISSIONS** (3-col policy cards + toggle rows) · **MCP SERVERS** (status rows, auth-expired/reconnect/connecting/toggle states, +Add server) · **PROJECT & CONTEXT** (AGENTS.md edit, Web-search segmented, context-window meter) · **PLAN & USAGE** (compute meter, Manage billing) · **RULES** (`#rules` anchor; path-scoped instruction rows + Add rule) · **MEMORIES** (toggleable learned-fact rows + forget).

### 2.11 Overlays (float above any view)
- **Command palette** (line 1794, `paletteOpen`): centered top modal, search input, item list (`paletteItems`, bg-highlight on active index), footer hints. Dimmed backdrop. Modes: `paletteMode` `cmd`/files.
- **Best of N** (line 1819, `bestOfOpen`): 3-column modal, "same task, 3 models", per-run status/summary/diff/tests, "Pick this".
- **Skill editor** (line 1855, `skillEditOpen`): modal with TRIGGER (readonly) + INSTRUCTIONS textarea, Save/Cancel.
- **Record & replay** (line 1882, `recordingOpen`): modal, pulsing record dot, live captured-steps list, Stop & save / Cancel.
- **Toasts** (line 1904): bottom-right stack, check icon + message, `fadeUp`.

---

## 3. Component catalog

Tokens referenced by name. "States"列 lists interactive variants seen in markup (`style-hover`/`style-active`/conditional styles).

### 3.1 Buttons
- **Primary / accent** (New thread L143, Send L338, Commit/PR L1364): `background:var(--acc)`, `color:var(--acc-ink)`, radius `--r` (pills use `999px`), weight 650. Hover `filter:brightness(1.12)`; active `transform:scale(.98/.92)`.
- **Secondary / bordered** (Swap L485, Review L486, most toolbar buttons): `border:1px solid var(--line)`, `background:var(--panel)`, `color:var(--t2)`. Hover `background:var(--hov);color:var(--t1);border-color:var(--line2)`; active `scale(.97)`.
- **Ghost / icon** (titlebar icons, row `⋯`): 26-38px square, `color:var(--t2/--t3)`, radius 6px. Hover `background:var(--hov);color:var(--t1)`. Close button hover is special: `background:#e5484d;color:#fff` (L133).
- **Toolbar chip buttons** (permission L291 uses `--warn`; Web/Goal/Voice use state-driven `{{ cl/bg/border }}`): 24-28px tall, border `--line`, radius `--r`/7px.

### 3.2 Pills / badges
- **Status badge** (thread rows, agents, cloud): `font-size:9.5-11px;font-weight:650-700`, `color:{{cl}};background:{{bg}}`, `padding:2-3px 7-10px;border-radius:999px`. Color pairs come from token families (`--ok/--ok-soft`, `--warn/--warn-soft`, `--err/--err-soft`, `--acc/--acc-soft`).
- **Env pill** (L468): dot + label + chevron, state-driven border/bg/color.
- **Schedule / scope badge** (L1551, L1762): mono, `--panel2` fill, `--line` border, `--t3` text.
- **Unread count** (bell L107): min 14px circle, `--err` fill, white text, 1.5px `--win` ring.
- **DEFAULT tag** (perm card L1675): `--acc` on `--acc-soft`.

### 3.3 Status dots
7-9px circles, `border-radius:50%`, fill from token or `{{ dot }}`. Animated variants: `pulse` (busy), `spin` SVG (running loader), `blink` (cursor). Ubiquitous in sidebar, home rows, cloud, agents, automations.

### 3.4 Inputs
- **Text input / search** (L150, L1362): `--panel2` bg, `--line` border, radius `--r`, mono for code/commit fields. Focus removes outline (global L31); inline-rename input uses `border:1px solid var(--acc)` (L203).
- **Textarea composer** (L279, L778): transparent bg inside a glass card, no border/resize, 13-14px, line-height 1.5-1.55.

### 3.5 Cards & panels
- **Standard card** (home rows, cloud, agents, skills, automations): `border:1px solid var(--line)`, `background:var(--panel)`, `backdrop-filter:blur(var(--blur))` **[NATIVE]**, radius `--r-lg`. Hover `border-color:var(--line2)` and/or `background:var(--hov)`.
- **Composer card** (L278): `--line2` border, `--glass` bg, blur, `--r-lg`, soft shadow.
- **Popover / dropdown** (menus, mention, model): `--glass` bg + blur, `--line2` border, radius `--r`, `box-shadow:0 16-18px 50-55px rgba(0,0,0,.3-.35)`, `animation:fadeUp .12-.14s`, `z-index` 40-85. **[NATIVE: blurred translucent surfaces.]**
- **Modal** (palette/best-of/skill/record): dim backdrop `rgba(0,0,0,.32-.38)` + `backdrop-filter:blur(2px)` **[NATIVE]**, centered `--glass` card, `--shadow`, `--r-lg`, z-index 90.

### 3.6 Titlebar / tabs / sidebar items
- **Menu-bar buttons** (L47-49): 26px tall, active state `background:var(--hov)` when its menu is open.
- **Editor tabs** (L956-961): 28px, mono 11px; active tab `background:var(--sel);color:var(--t1)`; inactive `color:var(--t3)` hover `--hov`; **dirty dot** = 7px `--warn` circle.
- **Sidebar thread row** (L206): status dot + title + meta (two lines) + optional badge + hover-revealed `⋯` (opacity bound to `t.menuOpacity`). Selected via `{{ t.bg }}`.
- **Pane picker menu** (L497 etc.): "SHOW IN THIS PANE" list with check on the active pane content.

### 3.7 Chat transcript rows (tagged union, `rows` list, L515-733)
Each row branches on a boolean tag; one rendering each:
- `isUser` (L518): right-aligned bubble, `--acc-soft` bg, asymmetric radius (`border-bottom-right-radius:4px`), Reply affordance.
- `isTrigger` (L525): centered muted timestamped line (clock icon).
- `isSchedule` (L532): schedule card with icon, title, cadence, Open.
- `isPlan` (L543): plan card — title, progress, checklist steps (done=strikethrough+check, now=spinner+bold, todo=empty circle), each step expandable to work detail.
- `isAct` (L568): tool-call accordion — chevron + kind icon (read/term/edit) + mono label + colored meta; expands to file list / `<pre>` terminal output / inline diff lines (`d.bg`/`d.cl`/`d.pre`/`d.s`).
- `isDelegate` (L599): subagent-delegation card — "Delegated to N subagents", per-sub row (status icon: running/done/needs-approval/stopped, name, task, read-only tag, model, status), expandable to activity log + **SUMMARY → MAIN THREAD** block + token note + Open-thread; inline approval sub-block (allow-once/deny).
- `isApproval` (L657): approval card — warn icon, "Approval needed", command in mono box, Waiting/Approved/Denied pill, Allow-once/Deny (Enter/Esc), expandable e2e output `<pre>`.
- `isAnswer` (L704): plain answer paragraphs + optional action buttons + Reply + meta.
- `isThinking` (L721): animated `dots` + "Working — …" + Stop button.

### 3.8 Diff / code blocks
- **Editor code lines** (L991+): flex row, 46px right-aligned line-number gutter (`--t3`, `user-select:none`), `white-space:pre`, syntax spans using `--c-*`. Current/peek highlight `background:var(--sel)`; diagnostic line `background:var(--panel2)`.
- **Inline diff (chat / review)** (L588, L1334): rows with 8px `+`/`−` prefix column, per-line `bg`, mono; review-rail diff adds hover `+` comment button and nested comment threads + compose box.
- **Terminal `<pre>`** (L1128): mono, hard-coded ANSI-ish hex colors (`#6ee7b7` green, `#7dd3fc` cyan, `#f87171` red, `#94a3b8` gray, `#c9d1d9` fg) on `#0b0d10`. **[NATIVE: terminal color scheme, blink cursor.]**

### 3.9 Approval card — see 3.7 `isApproval`; also subagent inline approval (L622) and terminal approval pill (L1126).

### 3.10 Toggle switch (L1545, L1685, L1780)
32×18px (or 30×18) track, `border-radius:999px`, `{{ track }}` bg (accent when on), 14px white knob with shadow, `transform:{{ knob }}` slide. Used in Automations, Permissions, Memories, MCP.

### 3.11 Segmented control (L1160 browser size, L1630 theme, L1638 direction, L1658 reasoning, L1729 web, L411 reasoning)
Rounded `999px` container, `--panel/--panel2` bg, `--line` border, 2px pad; segments are pills that flip to `{{ cl }}/{{ bg }}` (accent) when active.

### 3.12 Progress / meter bars
- **Agent progress** (L1512): 4px track `--line`, fill `{{ progW }}`/`{{ progCl }}`, `transition:width .3s`.
- **Context / usage meters** (L1737, L1747): 4px `--line` track, `--acc` fill at fixed %.

### 3.13 Toast (L1906): glass pill, blur, `--line2` border, check icon, `fadeUp`, bottom-right, `pointer-events:none` container.

### 3.14 Resize handles (L264 sidebar, L903 file rail, L1267 split, L1275 review): thin (6-7px) absolutely-positioned strips, `cursor:col-resize`, hover `background:var(--acc-soft)`, `onPointerDown` drag start. **[NATIVE: draggable pane splitters.]**

---

## 4. Interactions & behaviors

**Caveat:** implementations are truncated (see §0). The following is inferred from handler names + `state` + markup conditionals. Names below are the `onClick`/binding identifiers.

### 4.1 Global / window
- `toggleSidebar` (Ctrl+B), `goBack`, `winMin/winMax/winClose`, `closePops` (root click closes popovers), `eatClick` (stopPropagation guard on menus).
- Menu bar: `openFileMenu`/`openViewMenu` (toggle `fileMenuOpen`/`viewMenuOpen`); View menu toggles `chkSidebar/chkExplorer/chkPanel/chkReview`, `resetLayout`.
- `openCmd` opens the command palette (Ctrl+Shift+P / Ctrl+P). Palette: `onPaletteQuery`, `paletteKey` (↑↓ navigate via `paletteIdx`, Enter runs `p.run`, Esc `closePalette`), `paletteMode` toggles command vs file search.
- Notifications: `toggleNotif`, `markAllRead`, `n.open`; `hasUnread`/`unreadCount`/`noUnread` derived from `notifs[].read`.

### 4.2 Navigation / routing
`state.view` selects the main screen (`isHome`…`isSettings`). Sidebar `nav`, thread `t.open`, `backHome`, `gotoSettings`, `openSkills`, etc. mutate `view`/`threadId`. Projects/tasks expand via `pg.toggle` (`pg.open`, chevron `pg.rot`).

### 4.3 Composer (Home & Thread share state `composerHome`/`composerThread`, plus popovers)
- Popover toggles: `togglePopSkills`, `togglePopMention`, `togglePopMode`, `togglePopModel`, `toggleAddHome/Thread`, `togglePopDirBar`. Only one-of pattern implied.
- Pickers mutate `mode` (`modesPop`), `model` (`modelsPop`) + `reasoning` (`reasonings`), `permission` (`cyclePermission`), `webMode` (`cycleWeb`).
- `sendHome`/`sendThread`; `homeKey`/`threadKey` (Enter to send, Shift+Enter newline presumed). Thread send toggles `threadRunning` (send icon ↔ queue/stop icon).
- Attachments: `attachHome`/`attachThread` (`homeShot`/`threadShot`). `@` mention inserts from `mentionFiles`; `/` inserts from `skillsPop`.
- **Queue**: `hasQueue` shows queued messages (`queuedThread`, `q.remove`) that "run after the current turn".
- **Goal mode**: `toggleGoal` sends message as a persistent goal; `goalStrip` shows autonomous-run banner with `goalStrip.edit/stop`.
- Voice dictation: `toggleVoice` (`voiceOn`).

### 4.4 Thread transcript dynamics
- Working indicator (`working.show`, elapsed, tool list). Thinking row with `stopWork`. `stStep`/`toggleStep` expand plan steps; `r.toggle` expands tool-call accordions; subagent `su.toggle`, `su.allow/deny`, `su.openThread`.
- Approvals: `r.allow/r.deny` (Enter/Esc), `r.toggleOut` reveals test output (`approval` state: pending/ok/no).
- Reply affordances quote a message back into the composer.

### 4.5 Editor / IntelliSense demo (the "TRY" chips drive a scripted tour)
State: `ghostDone`, `l22` (`error`→`typing`→`fixed`), `complIdx`, `hoverOn`, `sigOn`, `peekOn`, `hintsOn`.
- `hoverIn/hoverOut/hoverStay` → hover doc card on `venueCloseFor`; `openPeek/closePeek` → peek-definition window; `goSessions/goSessions.ts` navigation.
- Ghost text (L1041): `ghostPending`→ `acceptGhostFn` (Tab) → `ghostDone`.
- Signature help: `toggleSig` (Ctrl+Shift+Space).
- Diagnostic → completion: `startCompletion` transitions `l22error`→`l22typing` (blinking cursor + completion dropdown from `compl`, `it.pick`, `complSel` detail) → `l22fixed` (green highlight).
- Inline edit bar `openInline`/`closeInline` (Ctrl+K), `inlineKey` → generates `inlineHunks`; per-hunk `h.accept`/`h.reject`, `acceptAllHunks`/`rejectAllHunks`.
- `hintsOn` toggles inlay parameter hints; `resetDemo` restarts; `toggleExplorer`/`toggleFileRail` (Ctrl+E) collapse the tree; tabs show dirty dots. `problemsLabel`/`problemsCl` in status bar.

### 4.6 Panes / layout
- `swapPanes` swaps `paneL`/`paneR`; pane-picker `it.pick` sets which content (`chat/editor/terminal/browser/tools`) shows in a pane. `restoreSplit`/`single`, `startSplit` (drag divider, `split` ratio), `showDivider`.
- Resize drags: `startSidebar`, `startFileRail`, `startReviewRail`, `startSplit` (all `onPointerDown`, mutate `sidebarW`/`fileRailW`/`reviewW`/`split`).
- `toggleReview` shows/hides Review rail (`reviewOpen`).

### 4.7 Terminal / Browser panes
- Terminal: `onTermInput`/`termKey` run commands; scrollback is static demo content with `blink` cursor; `termApproval` pill.
- Browser: `reloadBrowser`, `b.pick` device size (`browSegs`), `toggleAnnotate` (annotate mode → `pageClick` drops `annoPins` via `annoSeq`), `a.mention`/`a.remove`/`clearAnnos`/`mentionAllAnnos`, `toggleInspect`, `openExternal`. `hasAnnos`/`annoCount` derived.

### 4.8 Review rail / source control
- `stageAll`, `f.stage`/`f.sel` (staged map `state.staged`), `runReview` → `showReview` findings (`f.dismiss`), diff `d.startComment`→`onCommentDraft`/`d.submitComment`/`d.sendToAgent`/`cancelComment` (`diffComments` map), `onCommitMsg`, `createPR` → `prState` null→creating→open (`prNull`/`prCreating`/`prOpen`), `viewPR`, `rv.address`/`rv.reply`/`addressAllReviews`.

### 4.9 Screen-specific
- Cloud: `newCloudTask`, `t.open`.
- Agents: `a.open`, `a.stop` (pause), `agentRunningCount`.
- Automations: `a.toggle` (on/off, `autos` map), `a.toggleRuns` (expand history), `r.markRead`/`r.archiveRun`, `newAutomation`.
- Skills: `s.edit` (→ Skill editor modal, `onSkillBody`/`saveSkill`), `s.run`, `newSkill`, `startRecord`→Record&replay modal (`stopRecord`/`cancelRecord`).
- Settings: segmented pickers (`t.pick`/`d.pick`/`r.pick`/`w.pick`), `p.pick` permission policy (`permPolicy`), `t.toggle` toggles (`permNet`/`permTests`), MCP `m.reconnect`/`m.toggle` (states error/connecting/toggle), `editAgents`, `addRule`/`ru.edit`, `me.toggle`/`me.forget`, `billing`, `addServer`.
- Best-of-N: `b.choose`/`b.running`/`b.done`, `closeBestOf`.

### 4.10 Animations / effects to reproduce **[NATIVE]**
Spinners (`spin`), pulsing dots (`pulse`), thinking bounce (`dots`), blinking cursors (`blink`), popover/modal entrance (`fadeUp`), width-transition progress bars, toggle knob slides, and implied **streaming/typing** effects (the `l22typing` cursor, terminal cursor, "Working…" states) — the actual timers are in the truncated JS.

---

## 5. Data requirements (per screen → harness data)

| Screen | Live data it renders |
|---|---|
| **Sidebar** | `nav` items (label/count/active); `projectGroups` (name, busy, open, tasks[title,status dot,badge,running]); `flatTasks`; `activeThreads`/`recentThreads` (title, meta, status dot, badge, running/renaming); `recentDirs` (path, branch, meta, current); account (name, plan). |
| **Titlebar** | `notifs` (kind done/input/auto, title, body, time, read); `recentDirs`; unread count. |
| **Home** | `composerHome`; `quickChips`; `homeActive`/`homeRecent` (title, meta, dot, badge, running); `addItems`/`pluginItems`/`appItems`; `skillsPop`; `mentionFiles`; `modesPop`/`modelsPop`/`reasonings`; current `mode`/`model`/`permission`/`webMode`. |
| **Thread** | `curThread` (title, meta); `envLabel`/`envOptions`; diff stat (`+68 −8`); `rows` transcript union (§3.7 — user text, plans w/ steps, tool calls w/ files/term/diff, subagent delegations w/ activity+summary+tokens+model, approvals w/ command+output, answers w/ actions); `working` (elapsed, tools); `subStrip.pills`; `goalStrip`; `queuedThread`; `composerThread`; `composerPlaceholder`/`sendTitle`. |
| **Editor** | `fileTree` (name, dir, pad depth, badge, selection); open tabs + dirty flags; current file source with syntax spans; breadcrumbs; IntelliSense: `compl`/`complSel`, hover doc, peek source lines + loc, signature params, diagnostics; `inlineHunks` (loc, del, add, status); branch, `problemsLabel`; `chips` (tour). |
| **Terminal** | scrollback lines (colored), cwd/branch/sandbox, approval mode, `termInput`. |
| **Browser** | preview URL, device size, rendered page snapshot/DOM, `annoPins` (n, left, top, label), inspect state. |
| **Tools** | `toolActivity` (name, arg, meta, status); `builtinTools` (name, desc, dot); `mcpTools` (name, desc, dot, state). |
| **Review rail** | `reviewFiles` (name, +add/−del, staged); `reviewFindings` (severity, file, title, body); `diffFileName`+`diffLines` (pre, s, bg, comments[]); `commitMsg`; PR state (`#131`, checks); `prReviews` (author, loc, kind, text). |
| **Cloud** | `cloudEnvs` (repo, branch, status, note); `cloudRunning` (title, env, meta, status); `cloudQueue` (title, result, env, meta, kind icon). |
| **Agents** | `agentGrid` (title, env, model, elapsed, status, step, progW, diff, files, running); `agentRunningCount`. |
| **Automations** | `automations` (name, sched, desc, last, enabled, unread, runs[status,result,when,read]). |
| **Skills** | `skillCards` (cmd, desc, meta). |
| **Settings** | theme/direction/reasoning selections; `modelsPop`; `permCards`+`permToggles`; `mcpRows` (name, desc, state); AGENTS.md; web mode; context-window (148k/400k); plan usage (62%); `rules` (name, scope, body); `memories` (text, on). |
| **Overlays** | `paletteItems`; `bestOfRuns` (model, status, summary, diff, tests); `skillEdit`/`skillBody`; recording steps; `toasts`. |

Concrete demo fixtures embedded in `state` (lines 1945-1963) that indicate expected shapes: `notifs`, `memories`, `rules`, and scalar defaults (`workspace:'cyberstation-spa'`, `mode:'Worktree'`, `model:'AC-1 High'`, `reasoning:'High'`, `commitMsg`, `permission:'Full access'`, `permPolicy:'balanced'`).

Recurring domain theme across all demo data: fixing a "booking double-charge on overlap" in a `cyberstation-spa` repo (`pricing.ts`, venue-close clamping) — useful as the canonical test fixture when wiring RPC.

---

## 6. Differences from v1

v1 = `IDE with intellisense redesign/AutoCode.dc.html` (137 919 bytes, **complete**, closes with full method bodies). v2 = 262 144 bytes but **truncated** (markup complete; script methods missing).

### 6.1 Tokens — essentially identical
The `body` token block (line 17) is **byte-for-byte the same** in v1 and v2 (same colors, surfaces, radii, `--blur:20px`, syntax `--c-*`, JetBrains Mono webfont, desktop gradient, `backdrop-filter:blur(28px) saturate(1.25)` window). No token additions/removals detected. v1 also declares `glass/mono/warm × dark/light` palettes. So the visual language is unchanged; v2 is a scope/feature expansion, not a re-skin.

### 6.2 Screens — v2 adds a lot
v1 `data-screen-label` set: **Titlebar, Sidebar, Home, Thread, Editor, Review rail, Automations, Skills, Settings** (9). Note v1's Editor is a single inline pane inside Thread (label at L444), and there is **no pane pool / swap / split**.

v2 screen labels: Titlebar, Sidebar, Home, Thread, **Chat**, Editor, **Terminal**, **Browser**, **Tools**, Review rail, **Cloud**, **Agents**, Automations, Skills, Settings (15).

Added in v2 (absent in v1, confirmed by grep — all 0 hits in v1): **Cloud** screen, **Agents** grid, **Command palette**, **Best-of-N** modal, **Terminal** pane, **Browser** pane (with annotation pins), **Tools** pane, **Skill editor** modal, **Record & replay** modal, **Notifications** dropdown, and the **multi-pane workspace** (`swapPanes`, pane-picker menus, split divider, chat/editor as swappable pane contents). v2's Review rail also gains AI-review findings, per-line diff comment threads, PR-state machine, and reviewer-feedback block (`reviewFindings`/`prReviews`/`Reviewer feedback` — 0 in v1).

Retained/expanded from v1: toasts exist in both (v1 has 5 refs). Home, Sidebar, Automations, Skills, Settings, and the IntelliSense editor demo carry over with the same handler vocabulary.

### 6.3 Chrome tweaks
- Titlebar height **46px → 40px** (v1 L39 vs v2 L39); v2 restructures it around a centered command-palette search trigger and adds File/View/Help menus + notifications; v1's titlebar had simpler content and a round avatar swatch.
- Sidebar width still defaults 242; v2 makes it resizable (`startSidebar`) and adds PROJECTS/TASKS grouping + per-row `⋯` menus + inline rename (richer than v1).

### 6.4 Net
v2 is a superset: same design tokens and IntelliSense editor, but reorganized Thread into a **swappable multi-pane workspace**, and added **cloud/agents/tools/terminal/browser** surfaces, a **command palette**, **best-of-N**, and **richer review/PR** flows. The single biggest porting risk is that **v2's behavior layer is not in the file** — use v1's complete script for shared handlers and treat v2's new surfaces' behavior as design-intent-only.

---

## 7. Web-specific techniques flagged for native (GPUI) equivalents

- **`backdrop-filter: blur()`** — window frame (28px+saturate), every popover/menu/modal, sidebar/review rail, cards, toasts. Pervasive; GPUI needs a real blur-behind or an approximated translucent fill. This is the single most load-bearing web effect in the design.
- **CSS `@keyframes`** — `spin/blink/pulse/fadeUp/dots/shimmer` (§1.5) → native animation timers.
- **Google Fonts webfont** (JetBrains Mono, line 12) → bundle the font; never fetch at runtime.
- **`-webkit-app-region: drag/no-drag`** (titlebar) → native window-drag region.
- **`-webkit-scrollbar` / `::selection`** styling → native scroll + selection theming.
- **`radial-gradient` ambient desktop** + translucent inset window (`inset:20px`, frameless) → native gradient layer + custom window shape/shadow.
- **`position:fixed/absolute` popover anchoring** (menus positioned by `top/left/right` offsets relative to triggers) → native anchored-overlay/popup positioning.
- **`transform:scale()` active-press feedback** and **`transition`** on hover/width → native press states and animated layout.
- **`text-decoration: underline wavy`** (diagnostics, L1075) and **dotted underline** (hover ident) → native squiggly/underline rendering in the code view.
- **Pointer-driven resize strips** (`onPointerDown` + `cursor:col-resize`) → native splitter widgets.
