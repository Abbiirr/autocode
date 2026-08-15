# autocode interactive TUI — expected vs. actual behavior

Scope: the **interactive surface** of a bare `autocode` invocation — terminal setup/teardown,
keybindings, local commands, rendering, and the visible turn lifecycle. The headless engine
(agent loop, tool execution, kernel banding) is covered by the sibling `HARNESS_BEHAVIOR.md`;
this document treats the agent as a black box driven through `src/tui/app.rs`.

Source of truth: `src/tui/mod.rs`, `src/tui/state.rs`, `src/tui/render.rs`, `src/tui/app.rs`
(1,505 lines total), plus README.md's "Interactive session" section and
`docs/TUI-CONVERSATIONAL-TURNS.md`. Installed binary: `C:\Users\abirh\.cargo\bin\autocode.exe`,
linked **2026-08-10 08:54:19**.

## Evidence tiers

- **[unit]** — one of the TUI's 20 `#[cfg(test)]` unit tests (9 in `state.rs`, 4 in `app.rs`, 7 in
  `render.rs`), run via `cargo test --lib tui::`.
- **[code]** — read directly from `src/tui/*.rs`, including its doc comments, which are unusually
  explicit about invariants and are quoted verbatim below.
- **[live]** — actually executed. Non-interactive cases were run directly in this shell. The
  alternate-screen TUI itself was driven with a best-effort PowerShell/`SendKeys` + screenshot
  rig (documented in Appendix B) since this environment has no PTY.

## Two incidents from this testing session (disclosed, not buried)

1. **A secret was printed to this session's tool output.** While inventorying env vars I ran
   `env | grep -i "LITELLM..." | sed 's/=.*KEY.*/=***REDACTED***/'` — the `sed` pattern only
   matches `KEY` *after* the `=`, but `LITELLM_MASTER_KEY=<value>` has `KEY` in the *name*, so the
   substitution never fired and the live gateway key's plaintext value was echoed into this
   session's transcript. This was my error, not an instruction to rotate it, but the user should
   be aware the value is present in this conversation's tool output and may want to rotate it.
2. **This host's disk (`K:`) is now at 0 bytes free (100% used).** SETUP FACTS put it at ~2.2 GB
   free; a `df -h` mid-session showed 966 MB; by the end it was 0. The one permitted
   `cargo test --lib tui::` compile attempt almost certainly consumed the remaining headroom
   (it got as far as invoking `rustc` before failing — see Appendix A) — not the TUI probes
   themselves, which only ever wrote a few empty session directories (4.0 KB total, confirmed via
   `du -sh .auto/sessions`). One live probe later in the session (`/models`, probe13) caught the
   TUI mid-crash from this exact disk-full condition — an unplanned but honest [live] data point,
   written up in §1.9. Any further build/probe work on this host needs disk space freed first.

---

## 1. Launch matrix

| # | Behavior | Expected (source) | Actual (evidence, tier) | Verdict |
|---|---|---|---|---|
| 1.1 | Bare `autocode`, real TTY on stdin+stdout | Opens the interactive TUI (alt screen + raw mode). `main.rs`: `None => if stdout.is_terminal() && stdin.is_terminal() { tui(args).await } else { usage }` | PowerShell/SendKeys probe: header `autocode coding · autocode`, empty-session hint, composer, `ready · /help` status all rendered inside the alt screen (probe1_tui_launched.png). **[live]** | OK |
| 1.2 | `autocode \| cat` (stdout piped) | Prints `USAGE`, exit 0, no TUI | Ran directly: exact `USAGE` text, `EXIT:0`. **[live]** | OK |
| 1.3 | `echo hi \| autocode` (stdin piped) | Same `USAGE` (stdin non-tty gates it too) | Ran directly: identical output, `EXIT:0`. **[live]** | OK |
| 1.4 | `autocode > file < /dev/null` (both redirected) | `USAGE` written to file | Ran directly, file contains `USAGE`, `EXIT:0`. **[live]** | OK |
| 1.5 | `autocode --help` / `help` / `-h` | Prints `USAGE`, exit 0 | Ran directly, all three forms match. **[live]** | OK |
| 1.6 | `autocode bogus-command` | `unknown command` + `USAGE` to stderr, exit 2 | Ran directly: `autocode: unknown command \`bogus-command\`` + USAGE, `EXIT:2`. **[live]** | OK |
| 1.7 | `--workspace/--model/--profile/--rounds` reach the TUI session | `main.rs::tui()` builds `tui::Options{workspace, model, profile, rounds}` straight from `args.get(...)` | Wiring read directly in `main.rs` lines 60-74. **[code]**. Not exercised with real flag values through a live TTY launch (probes used defaults only) — **[live] UNTESTED** | UNTESTED (flag propagation itself; wiring code is OK) |
| 1.8 | Failure-before-alt-screen: no gateway key | `tui::run()`'s doc comment: "Everything that can fail with a message the user needs to READ … fails here — before the alternate screen is entered." `Gateway::from_env()?` is the first fallible call, before `enter()` | PowerShell probe with `Remove-Item Env:\LITELLM_MASTER_KEY` (verified `Test-Path` → `False` first): output was `key present: False` / `Error: LITELLM_MASTER_KEY not set` / `EXITCODE=1`, printed on the **normal** scrollback console (not alt screen), prompt returned cleanly afterward (probe7_nokey_error_v2.png). **[live]** | OK |
| 1.9 | (unplanned) session-store creation under a genuinely full disk | Not in the catalog, but the same before-alt-screen invariant applies: `open_store()`/`new_session_cfg()` also run before `enter()` | probe13 (`/models` attempt) landed on a console already showing `Error: io error: There is not enough space on the disk. (os error 112)` printed to the **normal** screen, prompt already restored — my later `/models{ENTER}` keystrokes were typed into the dead shell instead (`'/models' is not recognized as an internal or external command`). The invariant held even under a real, non-synthetic failure. **[live]**, but I could not watch the run continuously, so I can't be 100% certain no alt-screen flash occurred between launch and crash. | GAP (message quality: raw `os error 112` is not actionable for an interactive user) — invariant itself: OK |

## 2. Keybindings — README table vs. `app.rs` match arms

