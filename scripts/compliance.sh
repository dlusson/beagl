#!/usr/bin/env bash
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
BIN=${1:-"$ROOT/target/release/engine"}
FASTCHESS=${FASTCHESS:-fastchess}
"$FASTCHESS" --compliance "$BIN"
