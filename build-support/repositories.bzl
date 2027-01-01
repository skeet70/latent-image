"""Import the locked Nix toolchains and host libraries into Bazel."""

load("@rules_haskell//haskell:nixpkgs.bzl", "haskell_register_ghc_nixpkgs")
load("@rules_nixpkgs_cc//:cc.bzl", "nixpkgs_cc_configure")
load("@rules_nixpkgs_core//:nixpkgs.bzl", "nixpkgs_local_repository", "nixpkgs_package")

_UNICORN_BUILD = """
load("@rules_cc//cc:defs.bzl", "cc_import", "cc_library")
package(default_visibility = ["//visibility:public"])
# Preserve the SONAME or install name in Bazel's runtime symlinks as well as at
# link time.
cc_import(
    name = "shared",
    shared_library = select({
        "@platforms//os:macos": "lib/libunicorn.2.dylib",
        "//conditions:default": "lib/libunicorn.so.2",
    }),
)
cc_library(
    name = "unicorn",
    hdrs = glob(["include/unicorn/*.h"]),
    includes = ["include"],
    deps = [":shared"],
)
"""

# Headers only: the embedding loads libpython from the declared base interpreter at run time.
_RECORDER_PYTHON_BUILD = """
load("@rules_cc//cc:defs.bzl", "cc_library")
package(default_visibility = ["//visibility:public"])
_headers = glob(["include/python*/Python.h"])
_header = _headers[0] if len(_headers) == 1 else fail("Recorder embedding requires exactly one Python.h")
cc_library(
    name = "headers",
    hdrs = ["recorder-python-runtime.h"] + glob(["include/python*/**/*.h"]),
    includes = [".", _header[:-9]],
)
"""

# The camera transport's USB provider with rustc's native-static-libs for each host.
_FUJI_USB_BUILD = """
load("@rules_cc//cc:defs.bzl", "cc_import", "cc_library")
package(default_visibility = ["//visibility:public"])
cc_import(name = "archive", static_library = "lib/libfuji_usb.a")
cc_library(
    name = "fuji-usb",
    linkopts = select({
        "@platforms//os:macos": ["-framework", "IOKit", "-framework", "CoreFoundation", "-liconv"],
        "//conditions:default": ["-lgcc_s", "-lutil", "-lrt", "-lpthread", "-lm", "-ldl"],
    }),
    deps = [":archive"],
)
"""

_LIBM_SOURCE_BUILD = """
package(default_visibility = ["//visibility:public"])
exports_files(["src/lib.rs", "LICENSE.txt"])
filegroup(
    name = "source",
    srcs = glob(["src/**"]) + ["LICENSE.txt"],
)
"""

_TTF_PARSER_SOURCE_BUILD = """
package(default_visibility = ["//visibility:public"])
exports_files(["src/lib.rs", "LICENSE-MIT"])
filegroup(
    name = "source",
    srcs = glob(["src/**"]) + ["LICENSE-MIT"],
)
"""
_FUJIMOD_NIX_DEPS = [
    "//:devenv.lock",
    "//build-support:fujimod-classified-watch.patch",
    "//build-support:fujimod-code-tracker-invalidation.patch",
    "//build-support:fujimod-composite-cpu.patch",
    "//build-support:fujimod-composite-watch.patch",
    "//build-support:fujimod-fetch-attribution.patch",
    "//build-support:fujimod-frame-edge-completion.patch",
    "//build-support:fujimod-irq-first-line.patch",
    "//build-support:fujimod-irq-latched.patch",
    "//build-support:fujimod-lz-masked-completion.patch",
    "//build-support:fujimod-lz-diagnostics.patch",
    "//build-support:fujimod-observation-context.patch",
    "//build-support:fujimod-packed12-scale.patch",
    "//build-support:fujimod-passive-af-retention.patch",
    "//build-support:fujimod-preservation-evidence.patch",
    "//build-support:fujimod-observation-backing-tests.patch",
    "//build-support:fujimod-output-clock.patch",
    "//build-support:fujimod-owned-nand-pages.patch",
    "//build-support:fujimod-rprofile-byte-exclusives.patch",
    "//build-support:fujimod-rprofile-exception-entry.patch",
    "//build-support:fujimod-arm-exit-after-it.patch",
    "//build-support:fujimod-hdmi-television.patch",
    "//build-support:fujimod-sound-duplex.patch",
    "//build-support:fujimod-video-starts.patch",
    "//build-support:fujimod-rprofile-substitution.patch",
    "//build-support:fujimod-run-faults.patch",
    "//build-support:fujimod-output-feedback.patch",
    "//build-support:fujimod-timer-upcount.patch",
    "//build-support:fujimod-translation-admission.patch",
    "//build-support:fujimod-unicorn-context-align.patch",
    "//build-support:fujimod-wifi-unanswered-cmd53.patch",
    "//build-support:fujimod-usb-host.patch",
    "//build-support:fujimod.nix",
    "//build-support:nixpkgs.nix",
]

