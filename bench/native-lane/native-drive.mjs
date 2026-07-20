#!/usr/bin/env node
// native-drive.mjs — drive one benchmark task through the NATIVE autocode agent using the
// exact engine + protocol the IDE composer uses: `autocode serve`'s `chat` JSON-RPC over a
// WebSocket (IDE/PROTOCOL.md). NOT the `autocode run` CLI shortcut.
//
// Protocol facts this client depends on (src/server.rs, verified):
//   * method  "chat", params {text}            — src/server.rs:618-621. The IDE composer sends
//     only `text`; model is left unset so serve resolves the config default (`coding`), which is
//     what the IDE shows. We deliberately do NOT force a model (mirrors the composer).
//   * result  {run_id, session_id}             — src/server.rs:653-657.
//   * notify  "on_run_state" {run_id, session_id, state:"running"} at start (server.rs:720-724),
//     then {state:"done"|"error"|"cancelled", report} at turn end (server.rs:727-736).
//     >>> The terminal on_run_state is the genuine turn-completion signal. <<<
//   * notify  "on_event" {session_id, seq, envelope} — one kernel EventEnvelope, verbatim
//     (server.rs:700-704). envelope.kind is internally tagged {type: "..."} (auto-events
//     event.rs:318, snake_case): turn_started, tool_call, tool_result, turn_completed, error, ...
//   * report fields: {finished, tool_calls, edits, commands, verified, final_text, wall_ms, ...}
//     (IDE/PROTOCOL.md:95-104). `verified` is the honest never-forced verification signal.
//
// Usage:   node native-drive.mjs <workspace> <instruction...>
//          node native-drive.mjs --workspace <ws> [--timeout-s N] [--events-out FILE] -- <instruction...>
//
// Full-capture (durable evidence): pass --events-out <file>, or set BENCH_EVENTS_DIR (the wrapper
// does this automatically) to write EVERY kernel envelope verbatim as JSONL — one object per line,
// {t, dir, ...} where dir ∈ meta|chat_result|event|run_state|summary — plus the terminal report.
// Capture goes to the FILE only; stdout stays empty so run.py's contract is byte-unchanged.
// Exit:    0 turn completed (done, or error — a real agent error is still a completion)
//          2 our own timeout fired (serve killed)
//          4 startup failure (serve died / could not connect)
//          64 bad usage

import { spawn } from "node:child_process";
import net from "node:net";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { existsSync, mkdirSync, createWriteStream } from "node:fs";

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(SCRIPT_DIR, "..", "..");
const AUTOCODE_BIN =
  process.env.AUTOCODE_BIN || path.join(REPO_ROOT, "target", "debug", "autocode");

function log(...a) {
  process.stderr.write(a.join(" ") + "\n");
}

// ---- arg parsing -----------------------------------------------------------
function parseArgs(argv) {
  let workspace = null;
  let timeoutS = null;
  let eventsOut = null;
  const rest = [];
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--workspace") workspace = argv[++i];
    else if (a === "--timeout-s") timeoutS = parseInt(argv[++i], 10);
    else if (a === "--events-out") eventsOut = argv[++i];
    else if (a === "--") rest.push(...argv.slice(i + 1)), (i = argv.length);
    else rest.push(a);
  }
  // Positional form `<ws> <instruction...>` when --workspace absent.
  if (!workspace && rest.length) workspace = rest.shift();
  const instruction = rest.join(" ");
  if (timeoutS == null) {
    const env = parseInt(process.env.BENCH_TIMEOUT_S || "", 10);
    timeoutS = Number.isFinite(env) && env > 0 ? env : 1700;
  }
  // Durable full-capture sink. Explicit --events-out wins; else BENCH_EVENTS_DIR/<name>.events.jsonl
  // where <name> derives from the workspace's parent dir (per-task unique in run.py's tmp layout:
  // the parent of the `ws` copy is a unique mkdtemp dir). Off entirely when neither is set — the
  // stdout/exit contract is untouched, so run.py keeps working byte-compatibly.
  if (!eventsOut && workspace && process.env.BENCH_EVENTS_DIR) {
    const parent = path.basename(path.dirname(path.resolve(workspace))) || "run";
    const safe = parent.replace(/[^A-Za-z0-9._-]/g, "_");
    eventsOut = path.join(process.env.BENCH_EVENTS_DIR, `${safe}.events.jsonl`);
  }
  return { workspace, instruction, timeoutS, eventsOut };
}

