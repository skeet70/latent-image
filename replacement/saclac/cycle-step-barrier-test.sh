#!/usr/bin/env bash
set -euo pipefail

step=$1 runner=$2 jq=$3
work=$(mktemp -d "${TEST_TMPDIR:?}/cycle-step.XXXXXX")
verdicts=${TEST_UNDECLARED_OUTPUTS_DIR:-$work}
sha() { sha256sum "$1" | cut -d' ' -f1; }

# Synthetic A32 at the cycle entry, with no firmware bytes. It marks one retained byte
# and posts one byte through the CLI's native post trampoline. Only the barrier slot varies.
entry=0x00f01be4
image_base=0x00bf1a00
state_base=0x01690000
for variant in plain barrier; do
  if [[ $variant == barrier ]]; then
    slot='\x5f\xf0\x7f\xf5' # dmb sy
  else
    slot='\x00\x00\xa0\xe1' # mov r0, r0
  fi
  {
    printf '\x10\x40\x2d\xe9' # push {r4, lr}
    printf '\x07\x00\xa0\xe3' # mov r0, #7 (queue)
    printf '\x27\x18\xa0\xe1\x01\x18\xa0\xe1' # r1 = r7 rounded down to the state base
    printf '\x5a\x40\xa0\xe3\x10\x40\xc1\xe5' # strb 0x5a at [r1, #16]
    printf '%b' "$slot"
    printf '\x0d\x8d\xe0\xeb' # bl 0x0072503c (post)
    printf '\x10\x80\xbd\xe8' # pop {r4, pc}
  } | dd of="$work/$variant.bin" bs=1 seek="$((entry-image_base))" status=none
  truncate -s "$((entry-image_base+128))" "$work/$variant.bin"
done
: > "$work/empty.bin"
cat > "$work/fields.json" <<'JSON'
{"schema":1,"source_commit":"synthetic: cycle-step-barrier-test.sh","messages":[{"direction":"outgoing","queue":7,"operation":4660,"bytes":1,"fields":[{"name":"sample","offset":0,"bytes":1,"sources":["synthetic A32 fixture and captured descriptor in cycle-step-barrier-test.sh"]}],"padding":[]}]}
JSON

# The captured descriptor names operation 0x1234 and points to the byte 0xa5 at offset 12.
printf '\x34\x12\x00\x00\x01\x00\x00\x00\x0c\x00\x69\x01\xa5\x00\x00\x00' > "$work/descriptor.bin"
for state in wake match changed; do
  cp "$work/descriptor.bin" "$work/$state.bin"
done
printf '\x00' >> "$work/wake.bin"
printf '\x5a' >> "$work/match.bin"
printf '\x5b' >> "$work/changed.bin"
"$jq" -n --argjson base "$((state_base))" '{interface:{shared:[{start:($base+16),end:($base+17)}]}}' > "$work/sites.json"
# The receive stub's write at 0x0169d380 must be mapped even though the fixture never calls it.
dump_bytes=$((0x0169d381-state_base))
for state in wake match changed; do
  truncate -s "$dump_bytes" "$work/$state.bin"
done

run() {
  local name=$1 variant=$2 post=$3 state=$4 expected=$5
  local out=$verdicts/$name.json code=0 image=$work/$variant.bin
  "$jq" -n --argjson base "$((state_base))" --argjson bytes "$dump_bytes" --arg initial "$(sha "$work/wake.bin")" \
    --arg end "$(sha "$work/$state.bin")" --arg file "$state.bin" '
      ["wake","frame","window-completion"] as $labels | {diagnostic:{
      dump_plans:[$labels[] | {label:.,ranges:[{start:$base,end:($base+$bytes)}]}],
      dumps:[range(3) as $i | {label:$labels[$i],index:0,instructions:(10*($i+1)),bytes:$bytes}
        + (if $i==2 then {file:$file,sha256:$end} else {file:"wake.bin",sha256:$initial} end)]}}' > "$work/result.json"
  "$jq" -n --argjson post "$post" '{interface:{events:[
      {instructions:10,event:{kind:"queue-in",operation:15179,sender:47,payload:[0]}},
      {instructions:25,event:{kind:"peer-request",queue:7,operation:4660,payload:[$post]}}]}}' > "$work/census.json"
  "$jq" -n --arg id5 "$(sha "$image")" --arg empty "$(sha "$work/empty.bin")" --argjson entry "$((entry))" '
      {schema:1,identity:{image5:$id5,image4:$empty,loader_a:$empty},
      windows5:[{base:$entry,size:128}],windows4:[],windows0:[],function_starts:[],state_granules:[],scratch_pages:[]}' > "$work/closure.json"
  "$step" --runner "$runner" --id5 "$image" --id4 "$work/empty.bin" --loader "$work/empty.bin" \
    --sites "$work/sites.json" --fields "$work/fields.json" --closure "$work/closure.json" \
    --work "$work/native" --out "$out" --lane "stock:$work/result.json:$work/census.json:$work" || code=$?
  if [[ $code != "$expected" ]]; then
    [[ ! -f $out ]] || "$jq" . "$out" >&2
    printf '%s: expected exit %s, got %s\n' "$name" "$expected" "$code" >&2
    return 1
  fi
  sha256sum "$step" "$runner" "$image" "$work/empty.bin" "$work/fields.json" "$work/sites.json" \
    "$work/closure.json" "$work/wake.bin" "$work/$state.bin" "$work/result.json" "$work/census.json" > "$verdicts/$name.inputs.sha256"
}

run plain plain 165 match 0
run barrier barrier 165 match 0
run post-changed barrier 166 match 1
run state-changed barrier 165 changed 1

"$jq" -es '
  def cycle: .lanes[0].cycles[0];
  def front: .stock_qualified and (cycle | .outputs_equal and .state_equal
    and .differing_count==0 and .access_total>0
    and (.native_posts | map({queue,operation,payload}))==[{queue:7,operation:"0x00001234",payload:"a5"}]);
  length==2 and all(.[]; .comparison_excludes==["barrier"] and front)
  and (.[0] | cycle.barrier_rows)==0 and (.[1] | cycle.barrier_rows)==1
  and (.[0] | cycle.access_total)==(.[1] | cycle.access_total)
' "$verdicts/plain.json" "$verdicts/barrier.json"
"$jq" -e '
  .stock_qualified==false and (.lanes[0].cycles[0]|
    .barrier_rows==1 and .outputs_equal==false and .state_equal
    and .native_posts[0].payload=="a5" and .observed_posts[0].payload=="a6")
' "$verdicts/post-changed.json"
"$jq" -e '
  .stock_qualified==false and (.lanes[0].cycles[0]|
    .barrier_rows==1 and .outputs_equal and .state_equal==false
    and .differing_count==1 and .differing_bytes==[{address:"0x01690010",predicted:"5a",observed:"5b",declared:true}])
' "$verdicts/state-changed.json"
