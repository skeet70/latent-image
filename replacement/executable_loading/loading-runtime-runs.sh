#!/usr/bin/env bash
# Changed-path runs for the task60 loading owner: native harness, then the
# Root bank (saclac-image and its retention control) staged with the platform
# loaders it calls and observed from reset.
# Run from the worktree root under run-output exec:
#   loading-runtime-runs.sh [--image5-read-refusal|--success-only|--plain-first-consumer|--startup-order|--startup-publication] DAT IMAGE4 IMAGE5 BOOT_ROM STOCK_LOADER_A STOCK_LOADER_B STOCK_IMAGE6
set -euo pipefail
: "${XM1_RUN_WORK:?}" "${XM1_RUN_RESULT:?}"
observer_args=()
selection=all
case ${1:-} in
  --image5-read-refusal) selection=refusal; observer_args=("$1"); shift ;;
  --success-only) selection=success; shift ;;
  --plain-first-consumer) selection=plain; shift ;;
  --startup-order) selection=startup-order; observer_args=("$1"); shift ;;
  --startup-publication) selection=startup-publication; observer_args=(--startup-order); shift ;;
esac
[ "$#" -eq 7 ] || { echo "usage: loading-runtime-runs.sh [--image5-read-refusal|--success-only|--plain-first-consumer|--startup-order|--startup-publication] DAT IMAGE4 IMAGE5 BOOT_ROM STOCK_LOADER_A STOCK_LOADER_B STOCK_IMAGE6" >&2; exit 2; }
DAT=$1 ID4=$2 ID5=$3 ROM=$(realpath "$4") STOCK_LOADER_A=$5 STOCK_LOADER_B=$6 ID6=$7
RUN=emulation/fujimod-xm1/data/xm1-150.json
B=bazel-bin
L=$B/replacement/executable_loading
S=$B/replacement/saclac
P=$B/replacement/rtos_platform
CARRIERS=replacement/rtos_platform/carriers.json

if [[ $selection == all ]]; then
  "$B/emulation/emulator-slot" --native "$L/runtime-native-qualify" "$B/emulation/native-runner" \
    "$L/runtime-native.bin" "$L/runtime-native.symbols" "$L/runtime-retention.bin" "$L/runtime-retention.symbols" \
    "$XM1_RUN_RESULT/native.json" --native-jobs 1
fi

"$B/host/firmware/build-first-stage" "$DAT" "$B/replacement/first_stage/first-stage-fixed-image.bin" \
  "$B/replacement/first_stage/first-stage-fixed-image.symbols" "$XM1_RUN_WORK/first-stage.DAT" \
  --load-offset 0x6000 --entry 0x6000 \
  --expect-slot-sha256 b943e4e7e666bc5c17a87e1aab76ca0811171ed00de5b4d7350857f9aa832dce

