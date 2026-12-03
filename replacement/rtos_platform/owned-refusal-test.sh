#!/usr/bin/env bash
# owned-refusal-test.sh TOOL CARRIERS ELF ARGUMENT...
# Runs TOOL with each ARGUMENT, replacing CARRIERS, ELF, DUMMY (an empty file) and OUT (an absent
# path), and requires it to refuse with OwnedPrunedReference.
set -euo pipefail
tool=$1
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp -L "$2" "$work/carriers.json"
cp -L "$3" "$work/owned.elf"
shift 3
: > "$work/dummy"
arguments=()
outputs=0
for argument in "$@"; do
  case $argument in
    CARRIERS) arguments+=("$work/carriers.json") ;;
    ELF) arguments+=("$work/owned.elf") ;;
    DUMMY) arguments+=("$work/dummy") ;;
    OUT) outputs=$((outputs + 1)); arguments+=("$work/out-$outputs") ;;
    *) arguments+=("$argument") ;;
  esac
done
if "$tool" "${arguments[@]}" > "$work/log" 2>&1; then
  echo "$tool admitted an owned constant on a pruned entry"
  exit 1
fi
grep -q OwnedPrunedReference "$work/log" || { cat "$work/log"; exit 1; }
