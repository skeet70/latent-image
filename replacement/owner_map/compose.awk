# One row per stock function: its state, from the maps of every image and the plans.
# awk -f compose.awk images.tsv subsystems.tsv functions.tsv paths.tsv source.tsv kernel-plan.tsv file-plan.tsv links.tsv
#   map-LABEL.tsv...
# Output: address, size, subsystem, state, image or plan, evidence, reached in the current image, reached in stock,
# words that differ from stock in the current image, name, x70view path. The current image is the last frozen or trunk one.
function base_name(path,    n, part) { n = split(path, part, "/"); return part[n] }
function owned(image, a,    kind) {
    kind = entry[image, a]
    if (kind == "same-bytes") return places[image, unit[image, a]]
    if (kind == "placed") return live[image, a]
    return kind == "branch" || kind == "branch-unknown" || kind == "changed-unknown"
}
function subsystem_of(path,    i) {
    for (i = 1; i <= prefixes; i++) if (index(path, prefix[i]) == 1) return named[i]
    return ""
}
function add(list, seen, a, crate) { if (!((a, crate) in seen)) { seen[a, crate] = 1; list[a] = list[a] (list[a] ? ", " : "") crate } }
function settle(new, what, why) { state = new; detail = what; evidence = why }
BEGIN { FS = OFS = "\t" }
FNR == 1 { file++; image = base_name(FILENAME); sub(/^map-/, "", image); sub(/\.tsv$/, "", image) }
file == 1 { title[$1] = $2; label[$3, ++images[$3]] = $1; if ($3 == "frozen" || $3 == "trunk") current = $1; next }
/^#/ { next }
file == 2 { prefix[++prefixes] = $1; named[prefixes] = $2; next }
file == 3 { n++; a = sprintf("%x", $1); address[n] = a; size[a] = $2; name[a] = $3; section[a] = $4; next }
file == 4 { path[sprintf("%x", $1)] = $2; next }
file == 5 {
    if (base_name($4) == "stock-entries.json") next
    if ($3 == "file") add(whole, seen_file, $1, $2)
    else if ($3 == "pin") add(pinned, seen_pin, $1, $2)
    else add(source, seen_source, $1, $2)
    next
}
file == 6 { kernel[$2] = $3; next }
file == 7 { step[$1] = $2; next }
file == 8 { linked[$1] = $2; next }
{
    entry[image, $1] = $3; unit[image, $1] = $4; changed[image, $1] = $5; live[image, $1] = $6 || $8; before[$1] = $7
    if ($3 == "placed" || $3 == "branch") places[image, $4] = 1
}
END {
    for (i = 1; i <= n; i++) {
        a = address[i]
        p = path[a]; sub("decomp/firmwares/xm1-150/", "", p)
        group = subsystem_of(p)
        if (section[a] == "overlay46") group = "Exif, codecs, save file"
        if (group == "") group = section[a] == section[address[i - 1]] ? last : "Settings and properties"
        last = group

        state = detail = evidence = ""
        for (k = 1; k <= images["frozen"] && state == ""; k++) {
            l = label["frozen", k]
            if (owned(l, a) && owned(current, a)) settle("owned, frozen", title[l], unit[l, a])
        }
        for (k = 1; k <= images["trunk"] && state == ""; k++) {
            l = label["trunk", k]
            if (owned(l, a)) settle("owned, staged", title[l], unit[l, a])
        }
        if (state == "" && a in kernel && kernel[a] != "owned") {
            settle("planned", kernel[a], "kernel-plan.tsv")
            for (k = 1; k <= images["trial"]; k++) { l = label["trial", k]; if (owned(l, a)) settle("owned, staged", title[l], unit[l, a]) }
        }
        if (state == "" && !live[current, a] && (before[a] || changed[current, a])) {
            settle("retired", title[current], entry[current, a] == "stock" ? "no live reference" : "overwritten or filled")
            for (k = images["frozen"]; k >= 1 && !live[label["frozen", k], a]; k--) detail = title[label["frozen", k]]
        }
        for (k = 1; k <= images["trial"] && state == ""; k++) {
            l = label["trial", k]
            if (owned(l, a)) settle("owned, staged", title[l], unit[l, a])
        }
        if (state == "" && a in step) settle("planned", step[a], "file-plan.tsv")
        for (k = 1; k <= images["linked"] && state == ""; k++) {
            l = label["linked", k]
            if (owned(l, a)) settle("source, no image plan", "linked in " title[l], unit[l, a])
        }
        if (state == "" && a in linked) settle("source, no image plan", "linked in place", linked[a])
        if (state == "" && a in source) settle("source, no image plan", "host only", source[a])
        if (state == "" && a in pinned) settle("source, no image plan", "host only, bytes pinned", pinned[a])
        if (state == "" && a in whole) settle("source, no image plan", "host only, by file", whole[a])
        if (state == "") settle("no plan", "-", "-")
        print a, size[a], group, state, detail, evidence, live[current, a] + 0, before[a] + 0, changed[current, a] + 0, name[a], p == "" ? "-" : p
    }
}
