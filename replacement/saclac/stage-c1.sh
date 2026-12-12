#!/usr/bin/env bash
# stage-c1.sh SUFFIX runs the stage stack and guard checks. C1_STAGE_SET keeps inputs/SET/c1$SUFFIX;
# without it, c1-restage.sh promotes inputs/c1$SUFFIX.next after the separate task-43 gate.
set -euo pipefail
suffix=${1:?usage: stage-c1.sh SUFFIX}
: "${XM1_RUN_WORK:?run under run-output exec}" "${XM1_RUN_RESULT:?run under run-output exec}"
set_name=${C1_STAGE_SET:-}
stage=c1$suffix.next
if [[ -n $set_name ]]; then
  [[ $set_name =~ ^[a-z][a-z0-9-]+$ ]] || { printf 'invalid C1_STAGE_SET: %s\n' "$set_name" >&2; exit 2; }
  stage=$set_name/c1$suffix
fi
export TMPDIR="$XM1_RUN_WORK"
host-build build --lockfile_mode=error //host/firmware:build-first-stage //host/firmware:rebuild-update //lz:lz-encode //lz:fflzd \
  //replacement/saclac:c1-stage-inputs > "$XM1_RUN_RESULT/build.log" 2>&1
host-build cquery --output=files //replacement/saclac:c1-stage-inputs > "$XM1_RUN_WORK/inputs.txt" 2>> "$XM1_RUN_RESULT/build.log"
pick() {
  local found
  found=$(awk -v name="$1" 'substr($0, length($0) - length(name)) == "/" name' "$XM1_RUN_WORK/inputs.txt")
  [[ -n $found && $(printf '%s\n' "$found" | wc -l) == 1 ]] || { printf 'no single c1 input %s\n' "$1" >&2; exit 1; }
  printf '%s' "$found"
}
B=bazel-bin
A=private-data/analysis/x-m1-1.50
F=private-data/firmware/x-m1-1.50/FWUP0002.DAT
CARRIERS=replacement/rtos_platform/carriers.json
O=$XM1_RUN_WORK/$stage
image=$(pick "saclac-image$suffix.elf"); image=${image%.elf}
sections=$(pick "saclac-image$suffix.sections")
first=$(pick first-stage-fixed-image.bin); first=${first%.bin}
mkdir -p "$O/scratch" "$O/platform-inputs"
# -c1-panic-sleep (never shipped) panics inside the park that every panic reaches, so the stack checks below refuse
# its recursion by construction; for that one control each refusal is kept in its receipt and staging goes on
# (its bound: bank-contents.json). Every other image stops at a refusal.
TEST_TMPDIR="$O/scratch" TEST_UNDECLARED_OUTPUTS_DIR="$XM1_RUN_RESULT" replacement/saclac/bank-stack-test.sh \
  "$(pick saclac-extents)" "$(pick check-fixed-image)" "$(pick file-service-stage)" "$(pick bank-allowlist.json)" "$CARRIERS" \
  "$image.elf" "$image.bin" "$image.symbols" "$image.disasm" "$sections" > "$XM1_RUN_RESULT/bank-stack.txt" 2>&1 \
  || [[ $suffix == -c1-panic-sleep ]]
platform_stack=$(pick "task43-platform-stack$suffix.json")
{
  echo "== menu engine stack with the interrupt overhead (engine-stack-gate-tests)"
  "$(pick engine-stack-gate)" "$image.elf" "$(pick "engine-stack$suffix.json")" "$platform_stack" || [[ $suffix == -c1-panic-sleep ]]
  echo "== task 1 and the render unit's rows (render-unit-stack-tests)"
  "$(pick render-unit-stack)" "$image.elf" || [[ $suffix == -c1-panic-sleep ]]
} > "$XM1_RUN_RESULT/stack-gates.txt" 2>&1
cp "$platform_stack" "$XM1_RUN_RESULT/"
rm -rf "$O/scratch"; mkdir -p "$O/scratch"
"$B/host/firmware/build-first-stage" "$F" "$first.bin" "$first.symbols" "$XM1_RUN_WORK/first-stage.DAT" \
  --load-offset 0x6000 --entry 0x6000 \
  --expect-slot-sha256 b943e4e7e666bc5c17a87e1aab76ca0811171ed00de5b4d7350857f9aa832dce > "$XM1_RUN_RESULT/first-stage.txt"
