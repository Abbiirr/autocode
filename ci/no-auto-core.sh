#!/usr/bin/env bash
# VC-AC-1: autocode must have NO dependency path into the kernel engine crate `auto-core`.
# It composes only the public trait crates. This is the whole-boundary acceptance gate.
set -euo pipefail
cd "$(dirname "$0")/.."

hits=$(cargo tree -e normal 2>/dev/null | grep -c 'auto-core' || true)
if [ "$hits" -ne 0 ]; then
  echo "VC-AC-1 FAIL: autocode depends on auto-core ($hits occurrences):"
  cargo tree -i auto-core 2>/dev/null || true
  exit 1
fi
echo "VC-AC-1 OK: no auto-core dependency (composes public trait crates only)."

# The Cargo.toml must not even name auto-core as a dependency.
if grep -qE '^auto-core\s*=' Cargo.toml; then
  echo "VC-AC-1 FAIL: Cargo.toml declares auto-core."
  exit 1
fi
echo "VC-AC-1 OK: Cargo.toml declares no auto-core dependency."
