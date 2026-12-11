#!/usr/bin/env bash
# c1-restage.sh SUFFIX...: for each C1 bank, its task-43 gate and its staging (stage-c1.sh, each
# under run-output exec), then one exchange of the new set inputs/c1SUFFIX.next with
# inputs/c1SUFFIX, so a reader sees either the previous complete set or the new one and a failed
# image leaves its previous set in place. Run from the checkout root; prints each step's status
# and fails if any image did not swap in. -c1-panic-sleep's task-43 gate refuses its recursion by
# construction (stage-c1.sh); its refusal is reported and the control staged regardless.
set -uo pipefail
# run-output's task directory: the branch without agent/, any other / as - (build-support/README.md).
branch=$(git rev-parse --abbrev-ref HEAD); branch=${branch#agent/}
inputs=private-data/scratch/${branch//\//-}/inputs
failed=0
for suffix in "$@"; do
  if ! run-output exec --label "c1-task43-gate$suffix" -- bash replacement/saclac/c1-task43-gate.sh "$suffix" > /dev/null 2>&1; then
    if [[ $suffix == -c1-panic-sleep ]]; then
      echo "$suffix: task-43 gate refused (expected for this control)"
    else
      echo "$suffix: task-43 gate failed; previous set kept"; failed=1; continue
    fi
  fi
  if ! run-output exec --label "c1-stage$suffix" -- bash replacement/saclac/stage-c1.sh "$suffix" > /dev/null 2>&1; then
    echo "$suffix: staging failed; previous set kept"; failed=1; continue
  fi
  if [[ -e $inputs/c1$suffix ]]; then
    mv -T --exchange "$inputs/c1$suffix.next" "$inputs/c1$suffix" && rm -rf "$inputs/c1$suffix.next"
  else
    mv -T "$inputs/c1$suffix.next" "$inputs/c1$suffix"
  fi || { echo "$suffix: swap failed"; failed=1; continue; }
  echo "$suffix: staged $(sha256sum "$inputs/c1$suffix/candidate.DAT" | cut -d' ' -f1)"
done
exit "$failed"
