# Adds a native run's fetch counts up per function: awk -f executed-functions.awk FUNCTIONS COUNTS
# FUNCTIONS: tab-separated decimal start, bytes and name, ascending, without overlap. COUNTS: `jq -r '.[]|@tsv' fetch-counts.json`.
# Prints window, start, bytes, name, executed bytes, instructions and cores, tab-separated. Executed Thumb code counts two bytes an
# instruction. Addresses outside every function are summed under the name `-`.
BEGIN { FS = OFS = "\t" }
NR == FNR { start[++count] = $1; size[count] = $2; name[count] = $3; next }
{
  low = 1; high = count
  while (low < high) { middle = int((low + high + 1) / 2); if (start[middle] <= $3) low = middle; else high = middle - 1 }
  at = $3 >= start[low] && $3 < start[low] + size[low] ? low : 0
  key = $1 SUBSEP at
  if (!((key, $3) in seen)) { seen[key, $3]; addresses[key]++ }
  if ($3 % 4) thumb[key] = 1
  instructions[key] += $4
  if (index(cores[key], $2) == 0) cores[key] = cores[key] $2
}
END {
  for (key in addresses) {
    split(key, part, SUBSEP); at = part[2]; bytes = addresses[key] * (thumb[key] ? 2 : 4)
    if (at && bytes > size[at]) bytes = size[at]
    printf "%d\t%s\t%d\t%s\t%d\t%d\t%s\n", part[1], at ? sprintf("0x%x", start[at]) : "-", size[at], at ? name[at] : "-", bytes, instructions[key], cores[key]
  }
}
