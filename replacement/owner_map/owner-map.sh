#!/usr/bin/env bash
# owner-map.sh INPUTS OUT: who owns every stock function (README.md).
set -euo pipefail
tools=$(realpath "$(dirname "$0")")
inputs=$(realpath "$1")
mkdir -p "$2"
out=$(realpath "$2")
workspace=${OWNER_MAP_WORKSPACE:-$(dirname "$(git -C "$tools" rev-parse --path-format=absolute --git-common-dir)")}
x70view=${XM1_DECOMP_REPO:-$(dirname "$workspace")/x70view}
commit=55436fc85c0560dd252b0410af6f2427fe198cd3
cd "$workspace"
analysis=private-data/analysis/x-m1-1.50
export LC_ALL=C
mkdir -p "$out/bin" "$out/work"
work=$out/work
for tool in elfmatch ownermap; do rustc -O --edition 2021 -o "$out/bin/$tool" "$tools/$tool.rs"; done

git -C "$x70view" show "$commit:decomp/firmwares/xm1-150/function-ranges.json" |
  jq -r '.functions[] | [.address, .size, .name, .section] | @tsv' | sort -n > "$work/functions.tsv"
index=(private-data/scratch/xm1-decomp/index/"$commit"-*.tsv)
awk -F'\t' '$1 == "def" && !($6 in path) { path[$6] = $8 } END { for (a in path) print a "\t" path[a] }' "${index[-1]}" |
  sort -n > "$work/paths.tsv"
bash "$tools/source.sh" "${OWNER_MAP_SOURCE:-$(dirname "$tools")}" "$work/functions.tsv" "$work/paths.tsv" > "$work/source.tsv"

# A dangling link in a scratch directory makes some `find`s fail.
while read -r directory; do
  [[ -d $directory ]] || { echo "links.txt: no directory $directory" >&2; exit 1; }
  find -L "$directory" -name '*.elf' -type f 2> /dev/null || true
done < "$inputs/links.txt" | sort > "$work/elfs.txt"

stock=(decode/loader-40000.bin:40000 decode/loader-d0000.bin:d0000 lz/id4-0061c400.bin:61c400 lz/id5-00bf1a00.bin:bf1a00
  lz/plain-01100000.bin:1100000)
maps=()
while IFS=$'\t' read -r label _ _ image root; do
  roots=("$tools/roots.txt")
  [[ $root != root ]] || roots+=("$tools/root-callbacks.txt" "$tools/root-unread-tables.txt")
  awk 1 "${roots[@]}" > "$work/roots-$label.txt"
  "$out/bin/elfmatch" "$image" < "$work/elfs.txt" > "$work/units-$label.tsv"
  "$out/bin/ownermap" "$image" "$work/units-$label.tsv" "$work/functions.tsv" "$work/roots-$label.txt" \
    "${stock[@]/#/$analysis/}" > "$work/map-$label.tsv"
  maps+=("$work/map-$label.tsv")
done < "$inputs/images.tsv"
current=$(awk -F'\t' '$3 == "frozen" || $3 == "trunk" { label = $1 } END { print label }' "$inputs/images.tsv")

truncate -s 0 "$work/stock.bin"
for file in "${stock[@]}"; do
  dd if="$analysis/${file%:*}" of="$work/stock.bin" bs=64K oflag=seek_bytes seek=$((0x${file#*:})) conv=notrunc status=none
done
awk '!/control|mutant|oracle|probe|exempt|wrong|native|\/root_image\/|bank-elf/' "$work/elfs.txt" |
  "$out/bin/elfmatch" --placed "$work/stock.bin" > "$work/placed.tsv"
awk -F'\t' -v OFS='\t' '
  function hex(s,    i, v) { v = 0; for (i = 1; i <= length(s); i++) v = v * 16 + index("0123456789abcdef", substr(s, i, 1)) - 1; return v }
  NR == FNR { size[$1] = $2; next }
  { n = split($3, part, "/"); start = hex($1); end = hex($2)
    if (start in size) for (at = start; at < end; at += 4) if (at in size && at + size[at] <= end + 4 && !(at in unit)) unit[at] = part[n] }
  END { for (at in unit) printf "%x\t%s\n", at, unit[at] }' "$work/functions.tsv" "$work/placed.tsv" > "$work/links.tsv"

{ awk -v record=1 -v base=0 -f "$tools/records.awk" "$analysis/decode/boot-40048.dis"
  awk -v record=2 -v base=65536 -f "$tools/records.awk" "$analysis/decode/boot-50048.dis"
  awk -f "$tools/compose.awk" "$inputs/images.tsv" "$tools/subsystems.tsv" "$work/functions.tsv" "$work/paths.tsv" \
    "$work/source.tsv" "$tools/kernel-plan.tsv" "$tools/file-plan.tsv" "$work/links.tsv" "${maps[@]}"; } > "$work/rows.tsv"

header=$'address\tbytes\tsubsystem\tstate\timage or plan\tevidence\treached\treached in stock\twords changed\tname\tx70view path'
cp "$work/rows.tsv" "$work/table.tsv"
: > "$out/profiles.tsv"
while IFS=$'\t' read -r name kind path from to windows; do
  fetches="$work/fetch-${name// /-}.tsv"
  case $kind in
    census) jq -r '.[].addresses[] | [.key, .count] | @tsv' "$path" ;;
    windows)
      tick() { jq -e --arg name "$1" '.checkpoints[] | select(.label == $name) | .clock.tick' "$path/receipt.json"; }
      jq -r '.[] | [.[0], .[2], .[3]] | @tsv' "$path/fetch-counts.json" |
        awk -v first="$(tick "$from")" -v last="$(tick "$to")" '
          NR == FNR { n = split($0, w, ","); for (i = 1; i <= n; i++) { split(w[i], r, ":"); use[i - 1] = r[1] >= first && r[2] <= last } next }
          use[$1] { print $2 "\t" $3 }' "$windows" - ;;
  esac | awk '{ sum[$1] += $2 } END { for (pc in sum) print pc "\t" sum[pc] }' | sort -n > "$fetches"
  awk -f "$tools/weigh.awk" "$work/functions.tsv" "$fetches" > "$work/weights.tsv"
  column=6; [[ $kind != census ]] || column=7
  echo "$name: $(awk -v column=$column -f "$tools/check.awk" "$work/map-$current.tsv" "$work/weights.tsv" | tail -n 1)" >&2
  awk -v name="$name" '{ total += $2 } END { print name "\t" total }' "$fetches" >> "$out/profiles.tsv"
  awk -F'\t' -v OFS='\t' 'NR == FNR { weight[$1] = $2; next } { print $0, weight[$1] + 0 }' "$work/weights.tsv" "$work/table.tsv" > "$work/next.tsv"
  mv "$work/next.tsv" "$work/table.tsv"
  header+=$'\t'$name
done < "$inputs/profiles.tsv"
{ echo "$header"; awk 1 "$work/table.tsv"; } > "$out/owner-map.tsv"
awk -f "$tools/tables.awk" "$out/profiles.tsv" "$out/owner-map.tsv" > "$out/tables.md"