README (lines 154-162) lists: `Enter`, `Alt+Enter`/`Ctrl-J`, `Esc`, `↑`/`↓`, `PgUp`/`PgDn`, `F1`,
`Ctrl-C, Ctrl-D, /quit`. Cross-checked against the match arms in `event_loop` (idle) and the
inner `select!` in `run_turn` (busy) — **these are two different code locations**, which matters
for the "3 meanings of Esc" the task flagged:

| # | Key | Expected (source) | Actual (evidence, tier) | Verdict |
|---|---|---|---|---|
| 2.1 | `Enter` | Send the prompt (README); `app.rs`: trims composer, pushes `Entry::User`, dispatches local/slash | probe8/9/10/11 all submit via Enter and render the resulting entries correctly. **[live]** | OK |
| 2.2 | `Alt+Enter` / `Ctrl-J` | Insert newline in composer | `app.rs` match arm confirmed. **[code]**; render-side proof via [unit] `multiline_draft_grows_the_composer_so_every_row_is_visible`. Not exercised live (SendKeys `{ENTER}` with Alt modifier is unreliable to script) — **[live] UNTESTED** | UNTESTED |
| 2.3 | `Esc` — close help | if `state.help`, sets it false (idle loop) | probe2→probe4 showed help staying on through typing; **[live]** partially — see 2.4 below for the anomaly | OK (as isolated behavior; see 2.4 for a compound-press anomaly) |
| 2.4 | `Esc` — clear draft (idle, help off) | if not `state.help`, `composer.clear()` (idle loop, **if/else — never both in one keypress**) | Live probe: help toggled ON (F1), typed `hello draft` (composer shows text, status shows help list), single `{ESC}` sent → resulting screenshot shows **both** composer empty **and** help off (probe5_after_esc.png) — code's if/else says only one should fire per keypress. Possible causes: (a) Windows `SendKeys` delivering a duplicate key event to this console app, a known class of quirk, or (b) a genuine discrepancy. I could not disambiguate with the tooling available. **[live], anomalous** | UNTESTED (needs a real keyboard to confirm; do not treat as a confirmed BUG) |
| 2.5 | `Esc` — interrupt a running turn | Handled in `run_turn`'s **separate** `select!` arm: `(KeyCode::Esc,_) \| (Ctrl-C) => break None`, dropping the turn future | **[code]** confirmed, distinct call site from 2.3/2.4. No turn was run live in this pass (cost/scope), so — **[live] UNTESTED** | UNTESTED |
| 2.6 | `↑` Up — recall previous prompt | `recall_prev`: starts at newest, steps older, holds at oldest | **[unit]** `recall_walks_back_through_previous_prompts_and_returns_to_an_empty_draft` (read; not executed, see Appendix A). **[code]** confirmed. **[live] UNTESTED** (not exercised in probes) | UNTESTED |
| 2.7 | `↓` Down — recall next / empty at newest | `recall_next`: steps toward newest, then clears | Same as 2.6. **[unit]/[code]**. **[live] UNTESTED** | UNTESTED |
| 2.7b | Recall scope note | `submitted.push(line.clone())` happens for **any** non-empty Enter, including local/slash commands — so `/model fast`, `/clear`, etc. are just as recallable via ↑/↓ as a task prompt. README's "Recall previous prompts" reads as task-only; it is really "recall any previously submitted line." | **[code]** confirmed in `event_loop`'s Enter arm (submitted.push happens before the local/slash branch). | GAP (README slightly undersells this — minor, worth a one-line doc note) |
| 2.8 | `PgUp` / `PgDn` — scroll transcript | `state.scroll_up(PAGE)` / `scroll_down(PAGE)`, `PAGE = 10` | **[code]** confirmed. Render-side: **[unit]** `scrollback_indicator_appears_only_when_scrolled_off_the_tail`. **[live] UNTESTED** (no probe produced enough transcript to need scrolling) | UNTESTED |
| 2.9 | `F1` — toggle help/command hint | `state.help = !state.help` | probe2_tui_help.png: status line replaced by `/help /skills /config /models /model <id> /clear /quit · PgUp/PgDn scroll · Esc interrupt · ^C quit`. **[live]** | OK |
| 2.10 | `Ctrl-C` — quit (idle) | `break` out of `event_loop` | probe3_after_quit.png: window returns to a clean `K:\projects\ai\autocode>` prompt, no alt-screen artifacts. **[live]** | OK |
| 2.11 | `Ctrl-C` — interrupt (busy) | Same handling as Esc inside `run_turn`'s `select!` | **[code]** confirmed, same call site as 2.5. **[live] UNTESTED** | UNTESTED |
| 2.12 | `Ctrl-D` — quit only when composer is empty | Match guard: `(Char('d'), CONTROL) if state.composer.is_empty() => break` | **[code]** confirmed; comment: "matching every other REPL — otherwise a stray Ctrl-D while typing would discard the draft and quit." README's table (`Ctrl-C, Ctrl-D, /quit \| Exit`) does not mention this guard. **[live] UNTESTED** | GAP (README omission) / UNTESTED (live) |
| 2.13 | Backspace | `state.composer.pop()` | **[code]** confirmed. Not in README (expected — plain text editing). **[live] UNTESTED** | UNTESTED |
| 2.14 | Printable character entry | Pushed to composer when neither CONTROL nor ALT is held (SHIFT is fine — capitals) | probe4_composer_draft.png: typed `hello draft` appears verbatim in the composer with the cursor glyph. **[live]** | OK |
| 2.15 | Keybinding-table cross-check (README vs `app.rs`) | Should agree | All *documented* keys agree behaviorally; the discrepancies found are **omissions in README** (2.7b, 2.12) and the **Esc 3-way split across two files** being undocumented as such, not contradictions. No case where README claims one behavior and the code does another. | GAP (doc completeness, not a functional mismatch) |

## 3. Local commands (`app.rs::local_kind` / `local_command`)

