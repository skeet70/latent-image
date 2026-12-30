# Totals by state and by subsystem, as Markdown. awk -f tables.awk profiles.tsv owner-map.tsv
# A profile's share is of every instruction it counted, including those outside the listed functions.
function commas(n,    s) { s = sprintf("%d", n); while (s ~ /[0-9][0-9][0-9][0-9]/) sub(/[0-9][0-9][0-9]($|,)/, ",&", s); return s }
function shares(key,    p, s) { for (p = 1; p <= profiles; p++) s = s sprintf(" %.1f %% |", 100 * ran[key, p] / total[p]); return s }
function heading(first, columns,    p, s, rule) {
    s = "| " first " | " columns " |"
    for (p = 1; p <= profiles; p++) s = s " " profile[p] " |"
    rule = s; gsub(/[^|]+/, " ---: ", rule); sub(/ ---: /, " --- ", rule)
    print s "\n" rule
}
BEGIN { FS = "\t"; states = split("owned, frozen|owned, staged|retired|planned|source, no image plan|no plan", state, "|") }
NR == FNR { profile[++profiles] = $1; total[profiles] = $2; next }
FNR == 1 { next }
{
    all += $2; count[$4]++; bytes[$4] += $2; size[$3] += $2; at[$3, $4] += $2
    for (p = 1; p <= profiles; p++) { ran[$4, p] += $(11 + p); ran[$3, p] += $(11 + p); inside[p] += $(11 + p) }
    if ($4 == "source, no image plan") kind[$3, $5 ~ /^linked/ || $5 == "host only" ? "body" : $5 ~ /pinned/ ? "pin" : "file"] += $2
}
END {
    heading("State", "Functions | Bytes | Share of bytes")
    for (i = 1; i <= states; i++) printf "| %s | %s | %s | %.1f %% |%s\n", state[i], commas(count[state[i]]), commas(bytes[state[i]]), 100 * bytes[state[i]] / all, shares(state[i])
    for (p = 1; p <= profiles; p++) ran["outside", p] = total[p] - inside[p]
    printf "| in no listed function | | | |%s\n\n", shares("outside")
    heading("Subsystem", "Bytes | Owned | Retired | Planned | Source: named body | Source: bytes pinned | Source: by file | No plan")
    while (1) {
        next_ = ""
        for (g in size) if (!(g in done) && (next_ == "" || size[g] > size[next_])) next_ = g
        if (next_ == "") break
        g = next_; done[g] = 1
        printf "| %s | %s | %s | %s | %s | %s | %s | %s | %s |%s\n", g, commas(size[g]), commas(at[g, "owned, frozen"] + at[g, "owned, staged"]), commas(at[g, "retired"]), commas(at[g, "planned"]), commas(kind[g, "body"]), commas(kind[g, "pin"]), commas(kind[g, "file"]), commas(at[g, "no plan"]), shares(g)
    }
}