# Bazel invalidation dependencies for the crate copied by fujimod-replay.nix. A new program is a line here and an
# sh_binary in //emulation.
_FUJIMOD_REPLAY_CRATE = [
    "//build-support:crane.nix",
    "//emulation:fujimod-replay/Cargo.lock",
    "//emulation:fujimod-replay/Cargo.toml",
    "//emulation:fujimod-replay/src/bin/adc_replay.rs",
    "//emulation:fujimod-replay/src/bin/calculation_oracle.rs",
    "//emulation:fujimod-replay/src/bin/clock_replay.rs",
    "//emulation:fujimod-replay/src/bin/image_blocks_replay/development_drivers.rs",
    "//emulation:fujimod-replay/src/bin/image_blocks_replay/input.rs",
    "//emulation:fujimod-replay/src/bin/image_blocks_replay/levels.rs",
    "//emulation:fujimod-replay/src/bin/image_blocks_replay/main.rs",
    "//emulation:fujimod-replay/src/bin/image_blocks_replay/outputs.rs",
    "//emulation:fujimod-replay/src/bin/image_blocks_replay/page_11.rs",
    "//emulation:fujimod-replay/src/bin/image_blocks_replay/parameters.rs",
    "//emulation:fujimod-replay/src/bin/image_blocks_replay/sensor_clocks.rs",
    "//emulation:fujimod-replay/src/bin/image_blocks_replay/sensor_supply.rs",
    "//emulation:fujimod-replay/src/bin/image_blocks_replay/statistics.rs",
    "//emulation:fujimod-replay/src/bin/image_blocks_replay/timer_channels.rs",
    "//emulation:fujimod-replay/src/bin/image_blocks_replay/window_converter.rs",
    "//emulation:fujimod-replay/src/bin/develop_settings_oracle.rs",
    "//emulation:fujimod-replay/src/bin/input_replay.rs",
    "//emulation:fujimod-replay/src/bin/live_view_replay.rs",
    "//emulation:fujimod-replay/src/bin/loader_services_oracle.rs",
    "//emulation:fujimod-replay/src/bin/loader_start_oracle.rs",
    "//emulation:fujimod-replay/src/bin/message_replay.rs",
    "//emulation:fujimod-replay/src/bin/output_replay.rs",
    "//emulation:fujimod-replay/src/bin/panel_replay.rs",
    "//emulation:fujimod-replay/src/bin/picture_machine_replay.rs",
    "//emulation:fujimod-replay/src/bin/picture_watch_replay.rs",
    "//emulation:fujimod-replay/src/bin/pictures_replay.rs",
    "//emulation:fujimod-replay/src/bin/lens_control_replay.rs",
    "//emulation:fujimod-replay/src/bin/lens_data_replay.rs",
    "//emulation:fujimod-replay/src/bin/lens_link_replay.rs",
    "//emulation:fujimod-replay/src/bin/lens_pair_replay.rs",
    "//emulation:fujimod-replay/src/bin/lens_power_replay.rs",
    "//emulation:fujimod-replay/src/bin/lens_requests_replay.rs",
    "//emulation:fujimod-replay/src/bin/lens_watch_replay.rs",
    "//emulation:fujimod-replay/src/bin/serial_replay.rs",
    "//emulation:fujimod-replay/src/bin/silent_devices_replay.rs",
    "//emulation:fujimod-replay/src/bin/startup_oracle.rs",
    "//emulation:fujimod-replay/src/bin/time_oracle.rs",
    "//emulation:fujimod-replay/src/files.rs",
    "//emulation:fujimod-replay/src/lib.rs",
    "//emulation:fujimod-replay/src/linked_unit.rs",
    "//emulation:fujimod-replay/src/replay.rs",
]

