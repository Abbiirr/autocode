#!/usr/bin/env bash
# native-wrapper.sh <ws> <instruction...>
#
# Harness adapter for coding-benchmarks/runner/run.py. Drives the NATIVE autocode agent through
# `autocode serve`'s chat JSON-RPC (the same engine+protocol the IDE composer uses), via
# native-drive.mjs. Args arrive pre-shlex-quoted from run.py's --cmd template:
#     --cmd '.../native-wrapper.sh {ws} {instruction}'
#
# stderr (progress + final-screen diagnostics) is tee'd to a per-workspace log and also passed
# through; the drive's exit code is propagated (0 done/error, 2 timeout, 4 startup failure).
#
# Env knobs (mirrors fclawd scripts/bench-wrapper.sh):
#   SWEEP_PAUSE_FLAG   pause-flag path honored by the preflight gate (default /tmp/claude-1000/bench-logs/PAUSE)
#   MAXTEMP_MC/MINMEM_B/MINDISK_B  preflight thresholds (default 82000 m°C / 1.5 GiB / 2.5 GiB)
set -uo pipefail

# Preflight gate: refuse to start a turn while the box is hot, memory-starved, low on disk,
# or a sweep monitor has raised the PAUSE flag. Keeps long benchmark sweeps thermally safe.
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
WS="${1:?usage: native-wrapper.sh <ws> <instruction...>}"
shift
INSTRUCTION="$*"

LOG_DIR="${BENCH_LOG_DIR:-/tmp/claude-1000/bench-logs}"
mkdir -p "$LOG_DIR"
LOG="$LOG_DIR/native-$(basename "$WS").log"

# Durable full event capture, on by default for every native lane run. native-drive derives the
# per-task file name from the workspace's parent dir (run.py gives each attempt a unique mkdtemp
# parent), so runs never clobber each other. Override the dir with BENCH_EVENTS_DIR in the env.
export BENCH_EVENTS_DIR="${BENCH_EVENTS_DIR:-$HERE/../native-lane-logs}"
mkdir -p "$BENCH_EVENTS_DIR"

gate

# Preflight: when a model is pinned, confirm the gateway actually serves it before burning an
# attempt. Definitive HTTP errors (404 model withdrawn, 410 EOL, 401, 5xx) exit 4 = INFRA so
# the runner retries/flags instead of scoring a dead backend as a model failure. A timeout
# (curl code 000) passes through — remote ollama cold-loads take minutes and the real attempt
# should get its full inner timeout for that.
if [ -n "${BENCH_CHAT_MODEL:-}" ]; then
  http=$(curl -s -o /dev/null -w '%{http_code}' -m 45 \
    -H "Authorization: Bearer ${LITELLM_MASTER_KEY:-}" -H 'Content-Type: application/json' \
    -d "{\"model\":\"${BENCH_CHAT_MODEL}\",\"messages\":[{\"role\":\"user\",\"content\":\"ping\"}],\"max_tokens\":1}" \
    "${LITELLM_BASE_URL:-http://localhost:4000}/v1/chat/completions" || echo 000)
  case "$http" in
    200|000) ;;
    *) echo "[native-wrapper] preflight: pinned model ${BENCH_CHAT_MODEL} not served (HTTP $http) — INFRA" >&2
       exit 4 ;;
  esac
fi

node "$HERE/native-drive.mjs" "$WS" "$INSTRUCTION" 2> >(tee "$LOG" >&2)
exit "${PIPESTATUS[0]}"
