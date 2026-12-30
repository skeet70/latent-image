# Sums an execution profile per function. Both inputs are sorted by address.
# awk -f weigh.awk functions.tsv profile.tsv > weights.tsv
# functions.tsv: decimal address, size. profile.tsv: decimal address, count. Output: hexadecimal address, count; the
# last line has "outside" and the fetches in no function.
BEGIN { FS = "\t" }
NR == FNR { n++; start[n] = $1 + 0; size[n] = $2 + 0; next }
{
    while (i < n && start[i + 1] <= $1 + 0) i++
    if (i && $1 < start[i] + size[i]) sum[i] += $2
    else outside += $2
}
END {
    for (i = 1; i <= n; i++) if (i in sum) printf "%x\t%d\n", start[i], sum[i]
    printf "outside\t%d\n", outside
}