# Bazel invalidation dependencies for the crate copied by fujimod-xm1.nix.
_FUJIMOD_XM1_CRATE = [
    "//build-support:crane.nix",
    "//replacement/fixed_image:layout.json",
    "//emulation:fujimod-xm1-host-only.txt",
    "//emulation:fujimod-xm1/Cargo.lock",
    "//emulation:fujimod-xm1/Cargo.toml",
    "//emulation:fujimod-xm1/data/televisions.json",
    "//emulation:fujimod-xm1/data/xm1-150.json",
    "//emulation:fujimod-xm1/src/adapters.rs",
    "//emulation:fujimod-xm1/src/adjustment.rs",
    "//emulation:fujimod-xm1/src/af_memory.rs",
    "//emulation:fujimod-xm1/src/af_ownership.rs",
    "//emulation:fujimod-xm1/src/af_ownership_receipt.rs",
    "//emulation:fujimod-xm1/src/exact_cpu_archive.rs",
    "//emulation:fujimod-xm1/src/face_search.rs",
    "//emulation:fujimod-xm1/src/image_turn.rs",
    "//emulation:fujimod-xm1/src/x_mount.rs",
    "//emulation:fujimod-xm1/src/x_mount/lens.rs",
    "//emulation:fujimod-xm1/src/x_mount/picture.rs",
    "//emulation:fujimod-xm1/src/x_mount/port.rs",
    "//emulation:fujimod-xm1/src/x_mount/profile.rs",
    "//emulation:fujimod-xm1/src/x_mount/tests.rs",
    "//emulation:fujimod-xm1/src/x_mount/wire.rs",
    "//emulation:fujimod-xm1/src/machine_fingerprint.rs",
    "//emulation:fujimod-xm1/src/observation_contract.rs",
    "//emulation:fujimod-xm1/src/application_observation.rs",
    "//emulation:fujimod-xm1/src/application_observation/capture.rs",
    "//emulation:fujimod-xm1/src/application_observation/checks.rs",
    "//emulation:fujimod-xm1/src/application_observation/controls.rs",
    "//emulation:fujimod-xm1/src/application_observation/planes.rs",
    "//emulation:fujimod-xm1/src/application_observation/readiness.rs",
    "//emulation:fujimod-xm1/src/application_observation/scenarios.rs",
    "//emulation:fujimod-xm1/src/attach_boot.rs",
    "//emulation:fujimod-xm1/src/attach_relations.rs",
    "//emulation:fujimod-xm1/src/attach_state.rs",
    "//emulation:fujimod-xm1/src/bridge.rs",
    "//emulation:fujimod-xm1/src/card_changes.rs",
    "//emulation:fujimod-xm1/src/checkpoint.rs",
    "//emulation:fujimod-xm1/src/composed_catalog.rs",
    "//emulation:fujimod-xm1/src/composed_mutations.rs",
    "//emulation:fujimod-xm1/src/composed_receipt.rs",
    "//emulation:fujimod-xm1/src/composed_startup.rs",
    "//emulation:fujimod-xm1/src/ff80.rs",
    "//emulation:fujimod-xm1/src/frame_capture.rs",
    "//emulation:fujimod-xm1/src/guest.rs",
    "//emulation:fujimod-xm1/src/handoff.rs",
    "//emulation:fujimod-xm1/src/heap_abi.rs",
    "//emulation:fujimod-xm1/src/heap_abi_scenario.rs",
    "//emulation:fujimod-xm1/src/heap_accesses.rs",
    "//emulation:fujimod-xm1/src/heap_cutover.rs",
    "//emulation:fujimod-xm1/src/heap_cutover_check.rs",
    "//emulation:fujimod-xm1/src/heap_cutover_contract.rs",
    "//emulation:fujimod-xm1/src/heap_cutover_guard.rs",
    "//emulation:fujimod-xm1/src/heap_log.rs",
    "//emulation:fujimod-xm1/src/heap_observe.rs",
    "//emulation:fujimod-xm1/src/heap_placement.rs",
    "//emulation:fujimod-xm1/src/image_cadence.rs",
    "//emulation:fujimod-xm1/src/image_pipeline.rs",
    "//emulation:fujimod-xm1/src/fixed_image_check.rs",
    "//emulation:fujimod-xm1/src/heap_replay.rs",
    "//emulation:fujimod-xm1/src/heap_replay_check.rs",
    "//emulation:fujimod-xm1/src/heap_replay_contract.rs",
    "//emulation:fujimod-xm1/src/heap_replay_runtime.rs",
    "//emulation:fujimod-xm1/src/heap_replay_state.rs",
    "//emulation:fujimod-xm1/src/heap_state.rs",
    "//emulation:fujimod-xm1/src/kernel_install.rs",
    "//emulation:fujimod-xm1/src/continuation_view.rs",
    "//emulation:fujimod-xm1/src/loader_continuations.rs",
    "//emulation:fujimod-xm1/src/decoder_continuations.rs",
    "//emulation:fujimod-xm1/src/device_stores.rs",
    "//emulation:fujimod-xm1/src/device_stores_main.rs",
    "//emulation:fujimod-xm1/src/pc_profile.rs",
    "//emulation:fujimod-xm1/src/loading_runtime_observer.rs",
    "//emulation:fujimod-xm1/src/loading_runtime_observer/plain_entry.rs",
    "//emulation:fujimod-xm1/src/loader_continuations_check.rs",
    "//emulation:fujimod-xm1/src/loader_orchestration_owned.rs",
    "//emulation:fujimod-xm1/src/loader_reset_check.rs",
    "//emulation:fujimod-xm1/src/loader_shared_check.rs",
    "//emulation:fujimod-xm1/src/loader_shared_controls.rs",
    "//emulation:fujimod-xm1/src/loader_shared_policy.rs",
    "//emulation:fujimod-xm1/src/loader_startup_program.rs",
    "//emulation:fujimod-xm1/src/loader_timer_check.rs",
    "//emulation:fujimod-xm1/src/plain_program.rs",
    "//emulation:fujimod-xm1/src/plain_wire.rs",
    "//emulation:fujimod-xm1/src/plain_runtime.rs",
    "//emulation:fujimod-xm1/src/plain_check.rs",
    "//emulation:fujimod-xm1/src/image5_program.rs",
    "//emulation:fujimod-xm1/src/image5_wire.rs",
    "//emulation:fujimod-xm1/src/image5_runtime.rs",
    "//emulation:fujimod-xm1/src/image5_check.rs",
    "//emulation:fujimod-xm1/src/lib.rs",
    "//emulation:fujimod-xm1/src/loader_code.rs",
    "//emulation:fujimod-xm1/src/machine.rs",
    "//emulation:fujimod-xm1/src/main.rs",
    "//emulation:fujimod-xm1/src/memory_view.rs",
    "//emulation:fujimod-xm1/src/modal_certificate.rs",
    "//emulation:fujimod-xm1/src/modal_guard.rs",
    "//emulation:fujimod-xm1/src/modal_lifetime.rs",
    "//emulation:fujimod-xm1/src/modal_memory.rs",
    "//emulation:fujimod-xm1/src/modal_permit.rs",
    "//emulation:fujimod-xm1/src/modal_shadow.rs",
    "//emulation:fujimod-xm1/src/preservation_control.rs",
    "//emulation:fujimod-xm1/src/modal_task.rs",
    "//emulation:fujimod-xm1/src/modal_trace.rs",
    "//emulation:fujimod-xm1/src/nand_image.rs",
    "//emulation:fujimod-xm1/src/nand_read.rs",
    "//emulation:fujimod-xm1/src/native_case.rs",
    "//emulation:fujimod-xm1/src/native_case_main.rs",
    "//emulation:fujimod-xm1/src/native_sd_application.rs",
    "//emulation:fujimod-xm1/src/own_first_pair.rs",
    "//emulation:fujimod-xm1/src/peer_witness.rs",
    "//emulation:fujimod-xm1/src/peer_witness_critical_pair.rs",
    "//emulation:fujimod-xm1/src/peer_witness_initializer.rs",
    "//emulation:fujimod-xm1/src/peer_witness_interrupt_mask.rs",
    "//emulation:fujimod-xm1/src/peer_witness_loader.rs",
    "//emulation:fujimod-xm1/src/peer_witness_primary_initializer.rs",
    "//emulation:fujimod-xm1/src/peer_witness_primary_owned.rs",
    "//emulation:fujimod-xm1/src/peer_witness_primary_root0.rs",
    "//emulation:fujimod-xm1/src/peer_witness_startup.rs",
    "//emulation:fujimod-xm1/src/peer_witness_vectors.rs",
    "//emulation:fujimod-xm1/src/peer_witness_wait.rs",
    "//emulation:fujimod-xm1/src/pool_allocation.rs",
    "//emulation:fujimod-xm1/src/power_hold.rs",
    "//emulation:fujimod-xm1/src/presentation.rs",
    "//emulation:fujimod-xm1/src/provenance.rs",
    "//emulation:fujimod-xm1/src/provenance_main.rs",
    "//emulation:fujimod-xm1/src/queue_boundary.rs",
    "//emulation:fujimod-xm1/src/r4f.rs",
    "//emulation:fujimod-xm1/src/ram_push.rs",
    "//emulation:fujimod-xm1/src/record_medium.rs",
    "//emulation:fujimod-xm1/src/record_medium_main.rs",
    "//emulation:fujimod-xm1/src/render.rs",
    "//emulation:fujimod-xm1/src/render_provenance.rs",
    "//emulation:fujimod-xm1/src/render_stack.rs",
    "//emulation:fujimod-xm1/src/render_stack_context.rs",
    "//emulation:fujimod-xm1/src/render_stack_mapping.rs",
    "//emulation:fujimod-xm1/src/render_stack_transitions.rs",
    "//emulation:fujimod-xm1/src/run.rs",
    "//emulation:fujimod-xm1/src/reset_observation.rs",
    "//emulation:fujimod-xm1/src/retired.rs",
    "//emulation:fujimod-xm1/src/root_compact.rs",
    "//emulation:fujimod-xm1/src/rtos_census.rs",
    "//emulation:fujimod-xm1/src/saclac_census.rs",
    "//emulation:fujimod-xm1/src/saclac_cycle_route.rs",
    "//emulation:fujimod-xm1/src/saclac_interface.rs",
    "//emulation:fujimod-xm1/src/saclac_retained_stack.rs",
    "//emulation:fujimod-xm1/src/scanout_pair.rs",
    "//emulation:fujimod-xm1/src/scanout_pair_clock.rs",
    "//emulation:fujimod-xm1/src/scanout_pair_clock_tests.rs",
    "//emulation:fujimod-xm1/src/scanout_pair_laws.rs",
    "//emulation:fujimod-xm1/src/scanout_pair_laws_tests.rs",
    "//emulation:fujimod-xm1/src/scanout_pair_media.rs",
    "//emulation:fujimod-xm1/src/scanout_pair_ranges.rs",
    "//emulation:fujimod-xm1/src/scanout_pair_ranges_tests.rs",
    "//emulation:fujimod-xm1/src/scanout_pair_registrations.rs",
    "//emulation:fujimod-xm1/src/scanout_pair_route.rs",
    "//emulation:fujimod-xm1/src/scanout_pair_route_tests.rs",
    "//emulation:fujimod-xm1/src/scheduler_pair.rs",
    "//emulation:fujimod-xm1/src/sd_host.rs",
    "//emulation:fujimod-xm1/src/sd_ram_image.rs",
    "//emulation:fujimod-xm1/src/sd_rom_observe.rs",
    "//emulation:fujimod-xm1/src/second_filter.rs",
    "//emulation:fujimod-xm1/src/stack_observation.rs",
    "//emulation:fujimod-xm1/src/startup_callers.rs",
    "//emulation:fujimod-xm1/src/startup_consumers.rs",
    "//emulation:fujimod-xm1/src/startup_consumers_shared.rs",
    "//emulation:fujimod-xm1/src/startup_dispatch.rs",
    "//emulation:fujimod-xm1/src/startup_dispatch_check.rs",
    "//emulation:fujimod-xm1/src/startup_dispatch_shared.rs",
    "//emulation:fujimod-xm1/src/startup_joined.rs",
    "//emulation:fujimod-xm1/src/startup_sites.rs",
    "//emulation:fujimod-xm1/src/stimulus.rs",
    "//emulation:fujimod-xm1/src/startup_tasks.rs",
    "//emulation:fujimod-xm1/src/idle_tasks.rs",
    "//emulation:fujimod-xm1/src/task_constructors.rs",
    "//emulation:fujimod-xm1/src/terminal_observer.rs",
    "//emulation:fujimod-xm1/src/time_observer.rs",
    "//emulation:fujimod-xm1/src/time_interface.rs",
    "//emulation:fujimod-xm1/src/time_failure.rs",
    "//emulation:fujimod-xm1/src/task_storage.rs",
    "//emulation:fujimod-xm1/src/task_storage_check.rs",
    "//emulation:fujimod-xm1/src/task_submission_control.rs",
    "//emulation:fujimod-xm1/src/task_submission_program.rs",
    "//emulation:fujimod-xm1/src/task_submission_runtime.rs",
    "//emulation:fujimod-xm1/src/toggle.rs",
    "//emulation:fujimod-xm1/src/trace.rs",
    "//emulation:fujimod-xm1/src/trace_calls.rs",
    "//emulation:fujimod-xm1/src/trace_save_lifecycle.rs",
    "//emulation:fujimod-xm1/src/trace_task_context.rs",
    "//emulation:fujimod-xm1/src/ui_conversion.rs",
    "//emulation:fujimod-xm1/src/updater.rs",
    "//emulation:fujimod-xm1/src/witness.rs",
    "//emulation:fujimod-xm1/tests/application_observation.rs",
    "//emulation:fujimod-xm1/tests/checkpoint.rs",
    "//emulation:fujimod-xm1/tests/common/modal_lifetime_fixture.rs",
    "//emulation:fujimod-xm1/tests/composed_startup.rs",
    "//emulation:fujimod-xm1/tests/data/composed-contract-v4.json",
    "//emulation:fujimod-xm1/tests/exclusive_monitor.rs",
    "//emulation:fujimod-xm1/tests/modal_lifetime.rs",
    "//emulation:fujimod-xm1/tests/modal_lifetime_config.rs",
    "//emulation:fujimod-xm1/tests/modal_permit.rs",
    "//emulation:fujimod-xm1/tests/modal_physical_guard.rs",
    "//emulation:fujimod-xm1/tests/af_ownership_receipt.rs",
    "//emulation:fujimod-xm1/tests/exact_cpu_archive.rs",
    "//emulation:fujimod-xm1/tests/machine_fingerprint.rs",
    "//emulation:fujimod-xm1/tests/initialized_reset.rs",
    "//emulation:fujimod-xm1/tests/modal_trace.rs",
    "//emulation:fujimod-xm1/tests/native_case.rs",
    "//emulation:fujimod-xm1/tests/peer_wait_sdk.rs",
    "//emulation:fujimod-xm1/tests/peer_witness.rs",
    "//emulation:fujimod-xm1/tests/r4f_guard.rs",
    "//emulation:fujimod-xm1/tests/sd_ram_image.rs",
    "//emulation:fujimod-xm1/tests/support/composed_nand_fixture.rs",
    "//emulation:fujimod-xm1/tests/trace_throughput.rs",
    "//emulation:fujimod-xm1/tests/trace_throughput_retain.rs",
    "//emulation:fujimod-xm1/tests/trace_task_context.rs",
]

