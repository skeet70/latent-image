#!/usr/bin/env bash
set -uo pipefail
cd "$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"
S=private-data/scratch/ControllerStrategy
M=$S/menu-engine
O=${RENDER_OUTPUT:-$S/render-pairs}
render_build=${RENDER_BUILD:-private-data/analysis/x-m1-1.50/ram-push/CutoverTooling-source-bound}
render_banks=${RENDER_BANKS:-[0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18]}
fold=$S/picker-fold
runs4=$O/runs
trajectories=$O/trajectories
archive=${RENDER_ARCHIVE:-$render_build/bank-modal75-engine-render.a}
pickers=(15 26 36 163 211 214 239 250 260 270 271 272 273 297 312 314 320 450 488)
oracles=(wrap push pop open push-restored push-classifier scroll scroll-up scroll-down pop-deep
  pop-remember pop-remember-off push-same-parent push-remember-off close frame-seek-down frame-seek-up
  frame-seek-step frame-pop-down frame-pop-up frame-fixed-open fixed-wrap close-property group-left
  group-right group-up group-down group-right-wrap group-left-wrap group-down-wrap group-up-wrap nowrap
  nowrap-edge open-seek reopen step-rows step-rows-wrap frame-push-probe
  framed-open framed-open-restored framed-pop framed-pop-back framed-pop-group41 framed-push frame-push-up-probe
  fn fn-down fn-auto-open)
# Declared variants of cohort routes, run on demand (run NAME ROLE) and never part of the cohort (names, all, check):
# each has its own emulation/modal75-picker-trajectories/NAME.json, whose entry states what it changes and why.
# picker-273-shifted idles 1,000,000 instructions before picker-273's closing BACK, off the interrupt phase that hits
# driver_write_output_word_1c's uninitialised FIFO-control local (E-XM1-SPI0-FIFO-CONTROL-UNINITIALISED-150).
variants=(picker-273-shifted)
output_base=${RENDER_BAZEL_OUTPUT_BASE:-$HOME/.cache/bazel/latent-image-CutoverTooling}
B=(devenv shell -- host-build --output_base="$output_base")
firmware=${RENDER_FIRMWARE:-private-data/analysis/x-m1-1.50/update/prefix/FWUP0002-prefix.DAT}
nand=${RENDER_NAND:-private-data/analysis/x-m1-1.50/stored-f7/emulation/inputs/f7-1.nand}
boot_rom=private-data/analysis/x-m1-1.50/bootrom/bootrom-0x80000000-4000.bin
run_document=${RENDER_RUN_DOCUMENT:-$O/render-run-document.json}
source_commit=${RENDER_SOURCE_COMMIT:-$(git rev-parse --short=8 HEAD)}
sdk=${RENDER_SDK:-}
frozen_manifest=${RENDER_FROZEN_MANIFEST:-}
frozen_trajectories=${RENDER_FROZEN_TRAJECTORIES:-}
allocation_base=${RENDER_ALLOCATION_BASE:-0xa81be0}
prelinked=${RENDER_PRELINKED:-private-data/scratch/RenderCutover/prelinked-proof}
prelinked_base=$allocation_base
admission=${RENDER_ADMISSION:-bazel-bin/emulation/render-pair-admission}
stock_packet=${RENDER_STOCK_REUSE_PACKET:-}
stock_source=${RENDER_STOCK_REUSE_RECEIPT:-}
archive_sha=${RENDER_ARCHIVE_SHA:-}
checker=${RENDER_CHECKER:-$PWD/bazel-bin/host/firmware/check-bank-allowlist}
# RENDER_FRAME_STEP=1: the owned role installs the render-frame package (RENDER_BUILD and RENDER_PRELINKED name it).
frame_step=${RENDER_FRAME_STEP:-}
# RENDER_FRAME_OBJECTS=O00,O01: trace frame publication, with the stage-0 buffer objects at 0x8e2158/0x8e215c.
frame_objects=${RENDER_FRAME_OBJECTS:-}
case "$frame_step" in ''|1) ;; *) printf 'RENDER_FRAME_STEP must be empty or 1\n' >&2; exit 2 ;; esac
# RENDER_CAPTURE_RAM=1: every capture of both roles also writes screenshots/LABEL.ram.bin.
capture_ram=${RENDER_CAPTURE_RAM:-}
case "$capture_ram" in ''|1) ;; *) printf 'RENDER_CAPTURE_RAM must be empty or 1\n' >&2; exit 2 ;; esac
# RENDER_SUBMISSION=1: both roles trace the stage-0 OpenVG calls and vector-engine jobs for frame-submission-check.
submission=${RENDER_SUBMISSION:-}
case "$submission" in ''|1) ;; *) printf 'RENDER_SUBMISSION must be empty or 1\n' >&2; exit 2 ;; esac
# RENDER_COMPOSED_DAT=DAT: the owned role fresh-boots this composed image (#176), which carries the render unit from
# boot, in place of pushing the render package. Its bank ELF and staged publications default to saclac-image.elf and
# publications.json beside it (RENDER_COMPOSED_ELF, RENDER_COMPOSED_PUBLICATIONS); admission binds the DAT to
# DAT.json's dat_sha256 and the ELF to saclac-contract.json's linked_elf_sha256 beside it. Owned trajectories take
# engine.jq's composed form; a route that opens a bank page has none and is dropped (trajectories/composed-dropped.txt).
# Each composed owned guest runs in a run-output run of its own, labelled render-pair-composed-NAME[-SUFFIX].
# The stock role of a composed pair fresh-boots RENDER_STOCK_DAT alone (--no-push) with engine.jq's composed form too;
# admission pins it to the stock X-M1 1.50 DAT.
composed_dat=${RENDER_COMPOSED_DAT:-}
composed_elf=${RENDER_COMPOSED_ELF:-${composed_dat:+$(dirname "$composed_dat")/saclac-image.elf}}
composed_publications=${RENDER_COMPOSED_PUBLICATIONS:-${composed_dat:+$(dirname "$composed_dat")/publications.json}}
stock_dat=${RENDER_STOCK_DAT:-private-data/firmware/x-m1-1.50/FWUP0002.DAT}
if [ -n "$composed_dat" ] && [ -n "$frame_step" ]; then printf 'RENDER_FRAME_STEP selects the pushed package, not RENDER_COMPOSED_DAT\n' >&2; exit 2; fi
dropped=$trajectories/composed-dropped.txt

