#!/usr/bin/env bash
# c1-host-tests.sh: the host tests and source-boundary checks of every crate C1 changes, and the
# base bank's link, placement and capacity tests (C1 must leave them as they are). Run from the
# checkout root under run-output exec.
set -euo pipefail
: "${XM1_RUN_RESULT:?run under run-output exec}"
host-build test --lockfile_mode=error --jobs=2 --local_test_jobs=2 --test_output=errors \
  //replacement/trace:host-tests //replacement/trace:tool-tests //replacement/trace:unsafe-boundary-check \
  //replacement/kernel:host-tests //replacement/kernel:unsafe-boundary-check \
  //replacement/saclac/peers:host-tests //replacement/saclac/shared:host-tests //replacement/saclac/config:host-tests \
  //replacement/saclac/imaging:host-tests //replacement/saclac/profile_records:host-tests \
  //replacement/saclac/profile_geometry:host-tests //replacement/saclac/controllers:host-tests \
  //replacement/saclac/root:host-tests //replacement/saclac:host-tests \
  //replacement/menu_engine:menu-engine-tests //replacement/menu_engine:unsafe-boundary-check \
  //replacement/render_adapter:present-host-tests //replacement/render_adapter:unsafe-boundary-check \
  //replacement/fixed_image:tests //replacement/saclac:saclac-placement-tests //replacement/saclac:bank-link-tests \
  //replacement/saclac:general-heap-capacity-tests //replacement/saclac:task43-stack-allowance-tests \
  //replacement/record_store:host-tests //replacement/record_store:host-adapter-tests //replacement/record_store:host-adapter-c1-tests \
  //replacement/settings_storage:settings-storage-tests //replacement/settings_storage:settings-storage-c1-tests \
  //replacement/persistence_check:persistence-check-c1 //replacement/persistence_check:persistence-check-controls \
  //replacement/executable_loading:host-tests //replacement/saclac:c1-contents-tests \
  //replacement/modal_runtime:modal75-tests //replacement/rtos_objects:objects-host-tests //replacement/shim_check:c1-catalog-tests \
  > "$XM1_RUN_RESULT/test.log" 2>&1
