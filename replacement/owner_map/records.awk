# Table rows for the two boot records, which x70view does not cover.
# awk -v record=1|2 -v base=0|65536 -f records.awk boot-RECORD.dis
# A function runs to the next entry, so its size can include pool words. Reach follows direct branches from +0x1800.
# Plans: BootRecords/plan.md section 4.2. The split of record 2 between R2 and R3 at +0x2000 is this file's.
function hex(s,    i, v) { v = 0; s = tolower(s); sub(/^0x/, "", s); for (i = 1; i <= length(s); i++) v = v * 16 + index("0123456789abcdef", substr(s, i, 1)) - 1; return v }
function row(at, size, plan, live) {
    printf "%x\t%d\tBoot records\tplanned\t%s\tBootRecords/plan.md\t%d\t%d\t0\trecord%d_%x\t-\n", base + at, size, plan, live, live, record, at
}
$1 ~ /^[0-9a-f]+:$/ {
    at = $1; sub(/:/, "", at); at = hex(at)
    if (at < 6144) next
    kind[at] = $3; goal[at] = $4; last = at
    if ($3 == "push" || $3 == "str" && $4 == "r11," && $5 == "[sp,") entry[at] = 1
    if (($3 == "bl" || $3 == "bleq") && $4 ~ /^0x/) entry[hex($4)] = 1
}
END {
    entry[6144] = 1
    for (at = 6144; at <= last; at += 4) { if (at in entry) { first = at; list[++count] = at } of[at] = first }
    queue[1] = 6144; seen[6144] = 1; tail = 1
    for (next_ = 1; next_ <= tail; next_++)
        for (at = queue[next_]; at <= last && of[at] == queue[next_]; at += 4)
            if (kind[at] ~ /^b/ && goal[at] ~ /^0x/ && (hex(goal[at]) in of) && !(of[hex(goal[at])] in seen)) { seen[of[hex(goal[at])]] = 1; queue[++tail] = of[hex(goal[at])] }
    row(64, 176, "R4", 1)
    for (i = 1; i <= count; i++) {
        at = list[i]
        plan = !(at in seen) ? "R4" : record == 1 ? "R1" : at < 8192 ? "R2" : "R3"
        row(at, (i < count ? list[i + 1] : last + 4) - at, plan, at in seen)
    }
}