reply() { jq -c '.key_reply.menu | [.menu_id, .setting_id, .cursor]' "$1/menu-observe.json"; }
landing() {
  case "$1" in
    close|close-property|frame-push-probe) reply "$S/inc3/$1" ;;
    frame-push-up-probe) reply "$S/inc4/$1" ;;
    *) echo null ;;
  esac
}

sample() {
  case "$1" in
    fn*|frame-pop-down|frame-pop-up|framed-open|framed-open-restored) jq -nc --argjson open "$(reply "$S/menu-oracle-open")" --argjson close "$(reply "$S/inc3/close")" \
      '[["ok"] + $open, ["back"] + $close]' ;;
    *) echo null ;;
  esac
}


build() {
  "${B[@]}" build --jobs=2 //emulation:xm1-viewer //emulation:cardless-ram-push-bridge //emulation:render-compare \
    //emulation:modal-settings-compare //replacement/modal_runtime:menu-engine-pair-check \
    //replacement/modal_runtime:menu-engine-tree //emulation:render-pair-admission \
    //host/firmware:check-bank-allowlist || exit 1
  prepare
}

prepare() {
  mkdir -p "$runs4" "$trajectories"
  if [ -z "$composed_dat" ]; then
    [ -f "$archive" ] || { printf 'render archive is missing: %s\n' "$archive" >&2; exit 2; }
  fi
  if [ -z "${RENDER_RUN_DOCUMENT:-}" ]; then
    jq '(.devices.nodes[] | select(.name == "serial_spi1") | .model.routes[]
      | select(.endpoint.kind == "registers") | .endpoint.options.clock) = null' \
      emulation/fujimod-xm1/data/xm1-150.json > "$run_document" || exit 1
  fi
  [ -n "$composed_dat" ] || prepare_prelinked || exit 1
  prepare_trajectories || exit 1
}

prepare_trajectories() {
  if [ -z "$frozen_manifest" ]; then
    write_trajectories
    return
  fi
  [ -f "$frozen_manifest" ] || { printf 'missing frozen manifest: %s\n' "$frozen_manifest" >&2; return 2; }
  [ -n "$frozen_trajectories" ] || frozen_trajectories=$(jq -r '.trajectories.source_directory // empty' "$frozen_manifest")
  [ -d "$frozen_trajectories" ] || { printf 'missing frozen trajectories: %s\n' "$frozen_trajectories" >&2; return 2; }
  local name expected source target actual files
  files=$(jq -r '.trajectories.files[] | "\(.name)\t\(.sha256)"' "$frozen_manifest") || return 2
  while IFS=$'\t' read -r name expected; do
    [ -n "$name" ] || continue
    source="$frozen_trajectories/$name"
    target="$trajectories/$name"
    [ -f "$source" ] || { printf 'frozen trajectory is missing: %s\n' "$source" >&2; return 2; }
    actual=$(sha256sum "$source" | cut -d' ' -f1)
    [ "$actual" = "$expected" ] || { printf 'frozen trajectory %s is %s, not %s\n' "$name" "$actual" "$expected" >&2; return 2; }
    if [ -f "$target" ]; then
      actual=$(sha256sum "$target" | cut -d' ' -f1)
      [ "$actual" = "$expected" ] || { printf 'cohort trajectory %s is %s, not the frozen %s\n' "$target" "$actual" "$expected" >&2; return 2; }
    else
      cp "$source" "$target" || return 2
    fi
  done <<< "$files"
}

