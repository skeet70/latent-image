#!/usr/bin/env bash
# computer-check.sh TESTS FSCK: by fsck.fat, a cut erase leaves only lost clusters, tables that differ and an unknown free count.
set -euo pipefail
tests=$1 fsck=$2
cards=$(mktemp -d "${TEST_TMPDIR:-$TMPDIR}/cards.XXXXXX")
trap 'rm -rf "$cards"' EXIT
PICTURE_ERASE_CARDS=$cards "$tests" --ignored --exact cards_for_a_computers_check > /dev/null
status=0 count=0
for card in "$cards"/*; do
  report=$("$fsck" -n -v "$card" 2>&1 || true)
  findings=$(awk '
    /^fsck.fat |^Checking we can access|^Boot sector contents|^System ID|^Media byte|bytes per|reserved sector|First FAT|FATs, |bytes per FAT|Root directory|root directory|Data area|data clusters|sectors\/track|hidden sectors|sectors total|^Checking for|^Reclaiming|^Reclaimed|^Leaving filesystem unchanged|files, .*clusters$|^ *$/ { next }
    /^FATs differ|^  Using first FAT\.$|^Checking free cluster summary\.$|^Free cluster summary uninitialized/ { next }
    # The count the card had before the erase.
    /^Free cluster summary wrong \(12345 vs\./ { getline; next }
    { print }' <<< "$report")
  count=$((count + 1))
  if [[ ${card##*/} == crossed-* ]]; then
    [[ $findings == *"share clusters"* ]] && continue
    findings="crossed chains not found"
  fi
  if [[ -n $findings ]]; then
    echo "${card##*/}:"$'\n'"$findings"
    status=1
  fi
done
echo "$count cards"
((count > 20)) || status=1
rm "$cards"/crossed-*
for card in "$cards"/*; do
  "$fsck" -a -w "$card" > /dev/null || true
done
PICTURE_ERASE_CARDS=$cards "$tests" --ignored --exact repaired_cards_are_open_again || status=1
exit $status
