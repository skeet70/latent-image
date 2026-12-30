#!/usr/bin/env bash
# source.sh REPLACEMENT_DIR FUNCTIONS_TSV PATHS_TSV > source.tsv
# Output: stock address (hex), crate, kind, evidence. Kinds:
#   extent  a pin that names an owned symbol, a native suite's pin, or a linker script that places code at the function
#   pin     a crate's JSON pins the bytes and names no owned symbol
#   named   a Rust function is defined under the stock address
#   file    a crate's evidence names the function's x70view file
set -euo pipefail
dir=$1
functions=$(realpath "$2")
paths=$(realpath "$3")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$dir"
git ls-files | awk '/\.json$/ && !/_dependencies\.json$/' | while read -r file; do
  jq -r --arg file "$file" '
    paths(type == "object") as $p | getpath($p) as $o
    | ($p | map(tostring) | join(".")) as $at
    | select($at | test("retain|depend|call|shim|external|import|consumer|reader|writer|refus|provider"; "i") | not)
    | ($o.address // $o.entry // $o.stockEntry // $o.stock_entry // empty) as $a
    | select(($o | has("size")) or ($o | has("end")) or ($o | has("sha256")) or ($o | has("raw_sha256")) or ($o | has("ownedSymbol")))
    | ($o | keys | join(",") | test("symbol|rust|owned|export|implementation"; "i")) as $named
    | [($a | tostring), (if $named then "extent" else "pin" end), $file, $at] | @tsv' "$file" 2>/dev/null || true
  jq -r --arg file "$file" '
    select(type == "object" and has("extents") and has("overlay")) | .extents[] | [.[0], .[1], "range", $file] | @tsv' "$file" 2>/dev/null || true
done > "$work/json"
git ls-files | awk '/^(vendor_protocol|power_lifecycle)\/.*\.json$/' | while read -r file; do
  jq -r --arg file "$file" '
    paths(type == "string") as $p | getpath($p) as $path
    | select($path | test("^decomp/firmwares/xm1-150/.*\\.c"))
    | select($p | map(tostring) | join(".") | test("^(sources|source_paths|source_units|source_files|source_roots|pinned_sources|source|source_path|source_unit)\\b"))
    | [($path | sub(":.*"; "")), $file] | @tsv' "$file" 2>/dev/null || true
done > "$work/files"
git ls-files | awk '/\.(hs|rs)$/' | xargs awk '
  { line = $0
    while (match(line, /0x[0-9a-f]+, *[0-9]+, *"[0-9a-f]+"/)) {
      split(substr(line, RSTART, RLENGTH), part, /, */)
      if (length(part[3]) == 66) print part[1] "\textent\t" FILENAME "\t" part[2]
      line = substr(line, RSTART + RLENGTH)
    }
  }' > "$work/suites"
git ls-files | awk '/\.ld$/ && !/native|oracle|control/' | xargs awk '
  { line = $0
    while (match(line, /(ORIGIN|\.) *= *0x[0-9a-f]+/)) {
      split(substr(line, RSTART, RLENGTH), part, /= */)
      print part[2] "\textent\t" FILENAME "\t" "-"
      line = substr(line, RSTART + RLENGTH)
    }
  }' >> "$work/suites"
git ls-files | awk '/\.rs$/ && !/\/stock(\.rs|\/)/' | xargs awk '
  /;[ \t]*$/ { next }
  /fn [a-z0-9_]*[0-9a-f]{5,8}[a-z0-9_]*[ (<]/ || /macro|export_name|no_mangle/ {
    line = $0
    while (match(line, /fn [a-z0-9_]+/)) {
      name = substr(line, RSTART + 3, RLENGTH - 3)
      line = substr(line, RSTART + RLENGTH)
      n = split(name, part, "_")
      for (i = 1; i <= n; i++) if (part[i] ~ /^(00|0x)?[0-9a-f]+$/ && length(part[i]) >= 5 && part[i] ~ /[0-9]/) print part[i] "\tnamed\t" FILENAME "\t" name
    }
  }' > "$work/rust"
awk -F'\t' -v OFS='\t' '
  function hex(s,    i, v) { v = 0; s = tolower(s); sub(/^0x/, "", s); for (i = 1; i <= length(s); i++) v = v * 16 + index("0123456789abcdef", substr(s, i, 1)) - 1; return v }
  FNR == 1 { file++ }
  file == 1 { start[$1] = 1; next }
  file == 2 { defined[$2] = defined[$2] " " $1; next }
  FILENAME ~ /\/files$/ { n = split(defined[$1], each, " "); for (i = 1; i <= n; i++) if (each[i] in start) print sprintf("%x", each[i]), crate($2), "file", $2; next }
  $3 == "range" { lo = hex($1); hi = hex($2); for (a = lo; a < hi; a += 4) if (a in start) print sprintf("%x", a), crate($4), "extent", $4; next }
  { a = $1 ~ /^[0-9]+$/ && length($1) >= 6 && ($2 == "extent" || $2 == "pin") ? $1 + 0 : hex($1)
    if (a in start) print sprintf("%x", a), crate($3), $2, $3 }
  function crate(path,    p) { split(path, p, "/"); return p[1] }' "$functions" "$paths" "$work/json" "$work/rust" "$work/suites" "$work/files" | sort -u