prepare_prelinked() {
  [ -f "$prelinked/bank-allowlist-proof.json" ] && return 0
  if [ -e "$prelinked" ]; then
    printf 'prelinked directory exists without an allowlist proof: %s\n' "$prelinked" >&2
    return 2
  fi
  mkdir -p "$prelinked" || return 2
  RB_RENDER_FRAME="${frame_step:-0}" RB_BAZEL_OUTPUT_BASE="$output_base" devenv shell -- bash replacement/render_adapter/relink.sh \
    "$allocation_base" "$archive" "$prelinked" || return 2
}

check_end() {
  jq -n --arg name "$1" --slurpfile graph "$S/crawl-5/crawl-graph.json" --slurpfile t "$2" \
    -f emulation/menu-engine-pair-trajectories/end-check.jq > /dev/null || exit 1
}

# The frame observation's generator arguments for ROLE: none without RENDER_FRAME_OBJECTS; the owned
# role of the frame package also reads its rb_render_frame_record.
frame_arguments() {
  FRAME=()
  [ -z "$submission" ] || FRAME+=(--argjson submission true)
  [ -n "$frame_objects" ] || return 0
  local first="${frame_objects%%,*}" second="${frame_objects#*,}" record
  FRAME+=(--argjson frame_objects "[$((first)),$((second))]")
  if [ "$1" = owned ] && [ -n "$frame_step" ]; then
    record=$(jq -er '.address' "$prelinked/render-frame-record.json") || { printf 'missing frame record: %s\n' "$prelinked/render-frame-record.json" >&2; return 2; }
    FRAME+=(--argjson frame_record "$((record))")
  fi
}

# trajectories [NAME...]: every cohort route and declared variant, which also rewrites composed-dropped.txt, or the named ones.
write_trajectories() {
  mkdir -p "$trajectories"
  D=emulation/menu-engine-pair-trajectories
  local selected=("$@")
  if [ "${#selected[@]}" -eq 0 ]; then
    mapfile -t selected < <(all_names; printf '%s\n' "${variants[@]}")
    [ -z "$composed_dat" ] || : > "$dropped"
  fi
  local role name output problem
  for role in stock owned; do
    frame_arguments "$role" || exit 2
    local composed=()
    [ -n "$composed_dat" ] && composed=(--argjson composed true)
    for name in "${selected[@]}"; do
      output=$trajectories/$name.$role.json
      case "$name" in
        picker-*)
          jq -L "$D" --argjson render true --argjson render_banks "$render_banks" --arg role "$role" "${FRAME[@]}" "${composed[@]}" -f "$D/picker.jq" "emulation/modal75-picker-trajectories/$name.json" \
            > "$output" 2> "$output.err" ;;
        oracle-*)
          local n=${name#oracle-} generator="$D/oracle.jq" receipt=()
          case "$n" in fn*)
            generator="$D/fn-oracle.jq"
            receipt=(--arg receipt_source "$S/inc5/$n/menu-observe.json" --slurpfile receipt "$S/inc5/$n/menu-observe.json")
            ;; esac
          jq -n -L "$D" --argjson render true --argjson render_banks "$render_banks" --arg role "$role" "${FRAME[@]}" "${composed[@]}" --arg name "$n" --slurpfile config "emulation/menu-oracle-$n.json" \
            --slurpfile graph "$S/crawl-5/crawl-graph.json" --argjson landing "$(landing "$n")" --argjson sample "$(sample "$n")" \
            "${receipt[@]}" -f "$generator" > "$output" 2> "$output.err" ;;
      esac
      problem=$?
      if [ "$problem" -ne 0 ] && [ "${#composed[@]}" -gt 0 ] && grep -q 'the route opens a bank page' "$output.err"; then
        grep -qxF "$name" "$dropped" || printf '%s\n' "$name" >> "$dropped"
        rm -f "$output" "$output.err"
        continue
      fi
      [ "$problem" -eq 0 ] || { cat "$output.err" >&2; exit 1; }
      rm -f "$output.err"
      check_end "$name" "$output"
    done
  done
  [ -z "$composed_dat" ] || [ "$#" -gt 0 ] || printf 'composed routes dropped for opening a bank page: %s\n' "$(tr '\n' ' ' < "$dropped")"
}

