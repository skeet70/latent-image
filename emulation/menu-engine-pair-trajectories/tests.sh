#!/usr/bin/env bash
set -euo pipefail
jq=$1
sha256sum=$2
D=emulation/menu-engine-pair-trajectories
fixture=$D/default-sha256.json
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# The pinned digests predate the presented-frame completion and the heap reads and sites; every trajectory carries both
# heap forms.
legacy_output() {
  "$jq" -e '
    ([.trace_sites[] | select(.[1] | startswith("heap-extend")) | .[0]] == ["0072b110", "0089d110", "0089d188"]) and
    all(.before_unload[], .after_unload[]; [.reads[]? | select(type == "array" and .[0] == "heap-break")] == [["heap-break", "00829a08", 4]])
  ' "$tmp/output" > /dev/null
  "$jq" '.trace_sites |= map(select(.[1] | startswith("heap-extend") | not))
    | (.before_unload, .after_unload) |= map(if .reads then .reads |= map(select(type != "array" or .[0] != "heap-break")) else . end)
    | walk(if type == "array" and length == 5 and (.[4] | type) == "object" and .[4].completion? == "presented-frame" then if (.[4] | keys) == ["completion"] then .[0:4] else .[4] |= del(.completion) end else . end)' "$tmp/output" > "$tmp/legacy"
  "$jq" -e 'all(.before_unload[] | select(.phase == "close-menu"); .steps[-1][4].completion == "presented-frame")' "$tmp/output" > /dev/null
}
while IFS=$'\t' read -r role name expected; do
  "$jq" -L "$D" --arg role "$role" -f "$D/picker.jq" "emulation/modal75-picker-trajectories/$name.json" > "$tmp/output"
  legacy_output
  read -r actual _ < <("$sha256sum" "$tmp/legacy")
  test "$actual" = "$expected"
  "$jq" -L "$D" --arg role "$role" --argjson render false -f "$D/picker.jq" "emulation/modal75-picker-trajectories/$name.json" > "$tmp/explicit"
  cmp "$tmp/output" "$tmp/explicit"
done < <("$jq" -r '.outputs[] | @tsv' "$fixture")
graph=$("$jq" -c '.oracle_graph' "$fixture")
config=$("$jq" -c '.oracle_config' "$fixture")
while IFS=$'\t' read -r role kind expected; do
  landing=null
  sample=null
  case "$kind" in landing|both) landing='[1,5,2]' ;; esac
  case "$kind" in sample|both) sample='[["ok",1,5,2],["back",1,5,2]]' ;; esac
  "$jq" -n -L "$D" --arg role "$role" --arg name synthetic --argjson graph "$graph" --argjson config "$config" \
    --argjson landing "$landing" --argjson sample "$sample" -f "$D/oracle.jq" > "$tmp/output"
  legacy_output
  read -r actual _ < <("$sha256sum" "$tmp/legacy")
  test "$actual" = "$expected"
done < <("$jq" -r '.oracles[] | @tsv' "$fixture")
for role in stock owned; do
  "$jq" -L "$D" --arg role "$role" --argjson render true --argjson render_banks '[1,3]' -f "$D/picker.jq" emulation/modal75-picker-trajectories/picker-15.json > "$tmp/render"
  "$jq" -e --arg role "$role" '
    (.before_unload[0].phase == "render-baseline") and
    ([.trace_sites[] | select(.[1] == "render-tree-entry") | .[2].reads[0]] == [{sp:0,bytes:28}]) and
    ([.trace_sites[] | select(.[1] == "render-tree-return") | .[2].reads[0]] == [{sp:196,bytes:68}]) and
    ([.trace_sites[] | select(.[1] == "render-picker-return") | .[2].reads[0]] == [{sp:156,bytes:68}]) and
    ([.trace_sites[] | select(.[1] == "render-picker-fn-return") | .[2].reads[0]] == [{sp:76,bytes:68}]) and
    ([.trace_sites[] | select(.[1] == "render-tree-return") | .[2].reads | length] == [20]) and
    ([.trace_sites[] | select(.[1] == "render-pane-entry") | [.[0],.[2].reads[2]]] == [["011662a0",["015e64d8",40]]]) and
    ([.trace_sites[] | select(.[1] == "render-pane-return") | [.[0],.[2].reads[0]]] == [["01158184",["015e650c",68]]]) and
    ([.trace_sites[] | select(.[1] == "render-pane-stock") | .[0]] == ["011662a4"]) and
    ([.trace_sites[] | select(.[1] | endswith("-adapter"))] | length == (if $role == "owned" then 3 else 0 end)) and
    ([.trace_sites[] | select(.[1] == "render-draw-root-entry") | .[0]] == ["0115815c"]) and
    ([.trace_sites[] | select(.[1] == "render-osd-increment") | .[0]] == ["006d7d44"]) and
    ([.trace_sites[] | select(.[1] | startswith("render-presenter-")) | .[0]] | length == 16 and (unique | length) == 16) and
    ([.trace_sites[] | select(.[1] == "render-frame-step") | .[0]] == ["006d7920"]) and
    ([.trace_sites[] | .[0]] | length == (unique | length)) and
    ([.trace_sites[] | .[1]] | length == (unique | length)) and
    all(.before_unload[]; [.reads[]? | select(.[0] | startswith("task-"))] ==
      [["task-records","4005ff0c",6720],["task-definitions","4005beac",4800],["task-stacks","00a4a000",20480]]) and
    all(.trace_sites[] | .[2].reads[]?; (if type == "object" then .bytes else .[1] end) <= 4096)
  ' "$tmp/render" > /dev/null
  if "$jq" -L "$D" --arg role "$role" --argjson render true --argjson render_banks '[19]' -f "$D/picker.jq" emulation/modal75-picker-trajectories/picker-15.json > /dev/null 2>&1; then exit 1; fi
  "$jq" -L "$D" --arg role "$role" --argjson render true --argjson frame_objects '[9445720,9445724]' -f "$D/picker.jq" emulation/modal75-picker-trajectories/picker-15.json > "$tmp/frame"
  "$jq" -e '[.trace_sites[] | select(.[0] == "006d7920") | .[1]] == ["frame-step-entry"]' "$tmp/frame" > /dev/null
