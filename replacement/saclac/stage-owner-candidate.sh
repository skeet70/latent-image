#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 ]]; then
  printf 'usage: bash stage-owner-candidate.sh STAGE_DRIVER EXPECTED_COMMIT\n' >&2
  exit 2
fi
if [[ $(git rev-parse HEAD) != "$2" || -n $(git status --porcelain) ]]; then
  printf 'OWNER staging requires the requested clean source commit\n' >&2
  exit 1
fi
R=${XM1_RUN_RESULT:?run under run-output exec} W=${XM1_RUN_WORK:?run under run-output exec}
printf '%s\n' "$2" > "$R/source-commit.txt"
host-build build //host/firmware:build-first-stage //host/firmware:rebuild-update //lz:lz-encode //lz:fflzd \
  //replacement/first_stage:first-stage-fixed-image //replacement/saclac:stage-saclac \
  //replacement/saclac:saclac-image-sections \
  //replacement/rtos_platform:stage-platform //replacement/rtos_platform:platform-a //replacement/rtos_platform:platform-b \
  //replacement/rtos_platform:placement-a.json //replacement/rtos_platform:placement-b.json \
  //replacement/fixed_image:stage-fixed-image //replacement/display_scanout:artifact \
  //replacement/file_service:file-service-stage //emulation:emulator-slot > "$R/stage-build.log" 2>&1
STAGE_KEEP=0 bash "$1" ""
run=${R%/result}
name=${run##*/}
mv "$W/final-default" "$W/$name"
run-output keep "$W/$name"