"$(pick stage-saclac)" "$B/lz/lz-encode" "$B/host/firmware/rebuild-update" "$B/lz/fflzd" \
  "$F" "$A/lz/id5-00bf1a00.bin" "$A/lz/id4-0061c400.bin" \
  "$image.elf" "$image.bin" "$image.symbols" "$image.disasm" "$sections" "$CARRIERS" "$O/scratch" \
  "$O/image5.bin" "$O/entry.DAT" "$O/saclac-contract.json" "$O/fixed-body.bin" "$O/publications.json" \
  > "$XM1_RUN_RESULT/stage-saclac.txt"
rm -rf "$O/scratch"
platform=()
for domain in a b; do
  loader=$(pick "platform-$domain$suffix.elf"); loader=${loader%.elf}
  platform+=("$loader.bin" "$loader.elf" "$loader.symbols" "$loader.disasm" "$(pick "placement-$domain$suffix.json")")
done
"$(pick stage-platform)" stage --bank-elf "$image.elf" "$CARRIERS" "${platform[@]}" \
  "$image.symbols" "$XM1_RUN_WORK/first-stage.DAT" "$A/decode/loader-40000.bin" "$A/decode/loader-d0000.bin" \
  "$A/lz/id4-0061c400.bin" "$A/lz/id5-00bf1a00.bin" "$A/decode/img6-01100000.bin" "$O/fixed-body.bin" "$O/platform" \
  > "$XM1_RUN_RESULT/stage-platform.txt"
"$(pick stage-fixed-image)" "$B/lz/lz-encode" "$B/host/firmware/rebuild-update" "$B/lz/fflzd" \
  "$O/platform/candidate.DAT" "$O/fixed-body.bin" "$image.symbols" "$O/publications.json" "$O/platform/bank-entries.json" \
  "$CARRIERS" "$first.symbols" "$O/candidate.DAT" > "$XM1_RUN_RESULT/stage-fixed.txt"
# The persistence lock in the staged DAT (`replacement/persistence_check:guard-check`).
guards=lock; [[ $suffix == -c1-guard-issuers ]] && guards=issuers
"$(pick guard-check)" "$B/lz/fflzd" "$O/candidate.DAT" "$image.elf" "$A/lz/id4-0061c400.bin" "$guards" \
  "$XM1_RUN_RESULT/guards.json" > "$XM1_RUN_RESULT/guards.txt"
# The bank's segment gaps hold stock in the staged DAT, as the shim gate's own extent assumes
# (`replacement/shim_check:staged-gaps`).
"$(pick staged-gaps)" "$B/lz/fflzd" "$O/candidate.DAT" "$image.elf" "$A/lz/id4-0061c400.bin" "$A/lz/id5-00bf1a00.bin" \
  "$XM1_RUN_RESULT/staged-gaps.json" > "$XM1_RUN_RESULT/staged-gaps.txt"
cp "$image.elf" "$image.symbols" "$image.bin" "$image.disasm" "$sections" "$first.bin" "$first.symbols" "$O/"
cp "$O/candidate.DAT.json" "$O/saclac-contract.json" "$O/platform/bank-entries.json" "$XM1_RUN_RESULT/"
(cd "$O" && sha256sum candidate.DAT candidate.DAT.json fixed-body.bin publications.json saclac-contract.json "saclac-image$suffix.elf" \
  "saclac-image$suffix.symbols" "saclac-image$suffix.disasm" platform/candidate.DAT platform/bank-entries.json platform/protected-fetch-words.json) \
  > "$XM1_RUN_RESULT/identities.sha256"
git rev-parse HEAD > "$XM1_RUN_RESULT/head"
if [[ -z $set_name ]]; then
  inputs=$(dirname "$(dirname "$(dirname "$XM1_RUN_RESULT")")")/inputs
  rm -rf "$inputs/$stage"
fi
run-output keep "$O"