sha() { sha256sum "$1" | cut -d' ' -f1; }

trajectory_sha() {
  local name="$1.$2.json" frozen
  if [ -n "$frozen_manifest" ]; then
    frozen=$(jq -er --arg name "$name" '.trajectories.files[] | select(.name == $name) | .sha256' "$frozen_manifest") || {
      printf 'frozen manifest does not bind %s\n' "$name" >&2
      return 2
    }
    printf '%s\n' "$frozen"
    return 0
  fi
  sha "$trajectories/$name"
}

archive_digest() {
  if [ -n "$archive_sha" ]; then printf '%s\n' "$archive_sha"; else sha "$archive"; fi
}

receipt_head() {
  local receipt="" arg
  while [ $# -gt 0 ]; do
    case "$1" in
      --receipt) receipt=${2:-}; shift 2 ;;
      *) shift ;;
    esac
  done
  [ -n "$receipt" ] && [ -f "$receipt/admission.json" ] && jq -r '.head_commit // empty' "$receipt/admission.json" 2>/dev/null
}

admission_run() {
  local verb="$1" name="$2" role="$3"
  shift 3
  local trajectory="$trajectories/$name.$role.json"
  local trajectory_digest args head_commit recorded_head role_source
  [ -n "$sdk" ] || { printf 'render admission needs RENDER_SDK\n' >&2; return 2; }
  [ -f "$trajectory" ] || { printf 'missing trajectory: %s\n' "$trajectory" >&2; return 2; }
  trajectory_digest=$(trajectory_sha "$name" "$role") || return 2
  head_commit=$(git rev-parse HEAD)
  role_source=$source_commit
  if [ "$role" = stock ]; then
    recorded_head=$(receipt_head "$@")
    [ -n "$recorded_head" ] && head_commit=$recorded_head
    if [ -n "$stock_packet" ]; then
      role_source=$(jq -er '.source_commit' "$stock_packet") || { printf 'stock packet lacks source_commit\n' >&2; return 2; }
    fi
  fi
  args=(--name "$name" --role "$role" --source-commit "$role_source" --head-commit "$head_commit"
    --sdk "$sdk" --fujimod-paths bazel-bin/emulation/FujiModPaths.hs
    --trajectory "$trajectory" --trajectory-sha256 "$trajectory_digest"
    --nand "$nand" --boot-rom "$boot_rom" --run-document "$run_document")
  if [ "$role" = owned ] && [ -n "$composed_dat" ]; then
    local contract digest
    contract=$(dirname "$composed_dat")/saclac-contract.json
    digest=$(jq -er '.dat_sha256' "$composed_dat.json") || { printf 'composed DAT has no stage record: %s.json\n' "$composed_dat" >&2; return 2; }
    args+=(--firmware "$composed_dat" --composed-dat-sha256 "$digest" --composed-elf "$composed_elf"
      --composed-elf-sha256 "$(jq -er '.linked_elf_sha256' "$contract")" --composed-publications "$composed_publications"
      --composed-publications-sha256 "$(sha "$composed_publications")")
  elif [ "$role" = owned ]; then
    args+=(--firmware "$firmware" --archive "$archive" --archive-sha256 "$(archive_digest)")
    [ -f "$(dirname "$archive")/render-source-identity.json" ] && args+=(--source-identity "$(dirname "$archive")/render-source-identity.json")
    [ -f "$prelinked/ram-push-manifest.json" ] || { printf 'missing prelinked manifest: %s\n' "$prelinked/ram-push-manifest.json" >&2; return 2; }
    args+=(--prelinked "$prelinked" --prelinked-base "$prelinked_base" --prelinked-size "$(jq -r .size "$prelinked/ram-push-manifest.json")")
    args+=(--checker "$checker")
  elif [ -n "$composed_dat" ]; then
    args+=(--firmware "$stock_dat" --no-push)
  else
    args+=(--firmware "$firmware")
  fi
  "$admission" "$verb" "${args[@]}" "$@"
}