function freePort() {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.on("error", reject);
    srv.listen(0, "127.0.0.1", () => {
      const p = srv.address().port;
      srv.close(() => resolve(p));
    });
  });
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function connectWS(url, deadline) {
  // Readiness via connect-retry (not a fixed sleep): poll until the serve socket accepts.
  while (Date.now() < deadline) {
    const ws = await tryOpen(url);
    if (ws) return ws;
    await sleep(200);
  }
  return null;
}

function tryOpen(url) {
  return new Promise((resolve) => {
    let done = false;
    const ws = new WebSocket(url);
    ws.addEventListener("open", () => {
      if (!done) (done = true), resolve(ws);
    });
    const fail = () => {
      if (!done) (done = true), resolve(null);
    };
    ws.addEventListener("error", fail);
    ws.addEventListener("close", fail);
  });
}

async function main() {
  const { workspace, instruction, timeoutS, eventsOut } = parseArgs(process.argv.slice(2));
  if (!workspace || !instruction) {
    log("usage: native-drive.mjs <workspace> <instruction...>");
    process.exit(64);
  }

  // ---- durable full-capture sink ------------------------------------------
  // Writes EVERY kernel envelope verbatim (one JSON object per line) plus the chat result and
  // every on_run_state (incl. the terminal report). Never fabricates: we only record frames the
  // serve WS actually delivers. Goes to a file only — stdout stays empty, exit code unchanged.
  let evStream = null;
  const capture = (dir, payload) => {
    // Late buffered frames can arrive after the terminal run_state (we end the sink in the
    // diagnostics section); guard writableEnded so a stray write never crashes the turn.
    if (!evStream || evStream.writableEnded) return;
    try {
      evStream.write(JSON.stringify({ t: new Date().toISOString(), dir, ...payload }) + "\n");
    } catch {}
  };
  if (eventsOut) {
    try {
      mkdirSync(path.dirname(eventsOut), { recursive: true });
      evStream = createWriteStream(eventsOut, { flags: "w" });
      evStream.on("error", () => {}); // never let a sink error abort the run/exit contract
      log(`[native-drive] events-out: ${eventsOut}`);
      capture("meta", { workspace, instruction, timeout_s: timeoutS });
    } catch (e) {
      log(`[native-drive] WARN could not open events-out ${eventsOut}: ${e?.message || e}`);
      evStream = null;
    }
  }
  if (!existsSync(workspace)) {
    log(`[native-drive] workspace does not exist: ${workspace}`);
    process.exit(64);
  }
  if (!existsSync(AUTOCODE_BIN)) {
    log(`[native-drive] autocode binary not found: ${AUTOCODE_BIN} (set AUTOCODE_BIN)`);
    process.exit(4);
  }

  const port = await freePort();
  const t0 = Date.now();
  log(`[native-drive] serve workspace=${workspace} port=${port} timeout=${timeoutS}s`);
  log(`[native-drive] instruction: ${instruction.slice(0, 200).replace(/\n/g, " ⏎ ")}`);

  // Spawn `autocode serve` — one workspace per process. Inherit env (LITELLM_* for the gateway).
  const serve = spawn(AUTOCODE_BIN, ["serve", "--workspace", workspace, "--port", String(port)], {
    stdio: ["ignore", "pipe", "pipe"],
    env: process.env,
  });
  let serveExited = null;
  serve.on("exit", (code, sig) => {
    serveExited = sig ? `signal ${sig}` : `code ${code}`;
  });
  const tapServe = (buf) =>
    buf
      .toString()
      .split("\n")
      .filter(Boolean)
      .forEach((l) => log(`[serve] ${l}`));
  serve.stdout.on("data", tapServe);
  serve.stderr.on("data", tapServe);

  let exitCode = 4;
  const shutdown = async () => {
    try {
      serve.kill("SIGTERM");
    } catch {}
    for (let i = 0; i < 30 && serveExited == null; i++) await sleep(100);
    if (serveExited == null) {
      try {
        serve.kill("SIGKILL");
      } catch {}
    }
    log(`[native-drive] serve stopped (${serveExited ?? "killed"})`);
  };

  // Overall wall timeout → kill serve, exit 2. Not the primary completion mechanism.
  let timedOut = false;
  const timer = setTimeout(() => {
    timedOut = true;
    log(`[native-drive] TIMEOUT after ${timeoutS}s — killing serve`);
  }, timeoutS * 1000);

  const startupDeadline = Math.min(t0 + 30_000, t0 + timeoutS * 1000);
  const ws = await connectWS(`ws://127.0.0.1:${port}/ws`, startupDeadline);
  if (!ws) {
    clearTimeout(timer);
    log(`[native-drive] could not connect to serve (${serveExited ?? "still running"})`);
    await shutdown();
    process.exit(4);
  }
  log(`[native-drive] connected in ${((Date.now() - t0) / 1000).toFixed(1)}s`);

  // ---- run one chat turn to completion ------------------------------------
  const evCounts = {};
  let toolResults = 0;
  let toolErrors = 0;
  const lastTools = [];
  let runId = null;
  let report = null;
  let finalState = null;

  const completion = new Promise((resolve) => {
    const finish = () => resolve();
    // Poll for the timeout flag so the wall timer can end the wait without a message.
    const poll = setInterval(() => {
      if (timedOut) {
        clearInterval(poll);
        finish();
      }
    }, 250);

    ws.addEventListener("message", (ev) => {
      let msg;
      try {
        msg = JSON.parse(ev.data);
      } catch {
        return;
      }
      // chat response
      if (msg.id === 1 && msg.result) {
        runId = msg.result.run_id;
        capture("chat_result", { result: msg.result });
        log(`[native-drive] chat accepted run_id=${runId} session=${msg.result.session_id}`);
        return;
      }
      if (msg.id === 1 && msg.error) {
        log(`[native-drive] chat error: ${JSON.stringify(msg.error)}`);
        finalState = "error";
        clearInterval(poll);
        finish();
        return;
      }
      if (msg.method === "on_event") {
        const env = msg.params?.envelope;
        const kind = env?.kind || {};
        const type = kind.type || "?";
        // Verbatim capture of the whole envelope (seq + kind + any payload the kernel carries).
        capture("event", { params: msg.params });
        evCounts[type] = (evCounts[type] || 0) + 1;
        if (type === "tool_call") {
          const tool = typeof kind.tool === "string" ? kind.tool : JSON.stringify(kind.tool);
          lastTools.push(tool);
          log(`[event] tool_call ${tool}`);
        } else if (type === "tool_result") {
          toolResults++;
          const isErr = kind.outcome?.is_error ? " ERROR" : "";
          if (kind.outcome?.is_error) toolErrors++;
          const stat = [
            kind.exit_code != null ? `exit=${kind.exit_code}` : null,
            kind.insertions != null ? `+${kind.insertions}` : null,
            kind.deletions != null ? `-${kind.deletions}` : null,
            kind.bytes != null ? `${kind.bytes}b` : null,
          ]
            .filter(Boolean)
            .join(" ");
          log(`[event] tool_result${isErr} ${stat}`);
        } else if (type === "error") {
          log(`[event] error: ${kind.code || ""} ${kind.message || ""}`);
        } else if (type === "turn_completed") {
          log(`[event] turn_completed finish=${JSON.stringify(kind.finish)}`);
        }
        return;
      }
      if (msg.method === "on_run_state") {
        const st = msg.params?.state;
        capture("run_state", { params: msg.params });
        if (st === "running") {
          log(`[native-drive] run state: running`);
          return;
        }
        // Terminal states — the genuine turn-completion signal.
        if (st === "done" || st === "error" || st === "cancelled") {
          finalState = st;
          report = msg.params?.report || null;
          log(`[native-drive] run state: ${st} (turn complete)`);
          clearInterval(poll);
          finish();
        }
      }
    });
    ws.addEventListener("close", () => {
      if (!finalState && !timedOut) {
        finalState = "closed";
        clearInterval(poll);
        finish();
      }
    });
  });

  // BENCH_CHAT_MODEL pins the chat model for measurement runs (gateway aliases like the
  // `coding` default drift with upstream pool/quota state, which invalidates A/B comparisons —
  // seen live 2026-07-20: `coding` flipped from a local pool to a quota-exhausted cloud chain
  // mid-day). Unset = config default, mirroring the composer, exactly as before.
  const chatParams = { text: instruction };
  if (process.env.BENCH_CHAT_MODEL) chatParams.model = process.env.BENCH_CHAT_MODEL;
  ws.send(JSON.stringify({ jsonrpc: "2.0", id: 1, method: "chat", params: chatParams }));

  await completion;
  clearTimeout(timer);

  // ---- diagnostics ("final screen-equivalent") ----------------------------
  const wall = ((Date.now() - t0) / 1000).toFixed(1);
  log("");
  log(`[native-drive] ===== turn summary (${wall}s wall) =====`);
  log(`[native-drive] final state: ${finalState ?? (timedOut ? "timeout" : "unknown")}`);
  log(`[native-drive] event histogram: ${JSON.stringify(evCounts)}`);
  log(`[native-drive] tools used: ${lastTools.join(", ") || "(none)"}`);
  if (report) {
    log(
      `[native-drive] report: rounds=${report.rounds} tool_calls=${report.tool_calls} ` +
        `edits=${report.edits} commands=${report.commands} verified=${report.verified} ` +
        `finished=${report.finished} tokens=in=${report.input_tokens},out=${report.output_tokens}`,
    );
    if (report.error) log(`[native-drive] report.error: ${report.error}`);
    const ft = (report.final_text || "").trim();
    if (ft) {
      log(`[native-drive] --- final assistant text (last 1200 chars) ---`);
      log(ft.slice(-1200));
    }
    // Fabrication guard: a run that claims edits but shows zero real tool_result events is a
    // fabrication signal (correctness must come from the deterministic layer, not the model).
    if ((report.edits > 0 || report.commands > 0) && toolResults === 0) {
      log(
        `[native-drive] !! FABRICATION SIGNAL: report claims edits=${report.edits} ` +
          `commands=${report.commands} but observed 0 tool_result events`,
      );
    }
  }
  log(`[native-drive] tool_result events observed: ${toolResults} (errors: ${toolErrors})`);

  // Final durable summary record + flush/close the capture sink.
  capture("summary", {
    final_state: finalState ?? (timedOut ? "timeout" : "unknown"),
    wall_s: Number(wall),
    event_histogram: evCounts,
    tool_results: toolResults,
    tool_errors: toolErrors,
    report,
  });
  if (evStream) {
    await new Promise((r) => evStream.end(r));
  }

  try {
    ws.close();
  } catch {}
  await shutdown();

  if (timedOut) exitCode = 2;
  else if (finalState !== "done") {
    // error/closed/unknown — decide whether the turn died on infrastructure (gateway/
    // transport) or genuinely completed with a model-side error. Infra exits 4 so the
    // runner's classify_infra retries instead of recording an honest-looking 0.0
    // (2026-07-20: every gateway 404/410 death was scored as a model failure).
    const errTxt = String(report?.error ?? "");
    const infra =
      !report ||
      /gateway|stream failed|HTTP \d{3}|litellm|ECONN|socket|connect/i.test(errTxt);
    exitCode = infra ? 4 : 0;
  } else exitCode = 0; // done — the turn genuinely completed
  process.exit(exitCode);
}

main().catch((e) => {
  log(`[native-drive] fatal: ${e?.stack || e}`);
  process.exit(4);
});
