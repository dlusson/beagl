#!/usr/bin/env bash
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
BIN=$(realpath "${1:-$ROOT/target/release/engine}")
FASTCHESS=${FASTCHESS:-fastchess}

if [[ ! -x "$BIN" ]]; then
  echo "Engine binary is not executable: $BIN" >&2
  exit 2
fi

TMP=$(mktemp -d /tmp/beagl-compliance.XXXXXX)
trap 'rm -rf "$TMP"' EXIT
RAW="$TMP/compliance.raw.log"
CLEAN="$TMP/compliance.clean.log"

rc=0
(
  cd "$TMP"
  "$FASTCHESS" --compliance "$BIN"
) >"$RAW" 2>&1 || rc=$?

# Preserve the complete original output for CI and local evidence.
cat "$RAW"

# Fastchess 1.8.3 can return zero even after a failed step. Assert the
# semantic result independently of its process exit status.
sed -r 's/\x1B\[[0-9;]*[mK]//g' "$RAW" | tr -d '\r' >"$CLEAN"
passed=$(grep -c 'Passed' "$CLEAN" || true)
failed=$(grep -c 'Failed' "$CLEAN" || true)
marker=$(grep -Fxc 'Engine passed all compliance checks.' "$CLEAN" || true)

echo "compliance assertions: rc=$rc passed=$passed failed=$failed success_marker=$marker"
if [[ $rc -ne 0 || $passed -ne 40 || $failed -ne 0 || $marker -ne 1 ]]; then
  echo "compliance gate FAILED for $BIN" >&2
  exit 1
fi

echo "compliance gate PASS: 40/40 checks for $BIN"