guest_arguments() {
  local name="$1" role="$2" suffix="${3:+-$3}" dir="$1-$2${3:+-$3}" runtime="$4"
  GUEST=(--workspace "$PWD" --ram-push-e2e --cardless --fujimod --installed-nand "$nand"
    --fujimod-run-document "$run_document"
    --trajectories "$trajectories/$name.$role.json"
    --output "$runtime" --receipt-output "$PWD/$runs4/$dir")
  [ -n "$capture_ram" ] && GUEST+=(--capture-ram)
  case "$role" in
    stock) if [ -n "$composed_dat" ]; then
             GUEST+=(--fresh-boot --no-push --firmware "$stock_dat")
           else
             GUEST+=(--unreviewed-relink --firmware "$firmware" --modal-lifetime-guard)
           fi ;;
    owned) if [ -n "$composed_dat" ]; then
             GUEST+=(--fresh-boot --firmware "$composed_dat" --composed-elf "$composed_elf" --composed-publications "$composed_publications")
           else
             GUEST+=(--unreviewed-relink --firmware "$firmware" --ram-push-modal-scoped --modal75-owned-archive "$archive"
               --modal75-retired "$fold/modal75-retired-picker.json" --menu-engine-owned
               "$([ -n "$frame_step" ] && echo --render-frame-owned || echo --render-owned)"
               --modal75-prelinked "$prelinked")
           fi ;;
    *) printf 'role must be stock or owned\n' >&2; return 2 ;;
  esac
}

# The loader fetch guard the composed DAT's stage publishes beside it (platform/protected-fetch-words.json).
composed_environment() {
  [ "$1" = owned ] && [ -n "$composed_dat" ] || return 0
  local words
  words=$(realpath "$(dirname "$composed_dat")/platform/protected-fetch-words.json") || return 2
  launch+=("XM1_PROTECTED_FETCH_WORDS=$words")
}

reuse_stock() {
  local name="$1" role="$2" dir="$1-$2$3"
  [ "$role" = stock ] || return 1
  [ -n "$stock_packet" ] || return 1
  [ -n "$stock_source" ] || { printf 'RENDER_STOCK_REUSE_PACKET needs RENDER_STOCK_REUSE_RECEIPT\n' >&2; return 2; }
  admission_run import "$name" "$role" --packet "$stock_packet" --receipt "$stock_source" --destination "$runs4/$dir" || return 2
  printf '%s imported from the preserved receipt\n' "$dir"
}

run() {
  local name="$1" role="$2" s="${3:+-$3}" dir="$1-$2${3:+-$3}" runs="$runs4"
  [ -e "$O/stop" ] && { printf '%s %s skipped\n' "$name" "$role"; return 0; }
  if [ -d "$runs/$dir" ] && [ -n "$(ls -A "$runs/$dir")" ]; then
    if admission_run verify "$name" "$role" --receipt "$runs/$dir" > /dev/null; then
      printf '%s reused\n' "$dir"
      return 0
    fi
    printf '%s has no matching admission; refusing to skip it\n' "$dir" >&2
    return 2
  fi
  if [ "$role" = stock ] && [ -n "$stock_packet" ]; then
    reuse_stock "$name" "$role" "$s" || return 2
    return 0
  fi
  if [ "$role" = owned ] && [ -n "$composed_dat" ]; then
    composed_run "$name" "${3:-}"
    return
  fi
  guest "$name" "$role" "${3:-}" "$runs/$dir-runtime" "$runs/$dir-viewer.log" "$runs/$dir-run.json"
}

# heap.jq over the guest's XM1_HEAP_LOG directory $O/heap/DIR.log into $O/heap/DIR.json; a guest without a log fails.
heap_summary() {
  local output="$O/heap/$1.json"
  jq -n '[inputs | .file = input_filename]' "$O/heap/$1.log"/heap-*.jsonl | jq -f emulation/menu-engine-pair-trajectories/heap.jq > "$output.partial" \
    && mv "$output.partial" "$output" || { rm -f "$output.partial"; printf '%s: no heap facts\n' "$1" >&2; return 2; }
  printf '%s heap %s\n' "$1" "$(jq -c '{peak_break, refused_sbrk, unreturned}' "$output")"
}

