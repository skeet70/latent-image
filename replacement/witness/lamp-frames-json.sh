#!/usr/bin/env bash
# witness-decode's text on stdin to JSON: every frame with its named fields, W0's rates, and the whole-word parity-clean
# counts of W0 words, test-terminal frames and runtime-helper check frames. LAMP_FRAMES is
# `stage-root-telemetry lamp-frames FFBOOT` of the image that ran; it names the terminal, whose first word's low byte is
# the task its tick interrupted, and whether the image has the check. Its held_loop_table is the table the image's held-loop
# lines were numbered from; a held-loop frame decoded with another table is refused.
# Usage: witness-decode ... | lamp-frames-json.sh LAMP_FRAMES > frames.json
set -euo pipefail
image=$(jq -ce 'select((.terminal.code | test("^[0-9a-f]{6}00$")) and (.terminal.pc | test("^[0-9a-f]{8}$")) and (.helper_check | type == "boolean"))' "$1")
awk '
  $1 == "frame" { print "F\t" $0; next }
  $1 == "calibration" && NF == 4 { print "C\t" $2 "\t" $4; next }
  $0 == "unit none" { print "U\tnull"; next }
  $1 == "unit" && $3 == "ms" { print "U\t" $2; next }
  $0 == "tick unresolved" { print "T\tnull"; next }
  $1 == "tick" && $3 == "ms" { print "T\t" $2; next }
  match($0, /^  [a-z0-9_]+: /) { print "N\t" substr($0, 3, RLENGTH - 4) "\t" substr($0, RLENGTH + 1); next }
  NF == 0 { next }
  { print "unrecognised line: " $0 > "/dev/stderr"; bad = 1 }
  END { exit bad }' | jq -Rn --argjson image "$image" '
  def frame:
    capture("^frame (?<seconds>[0-9.]+) (?<half>[0-9.]+)ms(?: (?<ticks>[0-9]+)t)? (?<kind>[A-Z][A-Za-z]*)(?<cut> cut)?(?<off> off)?(?<words>(?: [0-9a-f]{8}!?)*)(?: \\((?<detail>.*)\\)(?<site> at 0x[0-9a-f]{8}(?: Thumb)?| core 1 ran Thumb code at 0x[0-9a-f]{8}| Root panicked in a task, call before 0x[0-9a-f]{8})?(?: held loop 0x(?<loop>[0-9a-f]+) if the image.s held_loop_table is 0x(?<table>[0-9a-f]+))?)?$")
    // error("unrecognised frame: " + .)
    | {seconds: (.seconds | tonumber), half_bit_ms: (.half | tonumber), ticks: (.ticks | if . then tonumber else null end), kind,
       cut: (.cut != null), off_stream: (.off != null),
       words: [.words | scan("[0-9a-f]{8}!?") | {value: .[0:8], parity: (endswith("!") | not)}], detail, site: (.site | if . then .[1:] else null end),
       held_loop: (if .loop == null then null elif .table == $image.held_loop_table then "0x" + .loop
         else error("held-loop table 0x" + .table + " in the decoder, " + ($image.held_loop_table // "none") + " in the image") end)};
  def clean: (.words | length) > 0 and all(.words[]; .parity);
  def terminal: .kind == "Fault" and clean and (.words | length) == ($image.terminal.words // 2) and .words[0].value[0:6] == $image.terminal.code[0:6] and .words[1].value == $image.terminal.pc;
  [inputs | split("\t")] as $rows
  | (reduce $rows[] as $row ([]; if $row[0] == "F" then . + [($row[1] | frame) + {fields: {}}]
      elif $row[0] == "N" and length > 0 then .[-1].fields[$row[1]] = $row[2] else . end)) as $frames
  | [$frames[] | select(terminal)] as $terminal
  | [$frames[] | select(.kind == "HelperCheck" and clean)] as $check
  | {image: ($image | {ffboot_sha256, build_id}), frames: $frames, w0_frames: ([$frames[] | select(.kind == "Calibration" and clean and .words[0].value == "a55ac33c")] | length),
     calibration: [$rows[] | select(.[0] == "C") | {half_bit_ms: (.[1] | tonumber), ok: (.[2] == "ok")}],
     unit_ms: ([$rows[] | select(.[0] == "U") | .[1] | fromjson] | first), tick_ms: ([$rows[] | select(.[0] == "T") | .[1] | fromjson] | first),
     terminal: {frame: ($terminal | if length > 0 then .[0].words | map(.value) | join(" ") else null end), count: ($terminal | length)},
     helper_check: {expected: $image.helper_check, count: ($check | length), first: ($check | first | if . then .fields else null end)}}'
