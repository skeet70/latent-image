#!/usr/bin/env bash
# Usage: require-retired-armed.sh RESULT_JSON...
# Exits 1 unless every file records the retired-span stop armed (`.retired.armed == true`): a media-route-smoke
# result.json, a scanout-pair receipt.json or an observe-native-run native-run.json.
set -uo pipefail
(( $# > 0 )) || { echo "usage: require-retired-armed.sh RESULT_JSON..." >&2; exit 2; }
status=0
for file in "$@"; do
  if ! jq -e '.retired.armed == true' "$file" > /dev/null; then
    echo "$file: the run's retired-span stop was off or is not recorded" >&2
    status=1
  fi
done
exit "$status"
