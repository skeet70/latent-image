#!/usr/bin/env bash
# wrong-versions CRATE LIST MEMORY [CHECK=COUNT ...]
#
# LIST is sourced and calls `wrong FILE OLD NEW` for each wrong version: OLD stands once in CRATE/src/FILE. A test, the
# comparison or a limit has to catch each of them, and none may catch the crate as it is.
set -euo pipefail

readonly MEMORY_LIMIT=2G BUILD_SECONDS=300 RUN_SECONDS=120

(($# >= 3)) || { sed -n '2,5s/^# \?//p' "$0" >&2; exit 2; }
files=$(realpath "$0.runfiles")
rustc=$(realpath "$files"/*lab_xm1_rust/bin/rustc)
rlib=$(realpath "$files/_main/replacement/stock_compare/libstock_compare.rlib")
unicorn=$(realpath "$files"/*lab_unicorn/lib/libunicorn.*)
crate=$(realpath "$1") list=$(realpath "$2") memory=$(realpath "$3")
checks=("${@:4}")
name=xm1_$(basename "$crate")
command -v systemd-run >/dev/null || { echo "systemd-run sets the memory limit, and it is missing" >&2; exit 2; }

work=$(mktemp -d "${XM1_RUN_WORK:?start it with run-output exec}/wrong-versions.XXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir "$work/link"
ln -s "$unicorn" "$work/link/libunicorn.so"

# Sets `reason`: empty, or why the command did not succeed.
limited() {
  local seconds=$1 begin=$SECONDS status=0
  shift
  systemd-run --user --scope --quiet --collect -p "MemoryMax=$MEMORY_LIMIT" -p MemorySwapMax=0 -- \
    timeout --kill-after=5 "$seconds" "$@" >"$work/log" 2>&1 || status=$?
  if ((status == 0)); then
    reason=
  elif ((status == 124 || SECONDS - begin >= seconds)); then
    reason="time limit of $seconds s"
  elif ((status == 137)); then
    reason="memory limit of $MEMORY_LIMIT"
  else
    reason=failed
  fi
}

build() {
  limited "$BUILD_SECONDS" "$rustc" --edition=2021 -O -Awarnings "$@"
  [[ -z $reason ]] || { cat "$work/log" >&2; echo "does not compile: $reason" >&2; return 1; }
}

# Sets `caught`.
examine() {
  local source=$work/crate
  build -C debug-assertions=on --test "$source/src/lib.rs" -o "$work/tests"
  build --crate-type=rlib --crate-name="$name" "$source/src/lib.rs" -o "$work/lib$name.rlib"
  build --extern "$name=$work/lib$name.rlib" --extern "stock_compare=$rlib" -L "$work/link" \
    -C "link-arg=-Wl,-rpath,$(dirname "$unicorn")" "$source/compare/main.rs" -o "$work/compare"
  caught=
  limited "$RUN_SECONDS" "$work/tests"
  [[ -z $reason ]] || caught+=" test: $reason."
  limited "$RUN_SECONDS" "$work/compare" "$memory" 7 "${checks[@]}"
  [[ -z $reason ]] || caught+=" comparison: $reason."
}

copy() {
  rm -rf "$work/crate"
  mkdir "$work/crate"
  cp -r "$crate/src" "$crate/compare" "$work/crate"
}

number=0 missed=0
wrong() {
  local file=$1 old=$2 new=$3 text rest
  copy
  text=$(<"$work/crate/src/$file")
  rest=${text//"$old"/}
  ((${#text} - ${#rest} == ${#old})) || { echo "stands not once in $file: $old" >&2; exit 2; }
  printf '%s\n' "${text/"$old"/"$new"}" >"$work/crate/src/$file"
  examine
  number=$((number + 1))
  [[ -n $caught ]] || missed=$((missed + 1))
  printf '%d %s: %s ->%s\n' "$number" "$file" "${old%%$'\n'*}" "${caught:- MISSED}"
}

copy
examine
[[ -z $caught ]] || { cat "$work/log" >&2; echo "the crate as it is:$caught" >&2; exit 1; }
# shellcheck source=/dev/null
source "$list"
echo "$missed of $number missed"
((missed == 0))