# Runs ROLE's guest into the receipt $runs4/NAME-ROLE[-SUFFIX] and binds a passing receipt's admission.
guest() {
  local name="$1" role="$2" s="${3:+-$3}" dir="$1-$2${3:+-$3}" runtime="$4" log="$5" record="$6" runs="$runs4"
  guest_arguments "$name" "$role" "${3:-}" "$runtime" || return 2
  local bind_admission=()
  if [ "$role" = owned ] && [ -f "$runs/$name-stock$s/admission.json" ]; then
    bind_admission=(--bind-admission "$runs/$name-stock$s")
  fi
  admission_run inputs "$name" "$role" "${bind_admission[@]}" || return 2
  local launch=(env) started finished run_status
  [ -n "${RENDER_VIEWER_GHCRTS:-}" ] && launch+=("GHCRTS=$RENDER_VIEWER_GHCRTS")
  [ -n "${XM1_EMULATOR_SLOTS:-}" ] && launch+=("XM1_EMULATOR_SLOTS=$XM1_EMULATOR_SLOTS")
  [ -n "${XM1_DEVICE_STORE_LOG:-}" ] && launch+=("XM1_DEVICE_STORE_LOG=$(realpath -m "$XM1_DEVICE_STORE_LOG")")
  [ -n "${XM1_DEVICE_STORE_RAW:-}" ] && launch+=("XM1_DEVICE_STORE_RAW=$XM1_DEVICE_STORE_RAW")
  composed_environment "$role" || return 2
  rm -rf "$O/heap/$dir.log" "$O/heap/$dir.json"
  launch+=("XM1_HEAP_LOG=$(realpath -m "$O/heap/$dir.log")")
  started=$(date +%s%N)
  "${launch[@]}" devenv shell -- bazel-bin/emulation/xm1-viewer "${GUEST[@]}" \
    < /dev/null > "$log" 2>&1
  run_status=$?
  finished=$(date +%s%N)
  jq -n --arg role "$role" --arg name "$name" --arg started "$started" --arg finished "$finished" \
    --argjson status "$run_status" --argjson elapsed "$((finished - started))" \
    '{name:$name,role:$role,guest_exit_code:$status,started_unix_ns:$started,finished_unix_ns:$finished,elapsed_ns:$elapsed}' \
    > "$record"
  printf '%s exit=%s\n' "$dir" "$run_status"
  heap_summary "$dir" || return 2
  if [ "$run_status" -eq 0 ]; then
    admission_run bind "$name" "$role" --receipt "$runs/$dir" || return 2
  fi
  return "$run_status"
}

# A run-output run of the composed owned role's own, labelled render-pair-composed-NAME[-SUFFIX], also under a caller's run.
composed_command() {
  COMPOSED=(env -u XM1_RUN_DIR -u XM1_RUN_WORK -u XM1_RUN_RESULT devenv shell -- run-output exec
    --label "render-pair-composed-$1${2:+-$2}" -- bash emulation/menu-engine-pair-trajectories/run-render-pairs.sh composed-guest "$1" "$2")
}

composed_run() {
  composed_command "$1" "$2"
  "${COMPOSED[@]}"
}

# Runs inside the run composed_command opens.
composed_guest() {
  local name="$1" dir="$1-owned${2:+-$2}" status
  [ -n "$composed_dat" ] && [ -n "${XM1_RUN_RESULT:-}" ] && [ -n "${XM1_RUN_WORK:-}" ] || {
    printf 'composed-guest runs inside the run that run NAME owned opens\n' >&2; return 2; }
  guest "$name" owned "$2" "$XM1_RUN_WORK/runtime" "$XM1_RUN_RESULT/viewer.log" "$XM1_RUN_RESULT/guest-run.json"
  status=$?
  cp "$O/heap/$dir.json" "$XM1_RUN_RESULT/heap.json" || return 2
  if [ "$status" -eq 0 ]; then
    cp "$runs4/$dir/admission.json" "$runs4/$dir/e2e-result.json" "$XM1_RUN_RESULT/" || return 2
  elif [ -e "$runs4/$dir" ]; then
    mv "$runs4/$dir" "$XM1_RUN_WORK/receipt" || return 2
  fi
  return "$status"
}

admit() {
  local name="$1" role="$2" s="${3:+-$3}" dir="$1-$2${3:+-$3}"
  if [ -d "$runs4/$dir" ] && [ -n "$(ls -A "$runs4/$dir")" ]; then
    if admission_run verify "$name" "$role" --receipt "$runs4/$dir"; then
      printf '%s reused\n' "$dir"
      return 0
    fi
    printf '%s has no matching admission; refusing to skip it\n' "$dir" >&2
    return 2
  fi
  if [ "$role" = stock ] && [ -n "$stock_packet" ]; then
    reuse_stock "$name" "$role" "$s" || return 2
    return
  fi
  if [ "$role" = owned ] && [ -n "$composed_dat" ]; then
    composed_command "$name" "${3:-}"
    printf 'the composed owned role runs in its own run:\n'
    printf '%q ' "${COMPOSED[@]}"
    printf '\n'
    return 0
  fi
  guest_arguments "$name" "$role" "${s#-}" "$runs4/$dir-runtime" || return 2
  local bind_admission=()
  if [ "$role" = owned ] && [ -f "$runs4/$name-stock$s/admission.json" ]; then
    bind_admission=(--bind-admission "$runs4/$name-stock$s")
  fi
  admission_run inputs "$name" "$role" "${bind_admission[@]}" || return 2
  printf 'admitted %s %s inputs; guest command:\n' "$name" "$role"
  local launch=(env)
  [ -n "${RENDER_VIEWER_GHCRTS:-}" ] && launch+=("GHCRTS=$RENDER_VIEWER_GHCRTS")
  [ -n "${XM1_EMULATOR_SLOTS:-}" ] && launch+=("XM1_EMULATOR_SLOTS=$XM1_EMULATOR_SLOTS")
  composed_environment "$role" || return 2
  printf '%q ' "${launch[@]}" devenv shell -- bazel-bin/emulation/xm1-viewer "${GUEST[@]}"
  printf '\n'
}

