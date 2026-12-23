#!/usr/bin/env bash
set -euo pipefail
SHA="${1:?Usage: ./scripts/ci_status.sh <git_sha>}"
REPO=${REPO:-dlusson/beagl}
ATTEMPTS=${ATTEMPTS:-30}
SLEEP_SECONDS=${SLEEP_SECONDS:-10}
URL=${API_URL:-"https://api.github.com/repos/$REPO/commits/$SHA/check-runs"}

for ((attempt = 1; attempt <= ATTEMPTS; attempt++)); do
  set +e
  RESPONSE=$(curl -fsSL --max-time 30 --retry 2 \
    -H 'Accept: application/vnd.github+json' \
    "$URL")
  CURL_STATUS=$?
  set -e
  if ((CURL_STATUS != 0)); then
    echo "GitHub API request failed (attempt $attempt/$ATTEMPTS)" >&2
    if ((attempt < ATTEMPTS)); then sleep "$SLEEP_SECONDS"; fi
    continue
  fi

  set +e
  SUMMARY=$(python3 -c '
import json, sys
data = json.load(sys.stdin)
runs = data.get("check_runs", [])
print("total_count:", data.get("total_count", len(runs)))
pending = False
failed = False
for run in runs:
    status = run.get("status", "unknown")
    conclusion = run.get("conclusion") or "pending"
    print("{}: {}/{} [{}]".format(run.get("name", "unnamed"), status, conclusion, run.get("html_url", "")))
    pending |= status != "completed"
    failed |= status == "completed" and conclusion not in {"success", "neutral", "skipped"}
if not runs:
    sys.exit(2)
if pending:
    sys.exit(3)
if failed:
    sys.exit(1)
' <<<"$RESPONSE")
  STATUS=$?
  set -e
  printf '%s\n' "$SUMMARY"
  case $STATUS in
    0) exit 0 ;;
    1) exit 1 ;;
    *)
      echo "CI is not complete (attempt $attempt/$ATTEMPTS)" >&2
      if ((attempt < ATTEMPTS)); then sleep "$SLEEP_SECONDS"; fi
      ;;
  esac
done

echo "CI did not become green after $ATTEMPTS attempts" >&2
exit 1