_NIX_BUILD_CAP = ["--max-jobs", "2", "--cores", "2"]
_RUST_NIX_BUILD_CAP = ["--max-jobs", "1", "--cores", "2"]

def _lab_dependencies_impl(_ctx):
    nixpkgs_local_repository(
        name = "lab_nixpkgs",
        nix_file = "//build-support:nixpkgs.nix",
        nix_file_deps = ["//:devenv.lock"],
    )
    nixpkgs_cc_configure(
        name = "lab_cc",
        repository = "@lab_nixpkgs",
        register = False,
    )
    haskell_register_ghc_nixpkgs(
        name = "lab_ghc",
        version = "9.10.3",
        attribute_path = "",
        nix_file = "//build-support:ghc.nix",
        nix_file_deps = ["//build-support:nixpkgs.nix", "//:devenv.lock"],
        repository = "@lab_nixpkgs",
        register = False,
    )
    nixpkgs_package(
        name = "lab_unicorn",
        attribute_path = "unicorn",
        repository = "@lab_nixpkgs",
        build_file_content = _UNICORN_BUILD,
    )
    nixpkgs_package(
        name = "lab_recorder_python",
        nix_file = "//build-support:recorder-python.nix",
        nix_file_deps = ["//build-support:nixpkgs.nix", "//:devenv.lock"],
        repository = "@lab_nixpkgs",
        build_file_content = _RECORDER_PYTHON_BUILD,
    )
    nixpkgs_package(
        name = "lab_fuji_usb",
        nix_file = "//build-support:fuji-usb.nix",
        nix_file_deps = [
            "//:devenv.lock",
            "//build-support:nixpkgs.nix",
            "//transport:usb/Cargo.lock",
            "//transport:usb/Cargo.toml",
            "//transport:usb/src/lib.rs",
            "//transport:usb/src/tests.rs",
            "//transport:usb/src/trace.rs",
        ],
        repository = "@lab_nixpkgs",
        build_file_content = _FUJI_USB_BUILD,
    )
    nixpkgs_package(
        name = "lab_libm_source",
        nix_file = "//build-support:libm-source.nix",
        nix_file_deps = ["//build-support:nixpkgs.nix", "//:devenv.lock"],
        nixopts = _NIX_BUILD_CAP,
        repository = "@lab_nixpkgs",
        build_file_content = _LIBM_SOURCE_BUILD,
    )
    nixpkgs_package(
        name = "lab_ttf_parser_source",
        nix_file = "//build-support:ttf-parser-source.nix",
        nix_file_deps = ["//build-support:nixpkgs.nix", "//:devenv.lock"],
        nixopts = _NIX_BUILD_CAP,
        repository = "@lab_nixpkgs",
        build_file_content = _TTF_PARSER_SOURCE_BUILD,
    )
    nixpkgs_package(
        name = "lab_inter",
        attribute_path = "inter",
        repository = "@lab_nixpkgs",
        build_file_content = 'exports_files(["share/fonts/truetype/Inter.ttc"], visibility = ["//visibility:public"])',
    )
    for name, attribute, binary in [
        ("lab_jsonschema", "check-jsonschema", "check-jsonschema"),
        ("lab_jq", "jq", "jq"),
        ("lab_rustc", "rustc", "rustc"),
        ("lab_exiftool", "exiftool", "exiftool"),
        ("lab_git", "git", "git"),
    ]:
        nixpkgs_package(
            name = name,
            attribute_path = attribute,
            repository = "@lab_nixpkgs",
            build_file_content = 'exports_files(["bin/%s"], visibility = ["//visibility:public"])' % binary,
        )

    # //af-session reads external session recordings on the host.
    nixpkgs_package(
        name = "lab_ffmpeg",
        attribute_path = "ffmpeg",
        repository = "@lab_nixpkgs",
        build_file_content = 'exports_files(["bin/ffmpeg", "bin/ffprobe"], visibility = ["//visibility:public"])',
    )

    # //emulation:card-with-files writes files into a card image's FAT partition.
    nixpkgs_package(
        name = "lab_mtools",
        attribute_path = "mtools",
        repository = "@lab_nixpkgs",
        build_file_content = 'exports_files(["bin/mcopy", "bin/mdir", "bin/mtype"], visibility = ["//visibility:public"])',
    )
    nixpkgs_package(
        name = "lab_dosfstools",
        attribute_path = "dosfstools",
        repository = "@lab_nixpkgs",
        build_file_content = 'exports_files(["bin/fsck.fat", "bin/mkfs.vfat"], visibility = ["//visibility:public"])',
    )
    nixpkgs_package(
        name = "lab_fujimod",
        nix_file = "//build-support:fujimod.nix",
        nix_file_deps = _FUJIMOD_NIX_DEPS,
        nixopts = _RUST_NIX_BUILD_CAP,
        repository = "@lab_nixpkgs",
        build_file_content = 'exports_files(["bin/fujimod-emulator"], visibility = ["//visibility:public"])',
    )
    nixpkgs_package(
        name = "lab_playback_jpeg_stages",
        nix_file = "//build-support:playback-jpeg-stages.nix",
        nix_file_deps = _FUJIMOD_NIX_DEPS + ["//emulation:PlaybackJpegStages.rs"],
        nixopts = _RUST_NIX_BUILD_CAP,
        repository = "@lab_nixpkgs",
        build_file_content = 'exports_files(["bin/playback-jpeg-stages"], visibility = ["//visibility:public"])',
    )
    nixpkgs_package(
        name = "lab_fujimod_xm1",
        nix_file = "//build-support:fujimod-xm1.nix",
        nix_file_deps = _FUJIMOD_NIX_DEPS + _FUJIMOD_XM1_CRATE,
        nixopts = _RUST_NIX_BUILD_CAP,
        repository = "@lab_nixpkgs",
        build_file_content = 'exports_files(["bin/fujimod-xm1", "bin/fujimod-xm1-composed-startup", "bin/fujimod-xm1-device-stores", "bin/fujimod-xm1-heap-observe", "bin/fujimod-xm1-heap-replay", "bin/fujimod-xm1-idle-tasks", "bin/fujimod-xm1-image-cadence", "bin/fujimod-xm1-kernel-install", "bin/fujimod-xm1-loader-continuations", "bin/fujimod-xm1-loading-runtime", "bin/fujimod-xm1-native-case", "bin/fujimod-xm1-own-first-pair", "bin/fujimod-xm1-preservation-control", "bin/fujimod-xm1-provenance", "bin/fujimod-xm1-queue-boundary", "bin/fujimod-xm1-ram-push", "bin/fujimod-xm1-record-medium", "bin/fujimod-xm1-root-compact", "bin/fujimod-xm1-rtos-census", "bin/fujimod-xm1-saclac-census", "bin/fujimod-xm1-scanout-pair", "bin/fujimod-xm1-scheduler-pair", "bin/fujimod-xm1-startup-callers", "bin/fujimod-xm1-startup-consumers", "bin/fujimod-xm1-startup-dispatch", "bin/fujimod-xm1-startup-tasks", "bin/fujimod-xm1-task-constructors", "bin/fujimod-xm1-task-storage", "bin/fujimod-xm1-time-observer", "bin/fujimod-xm1-toggle", "bin/fujimod-xm1-updater", "share/fujimod-xm1/store-path", "share/fujimod-xm1/xm1-150.json"], visibility = ["//visibility:public"])',
    )
    nixpkgs_package(
        name = "lab_fujimod_xm1_tests",
        nix_file = "//build-support:fujimod-xm1.nix",
        attribute_path = "tests",
        nix_file_deps = _FUJIMOD_NIX_DEPS + _FUJIMOD_XM1_CRATE,
        nixopts = _RUST_NIX_BUILD_CAP,
        repository = "@lab_nixpkgs",
        build_file_content = 'filegroup(name = "test-harnesses", srcs = glob(["libexec/fujimod-xm1-tests/*"]), visibility = ["//visibility:public"])\nfilegroup(name = "test-manifest", srcs = ["libexec/fujimod-xm1-tests/manifest"], visibility = ["//visibility:public"])',
    )
    nixpkgs_package(
        name = "lab_fujimod_replay",
        nix_file = "//build-support:fujimod-replay.nix",
        nix_file_deps = _FUJIMOD_NIX_DEPS + _FUJIMOD_REPLAY_CRATE,
        nixopts = _RUST_NIX_BUILD_CAP,
        repository = "@lab_nixpkgs",
        build_file_content = 'exports_files(glob(["bin/*"]), visibility = ["//visibility:public"])',
    )
    nixpkgs_package(
        name = "lab_fujimod_native",
        nix_file = "//build-support:fujimod-xm1.nix",
        nix_file_deps = _FUJIMOD_NIX_DEPS + _FUJIMOD_XM1_CRATE,
        nixopts = _RUST_NIX_BUILD_CAP + ["--arg", "nativeOnly", "true"],
        repository = "@lab_nixpkgs",
        build_file_content = 'exports_files(["bin/fujimod-xm1-native-case", "share/fujimod-xm1/store-path"], visibility = ["//visibility:public"])',
    )
    nixpkgs_package(
        name = "lab_fujimod_native_tests",
        nix_file = "//build-support:fujimod-xm1.nix",
        attribute_path = "tests",
        nix_file_deps = _FUJIMOD_NIX_DEPS + _FUJIMOD_XM1_CRATE,
        nixopts = _RUST_NIX_BUILD_CAP + ["--arg", "nativeOnly", "true"],
        repository = "@lab_nixpkgs",
        build_file_content = 'filegroup(name = "test-harnesses", srcs = glob(["libexec/fujimod-xm1-tests/*"]), visibility = ["//visibility:public"])\nfilegroup(name = "test-manifest", srcs = ["libexec/fujimod-xm1-tests/manifest"], visibility = ["//visibility:public"])',
    )
    nixpkgs_package(
        name = "lab_checkpoint_low_prefix",
        nix_file = "//build-support:checkpoint-low-prefix.nix",
        nix_file_deps = _FUJIMOD_NIX_DEPS + _FUJIMOD_XM1_CRATE + [
            "//build-support:fujimod-xm1.nix",
            "//replacement/develop:tools/checkpoint-low-prefix/Cargo.lock",
            "//replacement/develop:tools/checkpoint-low-prefix/Cargo.toml",
            "//replacement/develop:tools/checkpoint-low-prefix/src/main.rs",
        ],
        nixopts = _RUST_NIX_BUILD_CAP,
        repository = "@lab_nixpkgs",
        build_file_content = 'exports_files(["bin/xm1-checkpoint-low-prefix", "share/xm1-checkpoint-low-prefix/checkpoint-model-id", "share/xm1-checkpoint-low-prefix/sdk-store-path"], visibility = ["//visibility:public"])',
    )

    # The RAM-push relinker's tools; ram-push-toolchain-paths records their
    # store paths.
    for name, attribute, binaries in [
        ("lab_bash", "bash", ["bin/bash"]),
        ("lab_clang", "clang", ["bin/clang"]),
        ("lab_lld", "lld", ["bin/ld.lld"]),
        ("lab_llvm", "llvm", ["bin/llvm-objcopy", "bin/llvm-nm", "bin/llvm-objdump", "bin/llvm-readelf", "bin/llvm-dwarfdump"]),
        ("lab_coreutils", "coreutils", ["bin/sha256sum", "bin/sort"]),
    ]:
        nixpkgs_package(
            name = name,
            attribute_path = attribute,
            repository = "@lab_nixpkgs",
            build_file_content = "exports_files(%r, visibility = [\"//visibility:public\"])" % binaries,
        )

    # //replacement/vendor_protocol packs and unpacks the wireless crypto dependency rlibs.
    nixpkgs_package(
        name = "lab_gnutar",
        attribute_path = "gnutar",
        repository = "@lab_nixpkgs",
        build_file_content = 'exports_files(["bin/tar"], visibility = ["//visibility:public"])',
    )

    # //replacement/toolchain:rust.bzl cross-compiles no_std ARM modules with
    # this pinned rustc, its matching core and compiler_builtins.
    nixpkgs_package(
        name = "lab_xm1_rust",
        nix_file = "//replacement/toolchain:xm1-rust.nix",
        nix_file_deps = ["//build-support:nixpkgs.nix", "//:devenv.lock"],
        repository = "@lab_nixpkgs",
        build_file_content = 'exports_files(["bin/rustc", "share/xm1-rust/build-facts.txt", "share/xm1-rust/target-spec.json"], visibility = ["//visibility:public"])',
    )

    # //host/firmware:ram-push-toolchain-module bakes these store paths into
    # RamPushToolchain.hs.
    nixpkgs_package(
        name = "lab_ram_push_toolchain_paths",
        nix_file = "//build-support:ram-push-toolchain-paths.nix",
        nix_file_deps = ["//build-support:nixpkgs.nix", "//:devenv.lock"],
        repository = "@lab_nixpkgs",
        build_file_content = "exports_files(%r, visibility = [\"//visibility:public\"])" % [
            "share/ram-push-toolchain-paths/bash",
            "share/ram-push-toolchain-paths/clang",
            "share/ram-push-toolchain-paths/ld.lld",
            "share/ram-push-toolchain-paths/llvm-nm",
            "share/ram-push-toolchain-paths/llvm-objcopy",
            "share/ram-push-toolchain-paths/llvm-objdump",
            "share/ram-push-toolchain-paths/sha256sum",
        ],
    )

    # //matching:pilot compiles x70view C with these.
    nixpkgs_package(
        name = "lab_exr2_gcc",
        nix_file = "//build-support:exr2-gcc.nix",
        nix_file_deps = [
            "//build-support:nixpkgs.nix",
            "//build-support:exr2-gcc/gcc-darwin-arm64-generator-abi.patch",
            "//build-support:exr2-gcc/gcc-darwin-arm64-host.patch",
            "//build-support:exr2-gcc/gcc-generator-callbacks.patch",
            "//build-support:exr2-gcc/host-qsort.c",
            "//:devenv.lock",
        ],
        repository = "@lab_nixpkgs",
        build_file_content = 'exports_files(["gcc-4.6.4/bin/arm-linux-gnueabi-gcc", "gcc-4.4.7/bin/arm-linux-gnueabi-gcc", "binutils/bin/arm-linux-gnueabi-ld"], visibility = ["//visibility:public"])',
    )

lab_dependencies = module_extension(implementation = _lab_dependencies_impl)
