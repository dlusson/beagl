#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 1 ]]; then
  echo "Usage: CI_EXIT_FILE=optional ./scripts/ci_run.sh '<command>'" >&2
  exit 2
fi

COMMAND=$1
if [[ -n ${CI_EXIT_FILE:-} ]]; then
  trap 'rc=$?; printf "%s\n" "$rc" > "$CI_EXIT_FILE"' EXIT
fi

printf 'ci_run: %s\n' "$COMMAND"
bash -euo pipefail -c "$COMMAND"
