#!/usr/bin/env bash
# sdk-wrapper.sh <ws> <instruction...>
#
# Harness adapter for coding-benchmarks/runner/run.py / drivebench.py. Drives an autocode SDK
# transport lane (codex or opencode, per AUTOCODE_SDK_PROVIDER) through `autocode serve`'s
# agent.* RPC with transport:"sdk" — the SDK-transport analogue of
# bench/native-lane/native-wrapper.sh, which drives the native chat RPC. Args arrive
# pre-shlex-quoted from run.py's --cmd template:
#     --cmd '.../sdk-wrapper.sh {ws} {instruction}'
#
# stderr (progress + final-screen diagnostics) is tee'd to a per-workspace log and also passed
# through; the drive's exit code is propagated (0 done, 2 timeout, 4 startup failure, 5
# provider runtime.error — see sdk-drive.mjs's header for the full exit-code contract).
#
# Required env:
#   AUTOCODE_SDK_PROVIDER   "codex" | "opencode"
# Optional env:
#   AUTOCODE_SDK_MODEL      model id passed to agent.create (omit for the provider's own default)
#   SWEEP_PAUSE_FLAG / MAXTEMP_MC/MINMEM_B/MINDISK_B   preflight gate knobs (mirrors native-wrapper.sh)
set -uo pipefail

# Preflight gate: refuse to start a turn while the box is hot, memory-starved, low on disk,
# or a sweep monitor has raised the PAUSE flag. Identical to native-wrapper.sh's gate.
gate() {
  local flag="${SWEEP_PAUSE_FLAG:-/tmp/claude-1000/bench-logs/PAUSE}"
  while :; do
    local hot mem disk
    hot=$(cat /sys/class/thermal/thermal_zone*/temp 2>/dev/null | sort -n | tail -1)
    mem=$(awk '/MemAvailable/{print $2*1024}' /proc/meminfo)
    disk=$(df --output=avail -B1 / | tail -1)
    if [ ! -e "$flag" ] && [ "${hot:-0}" -lt "${MAXTEMP_MC:-82000}" ] \
       && [ "$mem" -gt "${MINMEM_B:-1610612736}" ] \
       && [ "$disk" -gt "${MINDISK_B:-2684354560}" ]; then break; fi
    echo "gate: waiting (hot=${hot:-?} mem=$mem disk=$disk flag=$([ -e "$flag" ] && echo Y || echo N))" >&2
    sleep 20
  done
}

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WS="${1:?usage: sdk-wrapper.sh <ws> <instruction...>}"
shift
INSTRUCTION="$*"

if [ -z "${AUTOCODE_SDK_PROVIDER:-}" ]; then
  echo "sdk-wrapper.sh: AUTOCODE_SDK_PROVIDER must be set (codex|opencode)" >&2
  exit 64
fi

LOG_DIR="${BENCH_LOG_DIR:-/tmp/claude-1000/bench-logs}"
mkdir -p "$LOG_DIR"
LOG="$LOG_DIR/sdk-${AUTOCODE_SDK_PROVIDER}-$(basename "$WS").log"

# Durable full event capture, on by default — mirrors native-wrapper.sh's BENCH_EVENTS_DIR default,
# in this lane's own logs dir so the two lanes' traces never collide.
export BENCH_EVENTS_DIR="${BENCH_EVENTS_DIR:-$HERE/../sdk-lane-logs}"
mkdir -p "$BENCH_EVENTS_DIR"

gate

node "$HERE/sdk-drive.mjs" "$WS" "$INSTRUCTION" 2> >(tee "$LOG" >&2)
exit "${PIPESTATUS[0]}"
