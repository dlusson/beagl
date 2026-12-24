#!/usr/bin/env bash
set -euo pipefail

NEW_BIN="${1:?Usage: ./scripts/sprt.sh <new_bin> <base_bin> [stc|ltc|nodes]}"
BASE_BIN="${2:?Usage: ./scripts/sprt.sh <new_bin> <base_bin> [stc|ltc|nodes]}"
MODE="${3:-stc}"
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
FASTCHESS=${FASTCHESS:-fastchess}
BOOK=${BOOK:-"$ROOT/data/books/UHO_Lichess_4852_v1.epd"}
ROUNDS=${ROUNDS:-20000}

if [[ ! -x "$NEW_BIN" || ! -x "$BASE_BIN" ]]; then
  echo "Both engine paths must be executable binaries" >&2
  exit 2
fi
if [[ ! -r "$BOOK" ]]; then
  echo "Opening book not readable: $BOOK" >&2
  exit 2
fi

if [[ -n "${CONCURRENCY:-}" ]]; then
  JOBS=$CONCURRENCY
elif command -v lscpu >/dev/null 2>&1; then
  CORES=$(lscpu -p 2>/dev/null | grep -v '^#' | sort -u -t, -k2,2n | wc -l)
  JOBS=$((CORES > 1 ? CORES - 1 : 1))
else
  CORES=$(nproc 2>/dev/null || echo 2)
  JOBS=$((CORES > 1 ? CORES - 1 : 1))
fi

case "$MODE" in
  stc)
    TC_ARGS=(-each tc=8+0.08 option.Hash=16 option.Threads=1)
    SPRT_ARGS=(-sprt elo0=0 elo1=10 alpha=0.05 beta=0.05 model=normalized)
    ;;
  ltc)
    TC_ARGS=(-each tc=40+0.4 option.Hash=64 option.Threads=1)
    SPRT_ARGS=(-sprt elo0=0 elo1=10 alpha=0.05 beta=0.05 model=normalized)
    ;;
  nodes)
    TC_ARGS=(-each nodes=50000 option.Hash=16 option.Threads=1)
    SPRT_ARGS=(-sprt elo0=0 elo1=10 alpha=0.05 beta=0.05 model=normalized)
    ;;
  *)
    echo "Unknown mode: $MODE (expected stc|ltc|nodes)" >&2
    exit 2
    ;;
esac

EXTRA_ARGS=()
if [[ -n "${PGN_OUT:-}" ]]; then
  EXTRA_ARGS=(-pgnout "file=$PGN_OUT" nodes=true seldepth=true nps=true)
fi

"$FASTCHESS" \
  -engine "cmd=$NEW_BIN" name=Candidate \
  -engine "cmd=$BASE_BIN" name=Base \
  "${TC_ARGS[@]}" \
  -openings "file=$BOOK" format=epd order=random \
  -repeat \
  -rounds "$ROUNDS" \
  -concurrency "$JOBS" \
  -resign movecount=3 score=600 twosided=true \
  -draw movenumber=40 movecount=8 score=15 \
  -recover \
  "${EXTRA_ARGS[@]}" \
  "${SPRT_ARGS[@]}"
