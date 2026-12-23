#!/usr/bin/env bash
set -euo pipefail

BASE_REF="${1:?Usage: ./scripts/compare_bench.sh <base_ref> <candidate_ref> [depth]}"
CANDIDATE_REF="${2:?Usage: ./scripts/compare_bench.sh <base_ref> <candidate_ref> [depth]}"
DEPTH="${3:-4}"
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
TMP=$(mktemp -d /tmp/beagl-bench-compare.XXXXXX)
trap 'rm -rf "$TMP"' EXIT

build_and_run() {
  local ref=$1
  local name=$2
  local dir="$TMP/$name"
  mkdir -p "$dir"
  git -C "$ROOT" archive "$ref" | tar -x -C "$dir"
  CARGO_TARGET_DIR="$dir/target" cargo build --release -p engine --manifest-path "$dir/Cargo.toml" >&2
  "$dir/target/release/engine" bench "$DEPTH"
}

BASE_OUTPUT=$(build_and_run "$BASE_REF" base)
CANDIDATE_OUTPUT=$(build_and_run "$CANDIDATE_REF" candidate)
BASE_NODES=$(awk '{print $1}' <<<"$BASE_OUTPUT")
BASE_NPS=$(awk '{print $3}' <<<"$BASE_OUTPUT")
CANDIDATE_NODES=$(awk '{print $1}' <<<"$CANDIDATE_OUTPUT")
CANDIDATE_NPS=$(awk '{print $3}' <<<"$CANDIDATE_OUTPUT")

printf 'Main:      %s nodes %s nps\n' "$BASE_NODES" "$BASE_NPS"
printf 'Candidate: %s nodes %s nps\n' "$CANDIDATE_NODES" "$CANDIDATE_NPS"
awk -v base_nodes="$BASE_NODES" -v candidate_nodes="$CANDIDATE_NODES" \
    -v base_nps="$BASE_NPS" -v candidate_nps="$CANDIDATE_NPS" \
    -v allow_nps_regression="${ALLOW_NPS_REGRESSION:-0}" '
  BEGIN {
    diff = candidate_nodes - base_nodes
    pct = base_nps == 0 ? 0 : (candidate_nps - base_nps) * 100 / base_nps
    printf "Delta:     %d nodes (%+.2f%% NPS)\n", diff, pct
    if (diff != 0) exit 1
    if (allow_nps_regression != 1 && candidate_nps < base_nps) exit 2
  }'