done
for role in stock owned; do
  for name in fn fn-down fn-auto-open; do
    case "$name" in
      fn) key=fn; landing='[99,321,17]'; path='[]' ;;
      fn-down) key=down; landing='[99,321,18]'; path='[["fn",99,321,17]]' ;;
      fn-auto-open) key=right; landing='[36,330,0]'; path='[["fn",99,321,17],["down",99,321,18],["down",99,321,20]]' ;;
    esac
    receipt=$("$jq" -nc --arg key "$key" --argjson landing "$landing" '[{key:$key,key_reply:{menu:{menu_id:$landing[0],setting_id:$landing[1],cursor:$landing[2]}}}]')
    "$jq" -n -L "$D" --arg role "$role" --arg name "$name" --arg receipt_source synthetic --argjson receipt "$receipt" \
      --argjson sample '[["ok",1,5,2],["back",1,5,2]]' --argjson render true --argjson render_banks '[1]' \
      --slurpfile config "emulation/menu-oracle-$name.json" -f "$D/fn-oracle.jq" > "$tmp/fn"
    "$jq" -e --arg key "$key" --argjson landing "$landing" --argjson path "$path" '
      ([.before_unload[] | select(.phase == "oracle-path") | .steps[]] == $path) and
      ([.before_unload[] | select(.phase == "oracle-key") | .steps[]] == [[$key] + $landing]) and
      (.before_unload[-1].phase == "close-menu" and .before_unload[-1].steps == [["back"] + $landing + [{completion:"presented-frame"}]]) and
      (.before_unload[0].phase == "render-baseline")
    ' "$tmp/fn" > /dev/null
  done
done
if "$jq" -n -L "$D" --arg role stock --arg name fn-instant-af --arg receipt_source synthetic --argjson receipt "$receipt" \
  --argjson sample '[]' --slurpfile config emulation/menu-oracle-fn-auto-open.json -f "$D/fn-oracle.jq" > /dev/null 2>&1; then exit 1; fi
for role in stock owned; do
  "$jq" -L "$D" --arg role "$role" --argjson render true -f "$D/picker.jq" emulation/modal75-picker-trajectories/picker-260.json > "$tmp/picker"
  "$jq" --arg role "$role" --arg route close-pop --arg receipt_source synthetic -f "$D/value.jq" "$tmp/picker" > "$tmp/value"
  "$jq" -e --arg role "$role" '
    ([.before_unload[] | [.phase, .steps]] == [
      ["render-baseline", []], ["package-menu-prefix", []],
      ["picker-route", [["ok",1,5,2],["down",1,5,3]]],
      ["value-open", [["ok",1,246,0]]], ["value-close", [["half-press",1,246,0]]],
      ["value-reopen", [["ok",1,5,3]]], ["other-route", [["down",1,5,4],["down",1,5,5]]],
      ["other-open", [["ok",1,260,0]]], ["other-move", [["down",1,260,1]]],
      ["other-cancel", [["back",1,5,5]]], ["other-reopen", [["ok",1,260,0]]],
      ["other-leave", [["back",1,5,5]]], ["close-menu", [["back",1,5,5,{completion:"presented-frame"}]]]]) and
    ([.trace_sites[] | select(.[0] == "00d51b58") | .[1]] == ["stock-value-size-arm"]) and
    ([.trace_sites[] | select(.[0] == "00d5b350") | .[1]] == ["value-notify"]) and
    ([.trace_sites[] | select(.[1] == "owned-value-apply")] | length == (if $role == "owned" then 1 else 0 end)) and
    ([.source_bindings[] | select(.source == "synthetic")] | length == 1)
  ' "$tmp/value" > /dev/null
  "$jq" --arg role "$role" -f "$D/value.jq" "$tmp/picker" > "$tmp/sites"
  "$jq" -e --slurpfile picker "$tmp/picker" '.before_unload == $picker[0].before_unload
    and ([.trace_sites[] | select(.[0] == "00d51b58")] | length == 1)
    and ([.trace_sites[] | select(.[0] == "00d5b350") | .[1]] == ["value-notify"])' "$tmp/sites" > /dev/null
  "$jq" -L "$D" --arg role "$role" -f "$D/picker.jq" emulation/modal75-picker-trajectories/picker-15.json > "$tmp/other"
  if "$jq" --arg role "$role" --arg route close-pop --arg receipt_source synthetic -f "$D/value.jq" "$tmp/other" > /dev/null 2>&1; then exit 1; fi
  if "$jq" --arg role "$role" --arg route close-pop -f "$D/value.jq" "$tmp/picker" > /dev/null 2>&1; then exit 1; fi