check() {
  local name="$1" s="${2:+-$2}" runs="$runs4" results="${RENDER_CHECK_OUTPUT:-$runs4}"
  local output
  mkdir -p "$results" || return 1
  for output in render-mode.json pair-check.txt settings.json settings-check.txt render.json render-check.txt checks.json; do
    [ ! -e "$results/$name$s-$output" ] || { printf 'comparison output already exists: %s\n' "$results/$name$s-$output" >&2; return 2; }
  done
  admission_run verify "$name" stock --receipt "$runs/$name-stock$s" > /dev/null || { printf '%s stock receipt is not admitted\n' "$name$s" >&2; return 2; }
  admission_run verify "$name" owned --receipt "$runs/$name-owned$s" > /dev/null || { printf '%s owned receipt is not admitted\n' "$name$s" >&2; return 2; }
  local clock=() composed=() captures=()
  if [ -n "$composed_dat" ]; then
    composed=(--composed "$composed_dat" "$composed_elf" "$composed_publications")
    captures=(--captures "$(jq -r '[.menu_receipts[].label] | join(",")' "$runs/$name-owned$s/e2e-result.json")") || return 2
  fi
  local stock_draws owned_draws mode=required reason='At least one role reached a render drawer entry.'
  local pair_check=bazel-bin/replacement/modal_runtime/menu-engine-pair-check
  stock_draws=$("$pair_check" --count-drawers "$runs/$name-stock$s") || { printf '%s stock observation count refused\n' "$name$s" >&2; return 2; }
  owned_draws=$("$pair_check" --count-drawers "$runs/$name-owned$s") || { printf '%s owned observation count refused\n' "$name$s" >&2; return 2; }
  local render_mode=(--render)
  if (( stock_draws == 0 && owned_draws == 0 )); then
    render_mode+=(--render-draw-free)
    mode=draw-free
    reason='Neither role reached tree, picker or pane entry in any observed segment.'
  fi
  if [ -n "$frame_step" ]; then render_mode+=(--render-frame-record "$prelinked/render-frame-record.json"); fi
  jq -n --arg mode "$mode" --arg reason "$reason" --argjson stock "$stock_draws" --argjson owned "$owned_draws" \
    '{mode:$mode,reason:$reason,stock_draw_entries:$stock,owned_draw_entries:$owned}' > "$results/$name$s-render-mode.json"
  if [ -n "${RENDER_CLOCK_RESOURCE:-}" ]; then clock=(--render-clock-resource "$RENDER_CLOCK_RESOURCE"); fi
  bazel-bin/replacement/modal_runtime/menu-engine-pair-check "${render_mode[@]}" --render-banks "$render_banks" "${clock[@]}" "${composed[@]}" --tables "$S/menu-tables.json" --package-plan "$M/bank-plan.json" \
    --stock "$runs/$name-stock$s" --owned "$runs/$name-owned$s" > "$results/$name$s-pair-check.txt" 2>&1
  local engine_status=$?
  printf '%s pair-check exit=%s\n' "$name$s" "$engine_status"
  bazel-bin/emulation/modal-settings-compare "$runs/$name-stock$s" "$runs/$name-owned$s" "$results/$name$s-settings.json" "${composed[@]}" > "$results/$name$s-settings-check.txt" 2>&1
  local settings_status=$?
  [ -f "$results/$name$s-settings.json" ] || settings_status=1
  printf '%s settings exit=%s %s\n' "$name$s" "$settings_status" "$(jq -c '{equal, problem}' "$results/$name$s-settings.json" 2>/dev/null)"
  local exclusions=()
  case "$name" in
    oracle-frame-fixed-open|oracle-fixed-wrap|oracle-framed-pop-back) exclusions=(--clock-exclusions emulation/menu-engine-pair-trajectories/clock-exclusions.json) ;;
    oracle-framed-push) exclusions=(--clock-exclusions emulation/menu-engine-pair-trajectories/clock-exclusions-framed-push.json) ;;
  esac
  bazel-bin/emulation/render-compare "$runs/$name-stock$s/e2e-result-render.json" "$runs/$name-owned$s/e2e-result-render.json" "$results/$name$s-render.json" "${exclusions[@]}" "${captures[@]}" > "$results/$name$s-render-check.txt" 2>&1
  local render_status=$?
  [ -f "$results/$name$s-render.json" ] || render_status=1
  printf '%s render exit=%s equal=%s\n' "$name$s" "$render_status" "$(jq -r .equal "$results/$name$s-render.json" 2>/dev/null)"
  jq -n --argjson engine "$engine_status" --argjson settings "$settings_status" --argjson render "$render_status" \
    '{menu_engine_pair_check:$engine,modal_settings_compare:$settings,render_compare:$render}' > "$results/$name$s-checks.json"
  (( engine_status == 0 && settings_status == 0 && render_status == 0 ))
}

