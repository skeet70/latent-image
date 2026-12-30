# Lists functions a profile executed although the map finds nothing that reaches them.
# awk -v column=6|7 -f check.awk map.tsv weights.tsv (6: live in the image, 7: live in stock)
BEGIN { FS = "\t" }
NR == FNR { live[$1] = $column || $8; size[$1] = $2; entry[$1] = $3; next }
$1 == "outside" { next }
{ ran++ }
!live[$1] { missed++; print "missed", $1, size[$1], entry[$1], $2 }
END { print ran " executed, " missed + 0 " not reached" }
