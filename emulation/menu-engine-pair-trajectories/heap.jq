# A render route's general-heap facts (`jq -n --slurpfile session SESSION --slurpfile observations OBSERVATIONS
# -f heap.jq`, OBSERVATIONS one array of the route's e2e-observation documents): the highest heap break (`0x829a08`)
# at a segment end or after a granted extension, and newlib malloc's extensions and refusals (r0 = -1 at
# engine.jq's two `heap-extend*-return` sites).
def le32: [range(6; -1; -2) as $i | .[$i:$i + 2]] | join("") | ascii_downcase
  | explode | reduce .[] as $c (0; . * 16 + (if $c >= 97 then $c - 87 else $c - 48 end));
def hex8: . as $n | [range(7; -1; -1) as $k | ($n / pow(16; $k) | floor) % 16] | map("0123456789abcdef"[.:.+1]) | "0x" + join("");
def arena_base: 10951168;
[$session[0].contexts[]? | select(.site == "heap-extend-return" or .site == "heap-extend-correction-return")] as $returns
| [$returns[] | select(.registers.r0 != "0xffffffff") | .memory[0][0:8] | le32] as $granted
| [$observations[0][] | .reads[]? | select(.label == "heap-break") | .bytes[0:8] | le32] as $segments
| ($granted + $segments) as $breaks
| if ($breaks | length) == 0 then error("no heap break observed") else . end
| ($breaks | max) as $peak
| {
    schema: 1,
    peak_break: ($peak | hex8),
    peak_bytes_from_arena_base: ($peak - arena_base),
    extensions: ($returns | length),
    refused_sbrk: ([$returns[] | select(.registers.r0 == "0xffffffff")] | length)
  }