done
"$jq" -L "$D" --arg role owned --argjson composed true -f "$D/picker.jq" emulation/modal75-picker-trajectories/picker-15.json > "$tmp/composed"
"$jq" -e '
  ([.before_unload[] | select(.phase == "picker-route") | .steps[0:2][]] == [["ok",1,5,2],["up",1,5,32]]) and
  ([.before_unload[].steps[] | select(.[1:4] == [1,5,33] or .[1:4] == [1,5,34])] | length == 0) and
  ([.before_unload[].reads[]? | select(.[1] == "runtime:rb_resident")] | length == 0) and
  ([.before_unload[].read_preservations[]? | select(.read == "resident")] | length == 0) and
  (.after_unload == []) and
  ([.trace_sites[] | select(.[1] == "unit-halt") | .[0]] == ["runtime:rb_unit_halt_site"]) and
  ([.trace_sites[] | select(.[1] == "frame-owned-osd-increment") | .[0]] == ["runtime:rb_render_frame_front_store"]) and
  ([.trace_sites[] | select(.[1] == "render-draw-root-adapter") | .[0]] == ["runtime:rb_render_draw_root"])
' "$tmp/composed" > /dev/null
"$jq" -L "$D" --arg role stock --argjson composed true -f "$D/picker.jq" emulation/modal75-picker-trajectories/picker-15.json > "$tmp/no-push"
"$jq" -e --slurpfile owned "$tmp/composed" '
  ([.before_unload[].steps] == [$owned[0].before_unload[].steps]) and
  ([.before_unload[].reads[]? | select(type == "array" and (.[1] | tostring | startswith("runtime:")))] | length == 0) and
  (.after_unload == []) and
  ([.trace_sites[] | select(.[0] | startswith("runtime:"))] | length == 0) and
  ([.trace_sites[] | select(.[1] == "shared-modal-entry")] | length == 1)
' "$tmp/no-push" > /dev/null
"$jq" -L "$D" --arg role owned -f "$D/picker.jq" emulation/modal75-picker-trajectories/picker-36.json > "$tmp/package"
"$jq" -L "$D" --arg role owned --argjson composed true -f "$D/picker.jq" emulation/modal75-picker-trajectories/picker-36.json > "$tmp/composed"
"$jq" -e --slurpfile package "$tmp/package" '[.before_unload[].steps] == [$package[0].before_unload[].steps]' "$tmp/composed" > /dev/null
"$jq" '.before_unload[1].steps += [["down",1,5,33]]' emulation/modal75-picker-trajectories/picker-36.json > "$tmp/bank-page.json"
"$jq" -L "$D" --arg role owned -f "$D/picker.jq" "$tmp/bank-page.json" > /dev/null
if "$jq" -L "$D" --arg role owned --argjson composed true -f "$D/picker.jq" "$tmp/bank-page.json" > /dev/null 2>&1; then exit 1; fi
"$jq" -n '{contexts: [
  {site: "heap-extend", registers: {r0: "0x0", r1: "0x2000"}, memory: ["0010a900"]},
  {site: "heap-extend-return", registers: {r0: "0xa91000"}, memory: ["0030a900"]},
  {site: "heap-extend", registers: {r0: "0x0", r1: "0x1000"}, memory: ["0030a900"]},
  {site: "heap-extend-correction-return", registers: {r0: "0xffffffff"}, memory: ["0030a900"]},
  {site: "heap-extend-return", registers: {r0: "0xffffffff"}, memory: ["0030a900"]}]}' > "$tmp/session.json"
"$jq" -n '[{reads: [{label: "heap-break", address: "0x00829a08", bytes: "0020a900"}]}, {reads: [{label: "heap-break", address: "0x00829a08", bytes: "0000a900"}]}]' > "$tmp/observations.json"
"$jq" -n --slurpfile session "$tmp/session.json" --slurpfile observations "$tmp/observations.json" -f "$D/heap.jq" > "$tmp/heap.json"
"$jq" -e '. == {schema: 1, peak_break: "0x00a93000", peak_bytes_from_arena_base: 136704, extensions: 3, refused_sbrk: 2}' "$tmp/heap.json" > /dev/null
"$jq" -n '{contexts: []}' > "$tmp/session.json"
if "$jq" -n --slurpfile session "$tmp/session.json" --slurpfile observations <(printf '[]') -f "$D/heap.jq" > /dev/null 2>&1; then exit 1; fi
printf 'default trajectory bytes and opt-in render captures pass\n'