# suite[-SUFFIX].json: each cohort case's comparison exits and the stock-side execution they rest
# on (engine stage events and drawer entries in the stock receipt), with cohort totals.
summary() {
  local s="${1:+-$1}" results="${RENDER_CHECK_OUTPUT:-$runs4}" name stock_events owned_events firmware
  shift
  [ ! -e "$results/suite$s.json" ] || { printf 'suite summary already exists: %s\n' "$results/suite$s.json" >&2; return 2; }
  firmware=$(jq -r '.inputs.installed_dat // empty' "$runs4/$1-stock$s/admission.json" 2>/dev/null)
  for name in "$@"; do
    if [ ! -f "$results/$name$s-checks.json" ]; then
      jq -n --arg name "$name" '{name:$name,checked:false,passed:false}'
      continue
    fi
    stock_events=$(sed -n '/^StockRole: [0-9]* stage events/{s/^StockRole: \([0-9]*\).*/\1/p;q;}' "$results/$name$s-pair-check.txt")
    owned_events=$(sed -n '/^OwnedRole: [0-9]* stage events/{s/^OwnedRole: \([0-9]*\).*/\1/p;q;}' "$results/$name$s-pair-check.txt")
    jq -n --arg name "$name" --argjson stock_events "${stock_events:-null}" --argjson owned_events "${owned_events:-null}" \
      --slurpfile mode "$results/$name$s-render-mode.json" --slurpfile checks "$results/$name$s-checks.json" \
      '{name:$name,checked:true,passed:([$checks[0][]] | all(. == 0)),checks:$checks[0],render_mode:$mode[0].mode
        ,stock_draw_entries:$mode[0].stock_draw_entries,owned_draw_entries:$mode[0].owned_draw_entries
        ,stock_stage_events:$stock_events,owned_stage_events:$owned_events}'
  done | jq -s --arg firmware "$firmware" --arg archive "$(archive_digest)" --arg source "$source_commit" \
    '{firmware_sha256:$firmware,archive_sha256:$archive,source_commit:$source,cases:length
     ,passed:(map(select(.passed))|length),failed:[.[] | select(.passed | not) | .name]
     ,draw_cases:(map(select(.render_mode == "required"))|length)
     ,draw_free_cases:(map(select(.render_mode == "draw-free"))|length)
     ,stock_draw_entries:(map(.stock_draw_entries // 0)|add),owned_draw_entries:(map(.owned_draw_entries // 0)|add)
     ,stock_engine_executed_cases:(map(select((.stock_stage_events // 0) > 0))|length)
     ,stock_drawer_executed_cases:(map(select((.stock_draw_entries // 0) > 0))|length)
     ,case_results:.}' > "$results/suite$s.json"
}

all_names() { for p in "${pickers[@]}"; do echo "picker-$p"; done; for n in "${oracles[@]}"; do echo "oracle-$n"; done; }
# The cohort's routes, less those a composed owned role drops.
names() { if [ -n "$composed_dat" ] && [ -f "$dropped" ]; then all_names | grep -vxFf "$dropped"; else all_names; fi; }

case "${1:-}" in
  names) names ;;
  build) build ;;
  prepare) prepare ;;
  trajectories) shift; write_trajectories "$@" ;;
  run) run "$2" "$3" "${4:-}" ;;
  admit) admit "$2" "$3" "${4:-}" ;;
  composed-guest) composed_guest "$2" "${3:-}" ;;
  all) for name in $(names); do run "$name" stock "${2:-}" || exit "$?"; run "$name" owned "${2:-}" || exit "$?"; done ;;
  rerun) echo "Use run NAME ROLE SUFFIX for a separately named receipt" >&2; exit 2 ;;
  check) if [ -n "${2:-}" ]; then check "$2" "${3:-}"; else status=0; for name in $(names); do check "$name" "${3:-}" || status=1; done; summary "${3:-}" $(names) || status=1; exit "$status"; fi ;;
  *) printf 'usage: %s build|prepare|trajectories [NAME...]|names|run NAME ROLE [SUFFIX]|admit NAME ROLE [SUFFIX]|all [SUFFIX]|check [NAME [SUFFIX]]\n' "$0" >&2; exit 2 ;;
esac