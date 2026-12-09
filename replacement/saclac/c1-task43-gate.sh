#!/usr/bin/env bash
# c1-task43-gate.sh SUFFIX: task 43's stack gate (task43-budget-test.sh: the platform receipt's
# kernel and interrupt allowances and the escaped-entry receipt's callback allowance) over
# saclac-image$SUFFIX, with the C1 transfer table generated from the base one. Run from the
# checkout root under run-output exec; the generated table and receipts go to $XM1_RUN_RESULT.
set -euo pipefail
suffix=${1:?usage: c1-task43-gate.sh -c1|-c1-stubs|...}
: "${XM1_RUN_RESULT:?run under run-output exec}"
host-build build --lockfile_mode=error //replacement/saclac:c1-task43-inputs > "$XM1_RUN_RESULT/build.log" 2>&1
host-build cquery --output=files //replacement/saclac:c1-task43-inputs > "$XM1_RUN_RESULT/inputs.txt" 2>> "$XM1_RUN_RESULT/build.log"
pick() {
  local found
  found=$(awk -v name="$1" 'substr($0, length($0) - length(name)) == "/" name' "$XM1_RUN_RESULT/inputs.txt")
  [[ -n $found && $(printf '%s\n' "$found" | wc -l) == 1 ]] || { printf 'no single input %s\n' "$1" >&2; exit 1; }
  printf '%s' "$found"
}
table=$(pick "task43-transfer-table$suffix.json")
escapes=$(pick "task43-escaped-owned$suffix.generated.jsonl")
platform=$(pick "task43-platform-stack$suffix.json")
cp "$table" "$escapes" "$platform" "$XM1_RUN_RESULT/"
replacement/saclac/task43-budget-test.sh "$(pick saclac-extents)" jq "$(pick "saclac-image$suffix.elf")" "$platform" "$escapes" c1 \
  > "$XM1_RUN_RESULT/task43-gate.txt" 2>&1
git rev-parse HEAD > "$XM1_RUN_RESULT/head"
