#!/usr/bin/env node
// sdk-drive.mjs — drive one benchmark task through autocode's SDK transport lane (S4,
// design/SDK-INTEGRATION-PLAN.md §S4/§7). Same spawn/connect/timeout/capture scaffolding as
// bench/native-lane/native-drive.mjs, but drives the `agent.*` SDK-transport RPCs
// (agent.create {transport:"sdk"}/agent.input/agent.terminate) instead of the native `chat` RPC —
// the pattern proven live against a running `autocode serve` during the S2 opencode-adapter proof,
// ported here as the reusable benchmark driver for BOTH sdk providers (codex, opencode).
//
// Protocol facts this client depends on (src/sdk/mod.rs, src/server.rs, verified):
//   * method  "agent.create" params {transport:"sdk", provider, cwd, model}  — src/sdk/mod.rs:145-167.
//     Returns {session:{session_id, transport, provider, model, ...}} (mod.rs:225-237, 300-312).
//     A provider spawn/handshake failure (e.g. quota) surfaces as a JSON-RPC ERROR reply here, not
//     an event — treated as a startup failure below.
//   * method  "agent.input" params {session_id, text}                      — src/sdk/mod.rs:329-343.
//     Returns {accepted, turn_id}; the turn's activity streams back as `on_agent_event` notifications
//     (the SDK-transport analogue of native/PTY's `on_event`).
//   * notify  "on_agent_event" {session_id, seq, event}                    — event.type is the
//     canonical union normalized in src/sdk/provider_event.rs: "turn.started", "turn.completed"
//     (the genuine done-detection signal, provider_event.rs:96-108 / opencode "session.idle" +
//     "session.next.step.failed"->turn.completed-on-fatal, provider_event.rs:318-334),
//     "runtime.error" (provider-asserted fault — provider_event.rs:152-158 codex `error`,
//     opencode step failure), "runtime.warning", "item.*", "content.delta", ...
//   * method  "agent.terminate" params {session_id}                        — src/server.rs:668-671.
//
// Usage:   node sdk-drive.mjs <workspace> <instruction...>
// Env:
//   AUTOCODE_SDK_PROVIDER   "codex" | "opencode"                          (required)
//   AUTOCODE_SDK_MODEL      model id to pass as agent.create's `model`     (optional; opencode
//                           requires "providerID/modelID" when given — src/sdk/mod.rs:253-266 —
//                           omit to take the provider's own resolved default)
//   AUTOCODE_BIN            path to the `autocode` binary (default target/debug/autocode)
//   BENCH_TIMEOUT_S         overall wall timeout, seconds (default 1700, same as native-drive.mjs)
//   BENCH_EVENTS_DIR        durable per-attempt event capture dir (same shape/contract as
//                           native-drive.mjs: {t, dir, ...} JSONL, dir ∈ meta|create_result|
//                           event|input_result|summary)
//
// Exit codes (mirrors native-drive.mjs; the extra 5 is this lane's addition — see
// runner/lib/guards.py INFRA_EXIT_CODES which already reserves {2,3,4,5} as infra-abort):
//   0   turn completed (done, or a provider-reported turn-level error — a turn that genuinely
//       completed is a completion, not an infra abort, same stance as native-drive.mjs)
//   2   our own wall timeout fired (serve killed) — INFRA
//   4   startup failure: serve never came up, OR agent.create itself RPC-errored (spawn/handshake
//       failure, e.g. a quota-exhausted provider that cannot even open a session) — INFRA
//   5   a `runtime.error` event arrived mid-turn (provider-asserted fault, e.g. quota exhaustion
//       that surfaces after create but before any turn.completed) — INFRA, fail-fast rather than
//       waiting out the full wall timeout on a turn that will never complete
//   64  bad usage

import { spawn } from "node:child_process";
import net from "node:net";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { existsSync, mkdirSync, createWriteStream } from "node:fs";

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(SCRIPT_DIR, "..", "..");
const AUTOCODE_BIN =
  process.env.AUTOCODE_BIN || path.join(REPO_ROOT, "target", "debug", "autocode");
const PROVIDER = process.env.AUTOCODE_SDK_PROVIDER || "";
// AUTOCODE_SDK_MODEL wins if set (the explicit smoke/manual-run knob); else fall back to
// BENCH_MODEL, the standard drivebench.py convention (lanes.toml's `bench_model` field is
// exported as BENCH_MODEL — see runner/lib/engine.py, docs/RUNNING.md "Model overrides") so a
// normal lanes.toml entry needs no cmd-string hackery to pin a model.
const MODEL = process.env.AUTOCODE_SDK_MODEL || process.env.BENCH_MODEL || null;

