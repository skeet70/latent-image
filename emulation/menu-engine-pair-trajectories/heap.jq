# General-heap facts from an `XM1_HEAP_LOG` directory (fujimod-xm1 heap_log.rs):
# `jq -n '[inputs | .file = input_filename]' DIR/heap-*.jsonl | jq -f heap.jq`. The peak is the highest break word
# logged; a refusal is a return with r0 = -1. Only malloc_extend_top's growing calls log a return, so a positive
# increment that is its machine's last event on its core never returned (an owned heap halt); trims log entries only.
def hex8: . as $n | [range(7; -1; -1) as $k | ($n / pow(16; $k) | floor) % 16] | map("0123456789abcdef"[.:.+1]) | "0x" + join("");
def arena_base: 10951168;
if length == 0 or all(.[]; .event != "start") then error("no heap log") else . end
| ([.[].break_word] | max) as $peak
| [.[] | select(.event == "return")] as $returns
| {
    schema: 1,
    peak_break: ($peak | hex8),
    peak_bytes_from_arena_base: ($peak - arena_base),
    extensions: ($returns | length),
    refused_sbrk: ([$returns[] | select(.result == 4294967295)] | length),
    unreturned: [group_by([.file, .core])[] | select(.[-1].event == "entry" and .[-1].increment > 0 and .[-1].increment < 2147483648)
      | .[-1] | {break: (.break_word | hex8), increment: (.increment | hex8)}]
  }
