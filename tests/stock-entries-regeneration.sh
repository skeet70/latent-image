#!/usr/bin/env bash
# Regenerates replacement/stock-entries.json from the private stock images and x70view at the decomp commit the
# checked-in file names, and requires the result identical to it. On a host without them it says so and passes.
set -euo pipefail

generator=$1
jq=$2
git=$3
indexer=$PWD/build-support/xm1-decomp-index
ledger=$(readlink -f docs/evidence.jsonl)
checkout=${ledger%/docs/evidence.jsonl}
stock=$checkout/private-data/analysis/x-m1-1.50
common=$("$git" -C "$checkout" rev-parse --path-format=absolute --git-common-dir)
repo=${XM1_DECOMP_REPO:-$(dirname "$(dirname "$common")")/x70view}
commit=$("$jq" -r .provenance.decomp_commit replacement/stock-entries.json)

while read -r image; do
  if [[ ! -f $stock/$image ]]; then
    echo "skipped: the private stock image $stock/$image is absent"
    exit 0
  fi
done < <("$jq" -r '.provenance.images[].path' replacement/stock-entries.json)
if ! "$git" -C "$repo" cat-file -e "$commit^{commit}" 2>/dev/null; then
  echo "skipped: x70view commit $commit is not in $repo"
  exit 0
fi

tree=$TEST_TMPDIR/x70view
mkdir -p "$tree"
paths=(decomp/firmwares/xm1-150)
if [[ -n $("$git" -C "$repo" ls-tree "$commit" decomp/include) ]]; then
  paths+=(decomp/include)
fi
"$git" -C "$repo" archive "$commit" "${paths[@]}" | tar -x -C "$tree"
"$indexer" index "$tree/decomp" > "$TEST_TMPDIR/index.tsv"
"$generator" --catalog "$PWD" --images replacement/shim-images.json --index "$TEST_TMPDIR/index.tsv" --stock "$stock" \
  --decomp-commit "$commit" --output "$TEST_TMPDIR/stock-entries.json" 2> "$TEST_TMPDIR/refused.txt"
diff -u replacement/stock-entries.json "$TEST_TMPDIR/stock-entries.json"
echo "regenerated replacement/stock-entries.json at x70view $commit is identical"