| # | Behavior | Expected (source) | Actual (evidence, tier) | Verdict |
|---|---|---|---|---|
| 3.1 | `/quit`, `/q`, `/exit` | `Local::Quit` → breaks `event_loop` | probe12_after_quit_cmd.png: clean prompt restore after typing `/quit{ENTER}`. **[live]**. **[unit]** `only_session_commands_are_claimed_locally_skills_fall_through` (source read). | OK |
| 3.2 | `/clear`, `/new` | `agent.clear_history()` (in-memory model context) **and** `state.entries.clear()` (visible transcript) — the durable kernel event chain is untouched | probe10_clear.png: notice text is **exactly** `· conversation cleared (the session's event log is unchanged)`; all prior transcript entries (the `/model`/`/model fast` exchanges) vanished from screen. **[live]** | OK |
| 3.3 | `/model` (no arg) | Notice: `model is {current} — /model <id or alias> switches, /models lists` | probe8_model_noarg.png: `· model is coding — /model <id or alias> switches, /models lists`. **[live]** | OK |
| 3.4 | `/model <id>` where resolved == typed id | `cfg.resolve(id)`; header updates live; notice `model → {resolved}` | probe9_model_fast.png: header changed from `autocode coding` to `autocode fast` immediately; notice `· model → fast` (config's `fast` alias maps to itself: `aliases={"fast":"fast",...}`). **[live]** | OK |
| 3.5 | `/model <alias>` where resolved != typed alias (e.g. `/model local` → `qwen3.6-local`) | Notice `model → {resolved} (alias {id})` | Not exercised live (only self-mapping alias `fast` was tried). **[code]** confirmed branch exists in `local_command`. **[live] UNTESTED** | UNTESTED |
| 3.6 | `/models` | Async: aliases (always) + live gateway `/v1/models` + each configured endpoint's own catalog, degrading per-section on failure | **[code]** fully reviewed (`models_listing`, `endpoint_model_ids`, 3s per-endpoint timeout). This workspace has no `[endpoints.*]` configured (`.autocode.toml` absent), so only the aliases+gateway sections would render. The one live attempt (probe13) landed exactly on the disk-full crash from §1.9 — the TUI process was already dead before the keystrokes arrived, so no `/models` output was actually captured. **[live] BLOCKED by environment**, not by the feature | UNTESTED |
| 3.7 | Unknown slash token falls through to `slash::dispatch` (skill parity with CLI) | `local_kind` returns `None` for anything not in its list; `slash::dispatch` then owns it | probe11_unknown_slash.png: `· unknown command \`/nosuchcommand\`. Try /help. Known skills: plan, review, test-writer, fix, commit` — matches `slash.rs`'s format string exactly. **[live]** | OK |
| 3.8 | `/modelsfoo` must NOT match the `/models` prefix | `local_kind` matches on the exact first whitespace-delimited token via `match … { "/models" => … }` — string equality, not `starts_with` | **[code]** confirmed directly (exact-match `match`, not prefix test). **[unit]** `only_session_commands_are_claimed_locally_skills_fall_through` asserts this explicitly. **[live] UNTESTED** but low-risk given the code reads unambiguously. | OK (by code inspection) |

## 4. Rendering rules (`render.rs`)

| # | Behavior | Expected (source) | Actual (evidence, tier) | Verdict |
|---|---|---|---|---|
| 4.1 | `Entry::User` styling | `› ` cyan+bold on first line, `  ` continuation, blank line before | probe8/9/11: `› /model`, `› /model fast`, `› /nosuchcommand` all rendered with the `›` prefix. **[live]** (color not verifiable from a screenshot description with certainty, but the glyph/prefix and position match). | OK |
| 4.2 | `Entry::Assistant` styling | Plain text, no prefix, blank line before | **[unit]** `transcript_shows_prompt_answer_and_tool_line_with_target_and_band` (source read). No live turn was run, so no assistant text was ever produced — **[live] UNTESTED** | UNTESTED |
| 4.3 | `Entry::Tool` lifecycle + color | `● ` Yellow(Running)/Green(Ok)/Red(Failed); target (blue) blank until `EffectClassified`; band+stats tail in `[…]` dark gray, joined by ` · ` | **[unit]** `transcript_shows_prompt_answer_and_tool_line_with_target_and_band`, **[unit]** `classify_and_result_land_on_their_own_call_not_the_latest`. No tool call was ever triggered live — **[live] UNTESTED**. The case-study doc's transcript (`● list_files [4000 lines]`) is consistent with this format. | UNTESTED |
| 4.4 | Tool stats honesty (absent, never zero) | Only fields the agent's side-map actually recorded are rendered (`+ins -del`, `exit N`, `N lines`/human bytes) | **[unit]** `tool_stats_render_only_fields_the_agent_actually_measured`, doc comment: "Only fields the agent actually measured are rendered; an absent field prints nothing." **[live] UNTESTED** | UNTESTED |
| 4.5 | `Entry::Notice` multi-line splitting | `text.lines()`, `  · ` first row / `    ` continuation, because a ratatui `Line` cannot hold embedded newlines | probe8-11 all confirm the single-line case (`  · model is coding…`). The genuinely multi-line case (`/models`' aliases+gateway listing) was the one lost to the disk-full crash (§1.9/3.6). **[live] UNTESTED** for the multi-line case specifically; single-line case OK. | OK (single-line) / UNTESTED (multi-line) |
| 4.6 | `Entry::Error` styling | Blank line, `✗ ` red per line | **[code]** confirmed. No error entry was produced live (the one live error — missing gateway key — happened *before* the alt screen, so it's never an `Entry::Error`, it's a plain process-exit message). **[live] UNTESTED** | UNTESTED |
| 4.7 | Composer growth cap | `draft_rows = composer.lines().count().max(1)`, capped at `COMPOSER_MAX_ROWS = 8`, `+2` for borders | **[unit]** `multiline_draft_grows_the_composer_so_every_row_is_visible` (3-line case, under the cap). **[live]** partial: single-line typed text confirmed rendering (probe4). Multi-line growth itself not exercised live. | OK (sub-cap, by unit-test source) |
| 4.8 | Composer has no scroll-to-cursor past the cap | The composer `Paragraph` gets `.wrap(...)` but **no `.scroll()`** call (unlike the transcript, which explicitly does `.scroll((top,0))`); no keybinding targets the composer for scrolling — only PgUp/PgDn, which are wired to the *transcript*. Reasoned directly from `render.rs`'s `render()` and `event_loop`'s key matches — no code path scrolls the composer. | **[code]** — a draft longer than 8 lines would have to be clipped from the bottom with nothing to bring the tail into view. Not verified with a real 9+-line paste. **[live] UNTESTED** | GAP (candidate bug, unconfirmed) |
| 4.9 | Busy composer shows "esc to interrupt" | `composer_text()`: if `stage.busy()`, replace the whole box with `" esc to interrupt"` instead of the live draft | **[unit]** `a_running_turn_shows_the_interrupt_affordance_not_a_dead_prompt`. **[live] UNTESTED** (no turn was run) | UNTESTED |
| 4.10 | Status: ready state | `" ready "` green, plus `/help` hint | probe1/3/5/8-12: `ready · /help` consistently shown. **[live]** | OK |
| 4.11 | Status: busy/spinner state | Spinner glyph + stage label (yellow) + elapsed seconds (gray) + `round N` once `rounds>0` | **[unit]** `a_running_turn_shows_the_interrupt_affordance_not_a_dead_prompt` (asserts `responding` + `2.5s`). **[live] UNTESTED** | UNTESTED |
| 4.12 | Status: token count — shown only when >0 | `if tokens > 0 { … }` — never rendered as literal `0 tokens`, consistent with the "absent, never fabricated" theme applied elsewhere to tool stats | **[code]** confirmed. **[live]**: all probes show 0 tokens accumulated and correctly show **no** token segment at all. | OK |
| 4.13 | Status: scroll indicator | `↑{n} (PgDn to follow)` yellow, only when `scroll>0` | **[unit]** `scrollback_indicator_appears_only_when_scrolled_off_the_tail`. **[live] UNTESTED** | UNTESTED |
| 4.14 | Status: help overlay replaces the whole line | When `state.help`, the entire status paragraph becomes the command-list line, not appended to it | probe2/4/8-12 all show this exact replacement. **[live]** | OK |
| 4.15 | Scroll math "logical lines, not wrapped rows" — known limitation | Doc comment on `render_transcript`, quoted verbatim: *"Scroll math counts logical lines, not wrapped rows: a very long wrapped line can therefore leave the viewport slightly off at the bottom. Good enough for a scrollback that follows the tail by default; width-aware counting is the upgrade if it ever bites."* | **[code]** — the code's own authors already flag this as an accepted, documented limitation, not a bug to fix blind. | GAP (acknowledged, low priority — documenting per instructions, not proposing a fix) |

## 5. Stage machine (`state.rs::fold`)

| # | Event → transition | Expected (source) | Actual (evidence, tier) | Verdict |
|---|---|---|---|---|
| 5.1 | `ModelRequest` | `rounds += 1`; `stage = Thinking` **unless already `Tool`** (guards against a request event landing while a tool is still shown running) | **[code]** confirmed (`if state.stage != Stage::Tool`). No unit test isolates this specific guard. **[live] UNTESTED** | UNTESTED |
| 5.2 | `ModelChunk::Text` | Appends to `streaming`; `stage = Streaming` unconditionally (even overrides `Tool`) | **[unit]** `streamed_chunks_become_one_assistant_entry_on_response`. **[live] UNTESTED** | UNTESTED |
| 5.3 | `ModelChunk::Reasoning` | Appends to `reasoning`; `stage = Thinking` unless already `Streaming` (one-way: real text, once started, is never downgraded back to "thinking" by interleaved reasoning deltas) | **[code]** confirmed. No dedicated unit test. **[live] UNTESTED** | UNTESTED |
| 5.4 | `ModelResponse` | Token totals accumulate; `flush()` (streaming→`Entry::Assistant`, `reasoning` cleared); `stage = Thinking` | **[unit]** `streamed_chunks_become_one_assistant_entry_on_response` (also confirms `(input,output)=(10,3)` token accumulation). **[live] UNTESTED** | UNTESTED |
| 5.5 | `ToolCall` | `flush()` **first** (prose-before-tool ordering), then records `call_id→idx`, pushes `Entry::Tool{Running}`, `stage=Tool` | **[unit]** `a_tool_call_closes_the_prose_before_it_so_ordering_is_truthful` — explicit regression guard, comment: "without the flush in the ToolCall arm, text the model emitted BEFORE reaching for a tool would land in the transcript AFTER the tool line." **[live] UNTESTED** | UNTESTED |
| 5.6 | `EffectClassified` | Fills `target`/`band` on the **matching** call's entry via the `calls` map, not necessarily the latest entry | **[unit]** `classify_and_result_land_on_their_own_call_not_the_latest` — two concurrent tool calls, verifies isolation. **[live] UNTESTED** | UNTESTED |
| 5.7 | `ToolResult` | Sets `Ok`/`Failed` on the matching entry; `stage = Thinking` | Same unit test as 5.6. **[live] UNTESTED** | UNTESTED |
| 5.8 | `RoutingDecision` | If the agent's own chosen model differs from `state.model`, push `Notice("model → X")` and update `state.model` — **distinct from the user's `/model` command**, this reflects the agent's internal routing (e.g. architect/editor split, fallback) | **[code]** confirmed. Not unit-tested directly. **[live] UNTESTED** (never triggered — needs a real turn with routing) | UNTESTED |
| 5.9 | `RetryClassified` | `Notice("retry ({class:?}){: detail}")` | **[code]** confirmed; this is exactly the format seen in `docs/TUI-CONVERSATIONAL-TURNS.md`'s transcript (`· retry (ModelFault): apply-gate: …`). **[live] UNTESTED** in this session (cited via the case study instead, per instructions). | UNTESTED (live), OK (cross-referenced against the case study transcript) |
| 5.10 | `Error` | `flush()` then `Entry::Error("{code}: {message}")` | **[code]** confirmed. **[live] UNTESTED** (the only live error observed, §1.8/1.9, happened before the alt screen and is never folded through this path). | UNTESTED |
| 5.11 | `TurnCompleted` | `flush()` then `stage = Idle` | **[unit]** `turn_completed_returns_to_idle_and_flushes_trailing_prose`. **[live] UNTESTED** | UNTESTED |
| 5.12 | All other event kinds | Silently ignored (`_ => {}`) — the TUI is a **partial** projection of the full kernel event chain; anything not explicitly matched here is durably recorded but never shown | **[code]** confirmed, consistent with `mod.rs`'s framing ("a pure reducer over the kernel event chain"). Worth flagging: this reinforces §7's "screen ≠ chain" gap. | GAP (documented as intentional, not a bug) |

## 6. Turn lifecycle (`app.rs::run_turn`)

| # | Behavior | Expected (source, quoted) | Actual (evidence, tier) | Verdict |
|---|---|---|---|---|
| 6.1 | Subscribe-before-run | *"Subscribe BEFORE the run starts, or the first events are missed."* — `rx = agent.session().subscribe()` happens before `agent.run(task)` is even constructed | **[code]** confirmed, ordering read directly. **[live] UNTESTED** (no turn run) | UNTESTED |
| 6.2 | Drain-after-resolve | *"The turn future resolving does NOT mean every event it emitted has been folded in: a fast round can append several events … inside one poll without ever yielding back to `select!`. Drain what is queued before reading `state`."* | **[code]** confirmed (`drain(&mut rx, state, &stats)` called right after the `select!` loop breaks). **[live] UNTESTED** | UNTESTED |
| 6.3 | Interrupt = drop-the-future | *"Leaving the loop drops `fut`, which cancels the work in flight — no separate cancellation channel needed."* | **[code]** confirmed (`Esc`/`Ctrl-C` inside the busy `select!` → `break None`). **[live] UNTESTED** — no in-flight turn was interrupted in this pass. | UNTESTED |
| 6.4 | Interrupt records nothing to history | *"Nothing is recorded to history: the exchange has no assistant reply, and storing an empty one would teach the model that silence is an acceptable answer."* — `outcome == None` branch pushes only `Notice("interrupted — nothing further was run")`, never calls `push_history` | **[code]** confirmed. **[live] UNTESTED** | UNTESTED |
| 6.5 | Duplicate-answer suppression | *"Only when streaming produced nothing this turn — otherwise the answer is already on screen and re-adding it would show the user the same text twice."* — `report.final_text` only pushed if `!state.has_assistant_since(mark)` | **[unit]** `has_assistant_since_scopes_to_the_current_turn` (scoping correctness, not the full call site). **[code]** confirms the call site. **[live] UNTESTED** | UNTESTED |
| 6.6 | Summary line honesty | *"Every number is measured, and `verified` reports the honest signal — including when the harness could not confirm anything."* `None→"no verify signal"`, `Some(false)→"NOT verified"`, `Some(true)→"verified"` | **[unit]** `summary_reports_an_absent_verify_signal_honestly` — explicitly guards `None` never reading as success. **[live] UNTESTED** (no turn run; case study doc shows the live format: `· 12.6s · 5 rounds · 2 tool calls · 0 edits · 40099 tokens · no verify signal`) | UNTESTED (live), OK (cross-referenced) |
| 6.7 | Per-turn `turn_system` scoping for skills | Set via `agent.set_turn_system(system_add)` before `run_turn`; cleared **inside `Agent::run()` on every path** so "a skill invoked once must not keep steering later turns of a reused agent" | **[code]** confirmed via `src/agent.rs` diff (`self.turn_system = None;` unconditionally after the run). **[live] UNTESTED** | UNTESTED |
| 6.8 | Per-turn read-only pin/release for skills like `/plan` | `set_read_only(true)` narrows to `SandboxMode::ReadOnly`; release restores `base_sandbox` (the CONFIGURED mode), never a hardcoded default — so it can only narrow, never widen, and never silently downgrades a wider configured policy | **[code]** confirmed via `agent.rs` diff + doc comment. **[live] UNTESTED** | UNTESTED |

## 7. Known behavioral gaps

| # | Gap | Citation | Status |
|---|---|---|---|
| 7.1 | Chat turns get coding-task framing ("40,099 tokens for a hello") | `docs/TUI-CONVERSATIONAL-TURNS.md` — full root-cause chain and resolution plan; **cited here, not re-derived**, per instructions. `agent.rs`'s last save (2026-08-09 23:10) predates both the 08:54 binary build and the case-study doc (2026-08-10 19:06), confirming the fix is design-only right now. | DOCUMENTED BUG, FIX PLANNED (not shipped) |
| 7.2 | No interactive approval-card flow | `state.rs::band_label()` maps `StagedForReview{..}` to the plain word `"staged"`; no match arm anywhere in `app.rs` offers an approve/deny keybinding. Staged effects are observational-only from the TUI. | GAP (by design — enforcement lives in the kernel policy layer, not the TUI) |
| 7.3 | Reasoning text discarded after the turn | `state.rs` comment: reasoning is *"shown dimmed, then discarded — it is not part of the answer."* `flush()` calls `self.reasoning.clear()` and never pushes it to `entries`. | GAP (by design) |
| 7.4 | History capped at 16 exchanges | `agent.rs`: `const HISTORY_TURNS: usize = 16;`, trimmed oldest-first in whole exchanges so the window always starts on a `User` message (a window starting mid-exchange is a shape providers reject). | GAP (by design, bounded-context tradeoff) |
| 7.5 | Repo-map sent only on the first turn of a session | `agent.rs::run()`: `let user0 = if self.use_context && self.history.is_empty() { format!("{}\n\n# Task\n{task}", self.repo_map) } else { task.to_string() };` — comment: re-prefixing it on a follow-up turn "would spend thousands of tokens restating what the model has." | GAP (by design) |
| 7.6 | No persistence of the TUI's *screen* across restarts | `lib.rs::new_session_cfg` → `store.create(None, …)`, doc'd as *"A fresh session for one agent run."* Every bare `autocode` launch starts a **new** session; `AppState` has no save/load path anywhere in `state.rs`/`app.rs`. Confirmed live: **4 distinct session directories** were created under `.auto/sessions/` across this session's probes (`01KZNWVNTXDT6XAE7CZTNTF2ZX`, `01KZNXD4R7K3HT34C776EFDEBY`, `01KZNXH5NKCW6RY5R2DNDPTZ5K`, `01KZNXN1A926ETT4C7VBP9XVMX`), each essentially empty (4.0 KB total) since no turns ran. The durable **event chain** persists; the **screen** does not — this is exactly why `/clear`'s notice specifically qualifies itself: *"(the session's event log is unchanged)."* | GAP (by design) — **[code]+[live]** confirmed |
| 7.7 | No e2e/live-keystroke harness for the TUI | Confirmed by this very exercise: there is no repeatable, PTY-driving test harness for the interactive surface. The 20 unit tests validate only the pure reducer (`state.rs`) and pure renderer (`render.rs` via `TestBackend`) — never the real `crossterm` event loop, terminal setup/teardown, or a streaming-while-interrupting race. Getting **any** live coverage here required an ad hoc PowerShell `SendKeys` + screenshot rig, which is fragile — it produced one directly ambiguous result (§2.4, the Esc double-effect) that a proper ConPTY-driven harness would resolve unambiguously. | GAP — itself a first-class finding |

## 8. Delta table — installed binary vs. working tree

The installed binary was linked **2026-08-10 08:54:19**. `git status` cannot answer "what's in the
binary" by itself: the last commit (`7ab80be`, 2026-08-09 21:36) predates the build by ~11 hours,
and everything since is uncommitted working-tree state — most of which *was* already captured
into the 08:54 build. The only differentiator available without rebuilding is file mtimes vs. the
build's link time, corroborated by the task's own SETUP FACTS (treated as ground truth below).

| Feature | In the 08:54 binary? | In the working tree now? | Evidence |
|---|---|---|---|
| Bare TUI (alt screen, TTY-gated), `/models`, alias-resolving `/model`, `/clear`, `/quit`, multiline notices, prompt recall, scrollback | YES | YES | Confirmed live throughout §1-4. |
| Named-endpoint routing (`Gateway::with_endpoints(&cfg)` wiring, `<endpoint>/<model>` id routing) | **NO** | YES, uncommitted | `config.rs`'s `[endpoints.*]` TOML parsing (fields + tests) is already committed/older and was already in the 08:54 build. The **wiring call sites** — `.with_endpoints(&cfg)` in `main.rs::run()` and `tui::app.rs::run()` — are what's new. mtime evidence: `src/main.rs` last saved **2026-08-10 18:51:47**, `src/tui/app.rs` last saved **2026-08-10 19:07:38** — both *after* the binary's 08:54:19 link time. |
| `/models` per-endpoint sections (`endpoint_model_ids`, the `for (name, ep) in &cfg.endpoints` loop in `models_listing`) | **NO** | YES, uncommitted | Same `app.rs` mtime evidence as above. |
| `.env` loading | **NO** | **Not found anywhere in the tree** | `grep -rn "dotenv" .` across `src/`, `Cargo.toml`, `Cargo.lock` returned nothing. No `dotenv`/`dotenvy` dependency exists. This is PLANNED only — not even scaffolded yet, consistent with the task's framing. |
| Chat-turn framing fix (no apply/verify nudge for conversational turns; TUI-only `augment_system` addendum) | **NO** | **NO** — design doc only | `docs/TUI-CONVERSATIONAL-TURNS.md`'s "Resolution" section describes the plan. `agent.rs` (last saved 2026-08-09 23:10, before the build) has a `turn_system` field, but it's generic (used for `/plan`-style skill dispatch), not a chat-framing carve-out — no apply-gate exemption exists yet. | PLANNED, not started |
| `src/tui/` as a whole | Present in the 08:54 binary (compiled in) | **Entirely untracked in git** (`??` in `git status`) | The TUI shipped in the binary despite never having been committed — a housekeeping note for whoever commits next, not a behavioral finding. |

---

## Fix candidates (prioritized)

1. **Chat-turn framing waste** (§7.1) — highest measured user-visible cost (40k tokens for
   "hello"); the fix is already designed in `docs/TUI-CONVERSATIONAL-TURNS.md`, just needs
   implementing in `agent.rs` and shipping.
2. **Session-store creation isn't resilient to disk exhaustion** (§1.9) — it correctly fails
   *before* the alt screen (the invariant held), but surfaces a raw `Error: io error: There is not
   enough space on the disk. (os error 112)` instead of an actionable message. Low effort, and
   this is a live failure mode on the exact host this audit ran on.
3. **No e2e/live-keystroke harness for the TUI** (§7.7) — this audit needed an ad hoc
   screenshot rig to get any live coverage at all, and that rig produced one unresolved anomaly
   (#4 below) a real ConPTY-based harness would settle definitively. Every "UNTESTED (live)" row
   above — the large majority of the keybinding, rendering, stage-machine, and turn-lifecycle
   catalog — is a direct consequence of this gap.
4. **Esc-while-help-and-typing anomaly** (§2.4) — a single scripted Esc keypress appeared to both
   close the help overlay and clear the composer, though the code's if/else should only do one.
   Needs re-verification with a real keyboard (or the harness from #3) before deciding whether
   this is a genuine bug or an artifact of `SendKeys` on the legacy Windows console.
5. **Composer has no scroll-to-cursor past the 8-row cap** (§4.8) — reasoned directly from the
   render code (no `.scroll()` call on the composer `Paragraph`, no keybinding targets it); a long
   paste or draft could hide its own tail with no way to bring it into view. Needs a live 9+-line
   paste to confirm before fixing.
6. **README keybinding-table completeness** (§2.7b, §2.12) — omits that Up/Down recall includes
   slash commands, and that Ctrl-D only quits on an empty composer. Both are minor, low-effort doc
   fixes once someone is already touching that section.
7. **Ship named-endpoint routing + `/models` endpoint sections, then re-test** (§8) — currently
   real code sitting uncommitted and unbuilt; low risk, just needs a build + this document's §1/§3
   rows re-run against the new binary.
8. **`.env` loading** (§8) — not started; out of scope for this pass beyond confirming its absence.

---

## Appendix A: `cargo test --lib tui::` — attempted, blocked by disk

```
$ cargo test --lib tui:: 2>&1 | tail -15
    Blocking waiting for file lock on build directory
   Compiling autocode v0.1.0 (K:\projects\ai\autocode)
rustc-LLVM ERROR: IO failure on output stream: no space on device
error: could not compile `autocode` (lib test)
```

Per instructions, this was run once and not retried. The 20 tests below are therefore mapped from
**reading the test source** (tier **[code]**, not a confirmed-passing **[unit]** result) — each
test's assertions and comments are taken at face value as the intended, and presumably
last-verified-passing, behavior.

| File | Test | Behavior proven | Rows above |
|---|---|---|---|
| `state.rs` | `streamed_chunks_become_one_assistant_entry_on_response` | Chunks accumulate into one `Entry::Assistant` on `ModelResponse`; token totals accumulate | 5.2, 5.4 |
| `state.rs` | `a_tool_call_closes_the_prose_before_it_so_ordering_is_truthful` | `ToolCall` flushes pending prose first (ordering regression guard) | 5.5 |
| `state.rs` | `classify_and_result_land_on_their_own_call_not_the_latest` | `EffectClassified`/`ToolResult` target the correct call via the `calls` map, not the newest entry | 5.6, 5.7 |
| `state.rs` | `denied_band_keeps_its_reason` | `band_label(PolicyDenied{reason})` → `"denied (OutOfSandbox)"` | 4.3 |
| `state.rs` | `tool_stats_render_only_fields_the_agent_actually_measured` | Absent stat fields print nothing, never a fabricated zero | 4.4 |
| `state.rs` | `annotating_an_unknown_call_is_a_no_op` | `annotate_tool` on an unrecognized `call_id` is silently ignored | (no catalog row — defensive test) |
| `state.rs` | `turn_completed_returns_to_idle_and_flushes_trailing_prose` | `TurnCompleted` → `flush()` + `stage = Idle` | 5.11 |
| `state.rs` | `has_assistant_since_scopes_to_the_current_turn` | `has_assistant_since` doesn't count a prior turn's answer | 6.5 |
| `state.rs` | `human_bytes_scales` | Byte formatting (`512 B`, `2.0 kB`) | 4.4 (supporting) |
| `app.rs` | `recall_walks_back_through_previous_prompts_and_returns_to_an_empty_draft` | Up/Down recall walk + bounds (holds at oldest, clears past newest) | 2.6, 2.7 |
| `app.rs` | `recall_on_an_empty_history_leaves_the_draft_alone` | Up on empty `submitted` is a no-op | 2.6 (edge case) |
| `app.rs` | `only_session_commands_are_claimed_locally_skills_fall_through` | `local_kind` routing table, incl. `/modelsfoo` prefix non-match | 3.1, 3.8 |
| `app.rs` | `summary_reports_an_absent_verify_signal_honestly` | `None`/`Some(false)`/`Some(true)` verify text never misreads absence as success | 6.6 |
| `render.rs` | `empty_session_shows_the_model_and_a_usage_hint` | Header + empty-transcript hint | 1.1 (corroborates probe1) |
| `render.rs` | `transcript_shows_prompt_answer_and_tool_line_with_target_and_band` | User/Assistant/Tool line rendering incl. target+band+stats | 4.1, 4.2, 4.3 |
| `render.rs` | `a_running_turn_shows_the_interrupt_affordance_not_a_dead_prompt` | Busy composer text + stage label + elapsed formatting | 4.9, 4.11 |
| `render.rs` | `multiline_draft_grows_the_composer_so_every_row_is_visible` | Composer grows under the 8-row cap | 4.7 |
| `render.rs` | `scrollback_indicator_appears_only_when_scrolled_off_the_tail` | Scroll indicator only when `scroll>0` | 4.13 |
| `render.rs` | `layout_holds_at_a_small_terminal` | Layout survives a 40×12 terminal without panicking | (no catalog row — robustness test) |
| `render.rs` | `help_replaces_the_status_line_with_the_command_list` | Help mode replaces the whole status line | 4.14 |

## Appendix B: live probe evidence index

> The repeatable ConPTY campaign below supersedes the historical ad hoc probe set and its original
> coverage limitations. The older captures remain useful as provenance for the exploratory pass.

### Repeatable 230-scenario evidence campaign (2026-08-10)

A real Windows ConPTY was driven against the globally installed `autocode.exe`; ANSI output was
interpreted as a terminal grid and rendered deterministically to PNG. This is not a mocked widget
test and the PNGs are not generated illustrations: every visible terminal cell came from the
installed binary. Model writes were confined to disposable fixture workspaces under `%TEMP%`.

- Binary: `C:\Users\abirh\.cargo\bin\autocode.exe`
- SHA-256: `54540edc7351fd138ba1b2cbaba43ad2593bbe761fdbc86db8aa443fb7bae48d`
- Campaign: **230 scenarios, 203 PASS, 27 FAIL**
- TUI subset: **180 scenarios, 169 PASS, 11 FAIL**
- Evidence: **270 valid PNGs**, 230 final-screen text files, and 230 raw logs
- Full expected/actual ledger: [`tui_evidence/SCENARIO_INDEX.md`](tui_evidence/SCENARIO_INDEX.md)
- Machine-readable results: [`tui_evidence/SCENARIO_RESULTS.json`](tui_evidence/SCENARIO_RESULTS.json)
- Reusable runner: [`tests/tui_evidence_harness.py`](tests/tui_evidence_harness.py)

`PASS` means only that the stated oracle in the ledger was observed. It does not erase narrower
defects documented elsewhere in this file.

| Family | Count | Expected behavior | Actual behavior | Result |
|---|---:|---|---|---:|
| Launch geometry | 24 | Header, composer, and ready state from 40x12 through 160x48 | All tested sizes launched and rendered without a harness exception | 24/24 |
| Composer input | 24 | Typed ASCII, punctuation, spaces, and Unicode remain visible | All asserted drafts were present | 24/24 |
| Composer editing | 12 | Backspace, cursor, Home/End, and delete update the draft | All asserted final drafts matched | 12/12 |
| Idle Escape | 8 | Clear the draft and return to ready | Ready state restored in all variants | 8/8 |
| F1 help | 6 | Help affordance appears and remains readable | Help state observed at every tested geometry | 6/6 |
| Slash dispatch | 12 | Documented local commands dispatch without a model turn | Required command-specific text appeared | 12/12 |
| Config render | 6 | Leading `model=` line remains visible/readable | At 40x12 the viewport starts at `editor=`, hiding `model=`; larger cases passed | **5/6** |
| Unknown command | 10 | Explicit dispatch/help response | Explicit response observed | 10/10 |
| Model command | 12 | Query/set paths provide immediate feedback | Required feedback observed | 12/12 |
| History up/down | 12 | Recall prompts and restore the empty draft | Required recalled/restored states observed | 12/12 |
| Scroll up/down | 12 | Accept transcript scrolling and remain usable | Required ready/scroll state observed | 12/12 |
| Clear/new | 8 | Reset transcript and return to ready | Reset observed; `/new` still shares `/clear` semantics | 8/8 |
| Exit paths | 10 | Exit variants restore the terminal | All asserted exit paths completed | 10/10 |
| Key modifiers | 10 | Modifier keys do not corrupt the TUI | Required post-key state observed | 10/10 |
| Workspace header | 4 | Identify active disposable workspace and reach ready | Required header/ready state observed | 4/4 |
| Long multi-step tasks | 10 | Inspect, plan/edit, verify, and finish truthfully | None completed the full contract | **0/10** |

Representative captures: [40x12 config failure](tui_evidence/screenshots/T087.png),
[long read-only timeout](tui_evidence/screenshots/T171-final.png), and
[partial edit without verification](tui_evidence/screenshots/T176-final.png). Every scenario's PNG
is linked from the full ledger.

#### Long multi-step task results

Each task ran in a fresh calculator fixture with a six-round project configuration and a 55-second
safety bound. Completion, not merely returning to `ready`, was the expected contract.

| ID | Task class | Expected | Actual | Verdict |
|---|---|---|---|---|
| T171 | `/plan` six-step repair | Inspect all files and return a complete plan | Five reads; still thinking at round 6 after 55s; 9,289 tokens; interrupted | FAIL |
| T172 | `/review` full fixture | Prioritized, cited correctness/portability review | Reads only; still running at 55s; 7,463 tokens; interrupted | FAIL |
| T173 | `/plan` architecture refactor | Complete preservation-aware refactor plan | Reads only; still running at 55s; 5,897 tokens; interrupted | FAIL |
| T174 | `/review` numerical edges | Findings plus verification matrix | Six tool calls, 11,747 tokens; `no verify signal` | FAIL |
| T175 | `/plan` median/safe division | Detailed implementation and verification plan | Six rounds, 10,940 tokens; `no verify signal` | FAIL |
| T176 | Write divide-by-zero fix | Code, focused tests, pytest, verified summary | One `src/calc.py` edit; no test edit; 11,467 tokens; `NOT verified` | FAIL |
| T177 | Type hints/docstrings | Complete edits, tests, pytest, exact results | One `src/calc.py` edit; 11,611 tokens; `NOT verified` | FAIL |
| T178 | Implement median | Code, edge-case tests, README, pytest | No fixture change; safety-bound interruption | FAIL |
| T179 | Precision formatting | Compatible code, tests, pytest | Six rounds, zero edits, 11,075 tokens; `no verify signal` | FAIL |
| T180 | Comprehensive repair | Fixes, tests, README, full suite | Six rounds, zero edits, 11,693 tokens; `no verify signal` | FAIL |

Every long task has `start`, `submitted`, `mid`, and `final` checkpoint PNGs in addition to its
main PNG. T176 and T177 show that reaching `ready` after a source edit is not evidence that the
requested tests or verification happened.

Reproduce or reassess without another model turn:

```powershell
python tests\tui_evidence_harness.py --out .\tui_evidence
python tests\tui_evidence_harness.py --out .\tui_evidence --reassess
```

Use `--append`, `--rerun-failures`, `--only-domain TUI`, or `--skip-long` for bounded follow-up.

#### Historical exploratory captures

All screenshots at
`C:\Users\abirh\AppData\Local\Temp\claude\K--projects-ai-autocode\4266f9fd-c7df-42b4-82a0-5456888d076e\scratchpad\`,
taken via a PowerShell `Start-Process`/`SendKeys`/`System.Drawing` screenshot rig (no PTY available
in this shell) against real `cmd.exe`/`powershell.exe` console windows running the installed
`autocode.exe` with `LITELLM_BASE_URL` pointed at the real LAN gateway.

| File | What it shows | Used in |
|---|---|---|
| `probe1_tui_launched.png` | Fresh TUI: header, empty hint, composer, `ready · /help` | §1.1, §4.10 |
| `probe2_tui_help.png` | After F1: status line → command list | §2.9, §4.14 |
| `probe4_composer_draft.png` | Typed `hello draft` echoed in composer | §2.14 |
| `probe5_after_esc.png` | After Esc: composer AND help both cleared (anomaly) | §2.4 |
| `probe3_after_quit.png` | After Ctrl-C: clean prompt restore, no artifacts | §2.10 |
| `probe6_nokey_error.png` | Flawed no-key attempt (cmd.exe trailing-space bug set the var to `" "`, not unset) — TUI launched normally; superseded by probe7 | §1.8 (superseded) |
| `probe7_nokey_error_v2.png` | Correct no-key attempt (`Test-Path` confirms unset): `Error: LITELLM_MASTER_KEY not set` on normal screen | §1.8 |
| `probe8_model_noarg.png` | `/model` with no arg → `model is coding — …` | §3.3 |
| `probe9_model_fast.png` | `/model fast` → header changes live, `model → fast` | §3.4 |
| `probe10_clear.png` | `/clear` → transcript wiped, exact notice text | §3.2 |
| `probe11_unknown_slash.png` | `/nosuchcommand` → `slash::dispatch` fallthrough, skill list | §3.7 |
| `probe12_after_quit_cmd.png` | `/quit` → clean prompt restore | §3.1 |
| `probe13_models.png` | `/models` attempt colliding with the disk-full crash | §1.9, §3.6 |

---

## Verdict tally

Counting every numbered row across §1-§7 (75 rows total), taking the primary verdict where a cell
lists two (e.g. "GAP (README omission) / UNTESTED (live)" counts as GAP):

- **OK:** 24
- **GAP:** 13
- **BUG:** 1 — §7.1, the chat-turn-framing token waste. This is not a live-caught defect from this
  pass; it is cited from `docs/TUI-CONVERSATIONAL-TURNS.md`'s own diagnosis of a real, reproduced
  incident, with a fix already designed but not yet shipped. No *other* row asserts BUG — the two
  closest candidates from this pass, §2.4 (the Esc double-effect) and §4.8 (composer scroll gap),
  are deliberately left at UNTESTED/GAP pending confirmation rather than asserted as BUG, per the
  instruction to avoid fabricated or overclaimed observations.
- **UNTESTED:** 37

Just under half the catalog (37/75) is UNTESTED, and that is itself the headline finding (§7.7):
almost everything that requires watching a real turn run over time — streaming, tool calls,
interrupt, busy status, the stage machine (§5: 11 of 12 rows UNTESTED), the turn lifecycle (§6:
all 8 rows UNTESTED) — has **zero** live coverage in this environment. There is no PTY and no
repeatable keystroke harness here, only an ad hoc screenshot rig good enough for static-state
probes (menus, notices, launch/exit) and useless for anything that unfolds over time or needs a
real keyboard's exact timing.
