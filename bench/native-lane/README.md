# native-lane — benchmark the NATIVE autocode agent

This lane drives `coding-benchmarks` tasks through the **native autocode agent** using the
exact engine + protocol the IDE composer uses: `autocode serve`'s `chat` JSON-RPC over a
WebSocket. It deliberately does **not** use the `autocode run` CLI shortcut — the point is to
exercise the same server path the native IDE runs in-process (`ide-native/src/bridge.rs` →
`autocode::server::serve`).

## Files

- `native-drive.mjs` — Node client (no deps; uses Node's global `WebSocket`, needs Node ≥ 21).
  Starts an `autocode serve` for `--workspace` on an ephemeral port, opens the WS, sends the
  `chat` RPC with the task instruction exactly as the IDE composer would, waits for **genuine
  turn completion**, prints a final-screen-equivalent diagnostic to stderr, then shuts serve down.
- `native-wrapper.sh` — the `run.py --cmd` adapter. Tees drive stderr to a per-workspace log.

## Chat protocol contract (src/server.rs, verified)

| fact | location |
|---|---|
| method `chat`, params `{text}` (IDE sends only `text`; model unset → serve resolves config default `coding`) | server.rs:618-627 |
| result `{run_id, session_id}` | server.rs:653-657 |
| notify `on_run_state {state:"running"}` at start | server.rs:720-724 |
| notify `on_run_state {state:"done"\|"error"\|"cancelled", report}` — **the turn-completion signal** | server.rs:727-736 |
| notify `on_event {session_id, seq, envelope}` — kernel EventEnvelope, verbatim | server.rs:700-704 |
| envelope kind internally tagged `{type: "tool_call"\|"tool_result"\|"turn_completed"\|…}` | auto-events event.rs:318 |
| `report.verified` — honest never-forced verify signal (true only if a command tool ran exit 0 after edits) | IDE/PROTOCOL.md:98-104 |

The drive waits on the terminal `on_run_state` (not a sleep). It never forces a model, mirroring
the composer; the workspace default (`coding`) is what the IDE shows.

## Model policy

None forced — identical to the IDE composer. `serve` resolves the config default (`coding`).
Override for a run with `AUTOCODE_BIN` (binary path) or a config change; do not hard-code a model
here, or the lane stops matching the IDE.

## Environment

- `BENCH_TIMEOUT_S` — wall timeout for the turn (default 1700). `--timeout-s N` overrides.
- `BENCH_LOG_DIR` — where the wrapper writes `native-<ws>.log` (default `/tmp/claude-1000/bench-logs`).
- `AUTOCODE_BIN` — path to the `autocode` binary (default `<repo>/target/debug/autocode`).
- Gateway: inherits `LITELLM_MASTER_KEY` / `LITELLM_BASE_URL` (default `http://localhost:4000`).

## Exit codes (drive + wrapper)

- `0` turn completed (`done`, or `error` — a real agent error is still a genuine completion)
- `2` our own timeout fired (serve killed) → run.py records `agent_timeout`
- `4` startup failure (serve died / could not connect)
- `64` bad usage

## Example run.py invocation

```sh
cd coding-benchmarks
BENCH_TIMEOUT_S=1700 python3 runner/run.py \
  --cmd '/abs/path/auto-code/bench/native-lane/native-wrapper.sh {ws} {instruction}' \
  --out /abs/path/auto-code/ide-bench-evidence/smoke-native.jsonl \
  tasks/bugfix/export-pagination
```

`{ws}` and `{instruction}` are substituted and shell-quoted by run.py — do not add quotes.

## Honesty note

The drive emits a real event histogram and the `report` line. A run that claims `edits>0` or
`commands>0` but shows **0** `tool_result` events is flagged `!! FABRICATION SIGNAL` — correctness
must come from the deterministic tool layer, never the model's self-assessment. A cost-axis caveat:
run.py parses `tokens=N(in A, out B)` from stdout; this lane reports tokens on stderr in a different
shape, so `tok_in`/`tok_out` come back `null` in the jsonl (honest omission, not a fabricated count).