stage() {
  local policy=$1 suffix=$2 scope=$3 timeout_ms=$4 out=$XM1_RUN_WORK/$1 image=$S/saclac-image$2
  mkdir -p "$out/artifact"
  "$S/stage-saclac" "$B/lz/lz-encode" "$B/host/firmware/rebuild-update" "$B/lz/fflzd" "$DAT" "$ID5" "$ID4" \
    "$image.elf" "$image.bin" "$image.symbols" "$image.disasm" "$image.sections" "$CARRIERS" "$XM1_RUN_WORK" \
    "$out/image5.bin" "$out/entry.DAT" "$out/saclac-contract.json" "$out/artifact/runtime.bin" "$out/publications.json"
  cp "$image.symbols" "$out/artifact/runtime.symbols"
  "$P/stage-platform" stage --bank-elf "$image.elf" "$CARRIERS" \
    "$P/platform-a$suffix.bin" "$P/platform-a$suffix.elf" "$P/platform-a$suffix.symbols" "$P/platform-a$suffix.disasm" "$P/placement-a$suffix.json" \
    "$P/platform-b$suffix.bin" "$P/platform-b$suffix.elf" "$P/platform-b$suffix.symbols" "$P/platform-b$suffix.disasm" "$P/placement-b$suffix.json" \
    "$image.symbols" "$XM1_RUN_WORK/first-stage.DAT" "$STOCK_LOADER_A" "$STOCK_LOADER_B" "$ID4" "$ID5" "$ID6" "$out/artifact/runtime.bin" "$out/platform"
  "$B/replacement/fixed_image/stage-fixed-image" "$B/lz/lz-encode" "$B/host/firmware/rebuild-update" "$B/lz/fflzd" \
    "$out/platform/candidate.DAT" "$out/artifact/runtime.bin" "$image.symbols" "$out/publications.json" \
    "$out/platform/bank-entries.json" "$CARRIERS" \
    "$B/replacement/first_stage/first-stage-fixed-image.symbols" "$out/candidate.DAT"
  "$L/runtime-artifact" contract --bank-elf "$image.elf" "$B/lz/fflzd" "$DAT" "$out/platform/candidate.DAT" "$ID4" \
    "$out/artifact/runtime.bin" "$image.symbols" "$out/publications.json" "$out/candidate.DAT" \
    "$scope" "$timeout_ms" "$out/artifact/runtime-contract.json"
  cp "$out/platform/bank-entries.json" "$XM1_RUN_RESULT/$policy-bank-entries.json"
  cp "$out/platform/protected-fetch-words.json" "$XM1_RUN_RESULT/$policy-protected-fetch-words.json"
  for name in saclac-contract.json publications.json candidate.DAT.json; do cp "$out/$name" "$XM1_RUN_RESULT/$policy-$name"; done
  cp "$out/artifact/runtime-contract.json" "$XM1_RUN_RESULT/$policy-runtime-contract.json"
}

observe() {
  local policy=$1 out=$XM1_RUN_WORK/$1 status=0
  if [[ $selection == plain ]]; then
    "$B/host/firmware/rebuild-update" extract-plain "$out/candidate.DAT" "$out/artifact/plain-media.bin"
    observer_args=(--plain-first "$out/artifact/plain-media.bin")
  fi
  XM1_PROTECTED_FETCH_WORDS="$out/platform/protected-fetch-words.json" \
    "$B/emulation/emulator-slot" "$PWD/$B/emulation/loading-runtime-observer" "${observer_args[@]}" --run "$PWD/$RUN" \
    --update "$out/candidate.DAT" --boot-rom "$ROM" --artifact "$out/artifact" \
    --output "$out/observed" > "$XM1_RUN_RESULT/$policy-observer.log" 2>&1 || status=$?
  echo "$status" > "$XM1_RUN_RESULT/$policy-observer.status"
  if [ -f "$out/observed/receipt.json" ]; then cp "$out/observed/receipt.json" "$XM1_RUN_RESULT/$policy-receipt.json"; fi
  if [ -f "$out/observed/failure.json" ]; then cp "$out/observed/failure.json" "$XM1_RUN_RESULT/$policy-failure.json"; fi
  if [ -f "$out/observed/image5-publication-watch.json" ]; then cp "$out/observed/image5-publication-watch.json" "$XM1_RUN_RESULT/$policy-publication-watch.json"; fi
  local name
  for name in plain-first-entry.json plain-before-progress.json plain-progress-to-entry.json plain-final-publication.json startup-order.json; do
    if [[ -f "$out/observed/$name" ]]; then cp "$out/observed/$name" "$XM1_RUN_RESULT/$name"; fi
  done
  return "$status"
}

# Success links the Root startup caller policy (30000 ms); retention links its explicit 22 ms test input.
suffix=
if [[ $selection == startup-publication ]]; then suffix=-startup-publication; fi
stage fujimod "$suffix" fujimod-3d90035d 30000
if [[ $selection == all ]]; then
  stage retention -retention-control synthetic-retention-control 22
fi
observe fujimod
if [[ $selection == all ]]; then
  observe retention
fi
