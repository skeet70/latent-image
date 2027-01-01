#!/usr/bin/env bash
# controls.sh BINARY=TEST...: each binary holds a broken rule, and its test has to run and fail.
set -uo pipefail
status=0
for control in "$@"; do
  binary=${control%=*} test=${control##*=}
  output=$("$binary" --exact "$test" 2>&1)
  if [[ $? == 101 && $output == *"0 passed; 1 failed"* ]]; then
    echo "failed as it must: $binary $test"
  else
    echo "not caught: $binary $test"$'\n'"$output"
    status=1
  fi
done
exit $status