function log(...a) {
  process.stderr.write(a.join(" ") + "\n");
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

async function connectWS(url, deadline) {
  while (Date.now() < deadline) {
    const ws = await tryOpen(url);
    if (ws) return ws;
    await sleep(200);
  }
  return null;
}

async function main() {
  const argv = process.argv.slice(2);
  const workspace = argv.shift();
  const instruction = argv.join(" ");
  if (!workspace || !instruction) {
    log("usage: sdk-drive.mjs <workspace> <instruction...>");
    process.exit(64);
  }
  if (!["codex", "opencode"].includes(PROVIDER)) {
    log(`[sdk-drive] AUTOCODE_SDK_PROVIDER must be "codex" or "opencode" (got: ${JSON.stringify(PROVIDER)})`);
    process.exit(64);
  }
  const timeoutS = (() => {
    const env = parseInt(process.env.BENCH_TIMEOUT_S || "", 10);
    return Number.isFinite(env) && env > 0 ? env : 1700;
  })();

  // ---- durable full-capture sink (same shape as native-drive.mjs) ----------
  let evStream = null;
  const eventsDir = process.env.BENCH_EVENTS_DIR;
  let eventsOut = null;
  if (eventsDir) {
    // Naming MUST match native-drive.mjs's convention exactly: drivebench.py's engine.py
    // independently predicts this same `{parent-dir-basename}.events.jsonl` path (it never reads
    // driver stdout for it) to link the attempt's has_trace/events_path — see
    // runner/lib/engine.py `events_path = events_dir / f"{safe}.events.jsonl"`. A different-lane
    // events_dir already isolates codex-sdk from opencode-sdk (drivebench.py passes one dir per
    // lane), so no provider suffix is needed or wanted here.
    const parent = path.basename(path.dirname(path.resolve(workspace))) || "run";
    const safe = parent.replace(/[^A-Za-z0-9._-]/g, "_");
    eventsOut = path.join(eventsDir, `${safe}.events.jsonl`);
  }
  const capture = (dir, payload) => {
    if (!evStream || evStream.writableEnded) return;
    try {
      evStream.write(JSON.stringify({ t: new Date().toISOString(), dir, ...payload }) + "\n");
    } catch {}
  };
  if (eventsOut) {
    try {
      mkdirSync(path.dirname(eventsOut), { recursive: true });
      evStream = createWriteStream(eventsOut, { flags: "w" });
      evStream.on("error", () => {});
      log(`[sdk-drive] events-out: ${eventsOut}`);
      capture("meta", { workspace, instruction, provider: PROVIDER, model: MODEL, timeout_s: timeoutS });
    } catch (e) {
      log(`[sdk-drive] WARN could not open events-out ${eventsOut}: ${e?.message || e}`);
      evStream = null;
    }
  }

  if (!existsSync(workspace)) {
    log(`[sdk-drive] workspace does not exist: ${workspace}`);
    process.exit(64);
  }
  if (!existsSync(AUTOCODE_BIN)) {
    log(`[sdk-drive] autocode binary not found: ${AUTOCODE_BIN} (set AUTOCODE_BIN)`);
    process.exit(4);
  }

  const port = await freePort();
  const t0 = Date.now();
  log(`[sdk-drive] serve workspace=${workspace} port=${port} provider=${PROVIDER} model=${MODEL || "(default)"} timeout=${timeoutS}s`);
  log(`[sdk-drive] instruction: ${instruction.slice(0, 200).replace(/\n/g, " ⏎ ")}`);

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
    log(`[sdk-drive] serve stopped (${serveExited ?? "killed"})`);
  };

  let timedOut = false;
  const timer = setTimeout(() => {
    timedOut = true;
    log(`[sdk-drive] TIMEOUT after ${timeoutS}s — killing serve`);
  }, timeoutS * 1000);

  const startupDeadline = Math.min(t0 + 30_000, t0 + timeoutS * 1000);
  const ws = await connectWS(`ws://127.0.0.1:${port}/ws`, startupDeadline);
  if (!ws) {
    clearTimeout(timer);
    log(`[sdk-drive] could not connect to serve (${serveExited ?? "still running"})`);
    await shutdown();
    process.exit(4);
  }
  log(`[sdk-drive] connected in ${((Date.now() - t0) / 1000).toFixed(1)}s`);

  // ---- JSON-RPC request/response plumbing ---------------------------------
  let nextId = 1;
  const pending = new Map();
  function send(method, params) {
    const id = nextId++;
    return new Promise((resolve, reject) => {
      pending.set(id, { resolve, reject });
      ws.send(JSON.stringify({ jsonrpc: "2.0", id, method, params }));
    });
  }

  const evCounts = {};
  let runtimeError = null; // {error, will_retry} — set the instant a runtime.error event lands
  let turnCompleted = null; // the turn.completed event payload, once seen
  let resolveOutcome;
  const outcome = new Promise((res) => {
    resolveOutcome = res;
  });

  ws.addEventListener("message", (ev) => {
    let msg;
    try {
      msg = JSON.parse(ev.data);
    } catch {
      return;
    }
    if (msg.id !== undefined && pending.has(msg.id)) {
      const { resolve, reject } = pending.get(msg.id);
      pending.delete(msg.id);
      if (msg.error) reject(new Error(JSON.stringify(msg.error)));
      else resolve(msg.result);
      return;
    }
    if (msg.method === "on_agent_event") {
      const e = msg.params?.event || {};
      capture("event", { params: msg.params });
      const type = e.type || "?";
      evCounts[type] = (evCounts[type] || 0) + 1;
      log(`[event] ${type} ${JSON.stringify(e).slice(0, 300)}`);
      if (type === "turn.completed" && !turnCompleted) {
        turnCompleted = e;
        resolveOutcome({ kind: "turn.completed" });
      } else if (type === "runtime.error" && !runtimeError) {
        runtimeError = e;
        // Fail-fast (SDK-INTEGRATION-PLAN §S4 driver contract): a provider-asserted runtime
        // fault (e.g. quota exhaustion) may never resolve to turn.completed — don't burn the
        // full wall timeout waiting on a turn that will never finish.
        resolveOutcome({ kind: "runtime.error" });
      }
    }
  });
  ws.addEventListener("close", () => {
    resolveOutcome({ kind: "closed" });
  });

  // ---- drive one turn -------------------------------------------------------
  let exitCode = 4;
  let sessionId = null;
  try {
    const createParams = { transport: "sdk", provider: PROVIDER, cwd: workspace };
    if (MODEL) createParams.model = MODEL;
    const createRes = await send("agent.create", createParams);
    capture("create_result", { result: createRes });
    sessionId = createRes?.session?.session_id || null;
    log(`[sdk-drive] session created id=${sessionId} model=${JSON.stringify(createRes?.session?.model)}`);
    if (!sessionId) throw new Error("agent.create returned no session_id");

    const inputRes = await send("agent.input", { session_id: sessionId, text: instruction });
    capture("input_result", { result: inputRes });
    log(`[sdk-drive] agent.input accepted turn_id=${JSON.stringify(inputRes?.turn_id)}`);

    const raced = await Promise.race([
      outcome,
      new Promise((res) => {
        const poll = setInterval(() => {
          if (timedOut) {
            clearInterval(poll);
            res({ kind: "timeout" });
          }
        }, 250);
      }),
    ]);

    if (raced.kind === "turn.completed") {
      exitCode = 0;
    } else if (raced.kind === "runtime.error") {
      log(`[sdk-drive] RUNTIME ERROR: ${JSON.stringify(runtimeError)}`);
      exitCode = 5;
    } else if (raced.kind === "timeout") {
      exitCode = 2;
    } else {
      log(`[sdk-drive] connection closed before turn.completed`);
      exitCode = 4;
    }
  } catch (e) {
    log(`[sdk-drive] startup/create failure: ${e?.message || e}`);
    exitCode = 4;
  }
  clearTimeout(timer);

  // ---- diagnostics ----------------------------------------------------------
  const wall = ((Date.now() - t0) / 1000).toFixed(1);
  log("");
  log(`[sdk-drive] ===== turn summary (${wall}s wall) =====`);
  log(`[sdk-drive] provider=${PROVIDER} session=${sessionId} exit=${exitCode}`);
  log(`[sdk-drive] event histogram: ${JSON.stringify(evCounts)}`);
  if (turnCompleted) log(`[sdk-drive] turn.completed: ${JSON.stringify(turnCompleted)}`);
  if (runtimeError) log(`[sdk-drive] runtime.error: ${JSON.stringify(runtimeError)}`);

  capture("summary", {
    exit_code: exitCode,
    wall_s: Number(wall),
    event_histogram: evCounts,
    turn_completed: turnCompleted,
    runtime_error: runtimeError,
  });
  if (evStream) {
    await new Promise((r) => evStream.end(r));
  }

  if (sessionId) {
    try {
      await send("agent.terminate", { session_id: sessionId });
    } catch {}
  }
  try {
    ws.close();
  } catch {}
  await shutdown();
  process.exit(exitCode);
}

main().catch((e) => {
  log(`[sdk-drive] fatal: ${e?.stack || e}`);
  process.exit(4);
});
