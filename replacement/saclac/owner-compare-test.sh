#!/usr/bin/env bash
set -euo pipefail
compare=$1 old_debug=$2 new_debug=$3 OWNER_DWARFDUMP=$4 objcopy=$5 nm=$6 jq=$7
export OWNER_DWARFDUMP
work=$TEST_TMPDIR
old=$work/old.elf new=$work/new.elf
before=$work/before.bin after=$work/after.bin
"$objcopy" --strip-debug --dump-section .owner="$before" "$old_debug" "$old"
"$objcopy" --strip-debug --dump-section .owner="$after" --dump-section .cells="$work/cells.bin" "$new_debug" "$new"
bridge=$(printf '%s' 'synthetic snapshot source: linked Rust .owner bytes' | sha256sum | cut -d' ' -f1)
receipt() {
  "$jq" -n --arg elf "$(sha256sum "$1" | cut -d' ' -f1)" --arg snapshot "$(sha256sum "$2" | cut -d' ' -f1)" \
    --arg bridge "${3:-$bridge}" '{elf_sha256:$elf,snapshot_sha256:$snapshot,bridge_sha256:$bridge}' > "$2.json"
}
verdict=$work/out/verdict.json
invoke() {
  "$compare" --old-elf "$old" --old-debug "$old_debug" --old-snapshot "$before" \
    --new-elf "$new" --new-debug "$1" --new-snapshot "$2" --symbol OWNER --output "$work/out" "${@:3}"
}
refuses() {
  if invoke "$1" "$2" "${@:4}"; then
    printf 'unexpected acceptance for %s\n' "$3" >&2
    exit 1
  fi
  if ! "$jq" -e "$3" "$verdict" > /dev/null; then
    "$jq" . "$verdict" >&2
    exit 1
  fi
}
mutant=$work/mutant.bin
patch_byte() {
  cp "$after" "$mutant"
  printf '%b' "$2" | dd of="$mutant" bs=1 seek="$1" conv=notrunc status=none
  receipt "$new" "$mutant"
}
patch_address() {
  local name=$1 at=$2 address escaped byte
  address=$("$nm" "$new" | awk -v name="$name" '$3 == name {print $1}')
  address=$((16#$address))
  escaped=''
  for ((i=0;i<4;i++)); do
    printf -v byte '\\x%02x' "$((address >> (8*i) & 255))"
    escaped+=$byte
  done
  patch_byte "$at" "$escaped"
}
receipt "$old" "$before"
receipt "$new" "$after"
invoke "$new_debug" "$after"
"$jq" -e '.verdict == "equal" and .field_values.equal and .compared_bytes == 20
  and .normalized_words == 3 and .raw_stock_words == 1 and .padding_bytes == 0' "$verdict"
"$jq" -e '.changed_aliases | map({old,new}) == [{old:["initialize","initialize_alias"], new:["initialize"]}]' "$verdict"
"$jq" -e '.old_layout_binding.method == "byte_identical_alloc_sections" and .new_layout_binding.method == .old_layout_binding.method' "$verdict"
"$compare" inspect-layout --elf "$new" --debug "$new_debug" --snapshot "$after" --symbol OWNER > "$work/layout.json"
"$jq" -e '.address_words | any(.field == ["end"] and .target == {owned:["OWNER"],offset:32})' "$work/layout.json"
patch_byte 0 '\x06'
refuses "$new_debug" "$mutant" '.changed_bytes == [{offset:0,bytes:1}]'
patch_address OTHER 4
refuses "$new_debug" "$mutant" '.address_mismatches[0].reason | startswith("owned target differs")'
patch_address initialize_alias 12
invoke "$new_debug" "$mutant"
"$jq" -e '.verdict == "equal" and (.changed_aliases | map(.new) == [["initialize_alias"]])' "$verdict"
patch_address stock 4
refuses "$new_debug" "$mutant" '.address_mismatches[0].reason == "mixed ownership"'
patch_byte 4 '\x34\x12\x00\x00'
refuses "$new_debug" "$mutant" '.address_mismatches[0].reason | contains("names no stock symbol")'
patch_byte 1 '\x01'
refuses "$new_debug" "$mutant" '.nonzero_new_padding == [{offset:1,bytes:1}]'
patch_byte 24 '\x01'
refuses "$new_debug" "$mutant" '.nonzero_new_inactive == [{offset:24,bytes:1}]'
patch_byte 20 '\x01'
refuses "$new_debug" "$mutant" '.verdict == "refused" and .error == "old and new active DWARF layouts differ"'
patch_byte 20 '\x02'
refuses "$new_debug" "$mutant" '.verdict == "refused" and (.error | contains("variant for discriminant 2"))'
printf '\x02' | dd of="$before" bs=1 seek=2 conv=notrunc status=none
printf '\x03' | dd of="$before" bs=1 seek=25 conv=notrunc status=none
receipt "$old" "$before"
invoke "$new_debug" "$after"
"$jq" -e '.verdict == "equal" and .padding_bytes == 1 and .excluded_padding == [{offset:2,bytes:1}]
    and .inactive_bytes == 1 and .excluded_inactive == [{offset:25,bytes:1}]' "$verdict"
patch_address TARGET 16
refuses "$new_debug" "$mutant" '.plain_integer_owned_targets | any(.image == "new" and .symbols == ["TARGET"])'
changed_debug=$work/changed-debug.elf
"$objcopy" --update-section .owner="$mutant" "$new_debug" "$changed_debug"
refuses "$changed_debug" "$after" '.verdict == "refused" and (.error|startswith("sidecar allocated section differs"))'
proof=$work/rust-layout.txt
cat > "$proof" <<'EOF'
print-type-size type: `Payload`: 32 bytes, alignment: 4 bytes
print-type-size     field `.value`: 1 bytes
print-type-size     padding: 3 bytes
print-type-size     field `.owned`: 4 bytes
print-type-size     field `.stock`: 4 bytes
print-type-size     field `.callback`: 4 bytes
print-type-size     field `.integer`: 4 bytes
print-type-size     field `.choice`: 8 bytes
print-type-size     field `.end`: 4 bytes
print-type-size type: `Choice`: 8 bytes, alignment: 4 bytes
print-type-size     discriminant: 4 bytes
print-type-size     variant `Present`: 4 bytes
print-type-size         field `.0`: 4 bytes
print-type-size     variant `Absent`: 0 bytes
EOF
proof_receipt() {
  "$jq" -n --arg elf "$(sha256sum "$new" | cut -d' ' -f1)" \
    --arg debug "$(sha256sum "$old_debug" | cut -d' ' -f1)" \
    --arg layout "$(sha256sum "$proof" | cut -d' ' -f1)" \
    '{release_elf_sha256:$elf,debug_elf_sha256:$debug,release_layout_sha256:$layout}' > "$proof.json"
}
proof_receipt
invoke "$old_debug" "$after" --new-release-layout "$proof"
"$jq" -e '.verdict == "equal" and .new_layout_binding.method == "identity_bound_release_layout" and .new_layout_binding.verified_types == 2' "$verdict"
awk '/field `\.owned`/ { sub(/owned/, "stock"); print; next } /field `\.stock`/ { sub(/stock/, "owned") } { print }' "$proof" > "$proof.changed"
mv "$proof.changed" "$proof"
proof_receipt
refuses "$old_debug" "$after" '.verdict == "refused" and (.error | contains("DWARF"))' --new-release-layout "$proof"
receipt "$new" "$after" "$(sha256sum "$new" | cut -d' ' -f1)"
refuses "$new_debug" "$after" '.verdict == "refused" and .error == "capture bridge digests differ"'
cells=$work/cells.bin
write_address() {
  local file=$1 at=$2 name=$3 address escaped='' byte
  address=$("$nm" "$new" | awk -v name="$name" '$3 == name {print $1}')
  address=$((16#$address))
  for ((i=0;i<4;i++)); do
    printf -v byte '\\x%02x' "$((address >> (8*i) & 255))"
    escaped+=$byte
  done
  printf '%b' "$escaped" | dd of="$file" bs=1 seek="$at" conv=notrunc status=none
  receipt "$new" "$file"
}
cells_verdict=$work/cells.json
callback_cells() {
  "$compare" callback-cells --elf "$new" --debug "$new_debug" --snapshot "$cells" --symbol CELLS --cells "$1" > "$cells_verdict"
}
printf 'owner_offset\tfield\tstaged_symbols\ttarget_offset\n0x0\tfirst\tinitialize\t0\n0x4\tsecond\tdispatch\t0\n' > "$work/cells.tsv"
head -2 "$work/cells.tsv" > "$work/cells-without-second.tsv"
write_address "$cells" 0 initialize
write_address "$cells" 4 dispatch
callback_cells "$work/cells.tsv"
"$jq" -e '.verdict == "equal" and .cells == 2' "$cells_verdict"
if callback_cells "$work/cells-without-second.tsv"; then
  printf 'unexpected acceptance of an undeclared callback cell\n' >&2
  exit 1
fi
"$jq" -e '.undeclared_cells == [{offset:4,field:"second"}] and .wiring_mismatches == []' "$cells_verdict"
printf '0x8\tthird\tdispatch\t0\n' | cat "$work/cells.tsv" - > "$work/cells-with-third.tsv"
if callback_cells "$work/cells-with-third.tsv"; then
  printf 'unexpected acceptance of a callback cell the layout lacks\n' >&2
  exit 1
fi
"$jq" -e '.absent_cells == [{offset:8,field:"third"}] and .undeclared_cells == [] and .wiring_mismatches == []' "$cells_verdict"
write_address "$cells" 4 initialize
if callback_cells "$work/cells.tsv"; then
  printf 'unexpected acceptance of a miswired callback cell\n' >&2
  exit 1
fi
"$jq" -e '.undeclared_cells == [] and (.wiring_mismatches | map(.field)) == ["second"]' "$cells_verdict"
