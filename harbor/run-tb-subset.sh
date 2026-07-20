#!/usr/bin/env bash
# VC-AC-15: run autocode + minimal baseline on a Terminal-Bench subset via Harbor.
#
# Requires:
#   - harbor CLI (~/.local/bin/harbor), Docker
#   - LITELLM_MASTER_KEY exported; LiteLLM gateway on host at 0.0.0.0:4000
#   - autocode built: cargo build --release (repo root)
#
# Usage: ./run-tb-subset.sh [JOBS_DIR]
set -euo pipefail

HARBOR_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
JOBS_DIR="${1:-$HARBOR_DIR/../bench-results/jobs}"
# "terminal_bench" was tried first but its gateway route load-balances onto an
# OpenRouter deployment that 404s on tool-use requests (~75% failure), which
# both agents require. "fast" supports tool use reliably.
MODEL=fast
DATASET=terminal-bench@2.0

# Deterministic subset: all 4 "easy" tasks + first 2 "medium" alphabetically.
TASKS=(
  cobol-modernization
  fix-git
  overfull-hbox
  prove-plus-comm
  adaptive-rejection-sampler
  break-filter-js-from-html
)

INCLUDE=()
for t in "${TASKS[@]}"; do INCLUDE+=(-i "$t"); done

# autocode via the custom adapter
PYTHONPATH="$HARBOR_DIR" harbor run \
  --agent-import-path autocode_agent:AutocodeAgent \
  -m "$MODEL" -d "$DATASET" "${INCLUDE[@]}" \
  -o "$JOBS_DIR" --job-name autocode-tb -n 3 -k 1 -q

# minimal baseline: mini-swe-agent against the same gateway/model.
# 172.17.0.1 is the docker host address (gateway binds 0.0.0.0).
OPENAI_API_BASE=http://172.17.0.1:4000 OPENAI_API_KEY="$LITELLM_MASTER_KEY" harbor run \
  --agent mini-swe-agent \
  -m "openai/$MODEL" -d "$DATASET" "${INCLUDE[@]}" \
  -o "$JOBS_DIR" --job-name baseline-tb -n 3 -k 1 -q
