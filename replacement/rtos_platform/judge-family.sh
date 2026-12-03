#!/usr/bin/env bash
set -euo pipefail
judge=$1 output=$2 suite=$3 stock_a=$4 stock_b=$5 mode=$6
shift 6
case $mode in nominal|with-control) ;; *) exit 2 ;; esac
for domain in "$@"; do
  case $domain in
    a) stock=$stock_a ;;
    b) stock=$stock_b ;;
    *) exit 2 ;;
  esac
  args=(--image "$stock" --suite "$suite-$domain" --manifest emulation/suite-audit.json --root .)
  "$judge" "${args[@]}" --report "$output/judge-report-$domain.json" --out "$output/verdict-$domain.json"
  jq -e '.verdict == "equal"' "$output/verdict-$domain.json" >/dev/null
  if [[ $mode == with-control ]]; then
    status=0
    "$judge" "${args[@]}" --report "$output/wrong-judge-report-$domain.json" --out "$output/wrong-verdict-$domain.json" || status=$?
    [[ $status == 1 ]]
    jq -e '.verdict == "different"' "$output/wrong-verdict-$domain.json" >/dev/null
  fi
done
