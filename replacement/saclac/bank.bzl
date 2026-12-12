"""The one fixed bank's linked variants.

Every variant links Root, the flag/mailbox family, the task60 loading owner, the file service and
the display scanout in one image; a non-empty suffix changes one unit. Fields: rustc cfgs of the
bank root, rlib overrides by crate, search-only rlib overrides by label, linker entry, testonly,
and the fixed-image layout variant (`replacement/fixed_image/layout.bzl`) the image links under.
"""

load("//replacement/file_service:controls.bzl", "FILE_SERVICE_CONTROLS")
load("//replacement/toolchain:c1.bzl", "C1_CFG", "C1_FLAVOURS", "C1_TRACE", "c1_label")
load("//replacement/menu_engine:park_controls.bzl", "PARK_CONTROLS")

_DISPATCH = "xm1_saclac_dispatch_entry"
_DRIVER = "xm1_saclac_driver_entry"

BANK_ARM_DEPS = {
    "xm1_saclac_root": "//replacement/saclac/root:root",
    "xm1_kernel": "//replacement/kernel:arm",
    "xm1_saclac_interface": "//replacement/saclac_interface:saclac-interface",
    "xm1_rtos_own_first_component": "//replacement/rtos_own_first:own-first-a-component",
    "xm1_rtos_global_lock_component": "//replacement/rtos_global_lock:global-lock-component",
    "xm1_fixed_image_layout": "//replacement/fixed_image:layout",
    "xm1_image5_decoder": "//replacement/image5_load:decoder-arm",
    "xm1_rtos_objects_bank_a": "//replacement/rtos_objects:objects-bank-a",
    "xm1_rtos_objects_bank_b": "//replacement/rtos_objects:objects-bank-b",
    "xm1_file_service": "//replacement/file_service:arm",
    "xm1_display_scanout": "//replacement/display_scanout:fixed-bank-owned",
    "xm1_executable_loading": "//replacement/executable_loading:arm-root",
    "xm1_loading_policy": "//replacement/executable_loading:policy-fujimod-root",
    "menu_engine": "//replacement/menu_engine:arm",
    "menu_engine_adapter": "//replacement/menu_engine:adapter-fixed-bank",
    "menu_widgets": "//replacement/menu_widgets:arm",
    "modal_runtime": "//replacement/modal_runtime:arm-modal75-fixed-bank",
    "render_adapter": "//replacement/render_adapter:arm-frame-fixed-bank",
    "render_commands": "//replacement/render_commands:runtime-arm",
    "libm": "//replacement/render_commands:libm-arm",
    "owned_menu": "//replacement/owned_menu:arm",
    "xm1_property_service": "//replacement/property_service:property-service-fixed-bank",
}

BANK_ARM_SEARCH_DEPS = [
    "//replacement/calibration_core:libxm1_calibration_core",
    "//replacement/power_lifecycle:arm-core-fixed-bank",
    "//replacement/vendor_protocol:core-arm-fixed-bank",
    "//replacement/saclac/root/search_bindings:bindings",
    "//replacement/shot_sequence:shot-sequence",
    "//replacement/saclac/focus_search:focus-search",
    "//replacement/display_scanout:libdisplay_scanout_panel",
    "//replacement/calibration_liveview:libcalibration_liveview",
    "//replacement/focus_measurement/round:round",
    "//replacement/saclac/calc:calc",
    "//replacement/saclac/config:config",
    "//replacement/saclac/controllers:controllers",
    "//replacement/saclac/imaging:imaging",
    "//replacement/saclac/lens_drive:lens-drive",
    "//replacement/saclac/peers:peers",
    "//replacement/saclac/profile_geometry:profile_geometry",
    "//replacement/saclac/profile_records:profile_records",
    "//replacement/saclac/shared:shared",
    "//replacement/settings_storage:record-store-guest-rlib-fixed-bank",
    "//replacement/settings_storage:property-core",
    "//replacement/settings_storage:area3-validator-arm-rlib",
    "//replacement/power_lifecycle:services-arm-fixed-bank",
    "//replacement/callback_core:arm",
    "//replacement/vendor_protocol:settings-core-arm-fixed-bank",
    "//replacement/vendor_protocol:arm/libxm1_wireless_crypto.rlib",
    "//replacement/lens_transport:libxm1_lens_transport",
    "//replacement/rtos_own_first:libxm1_rtos_own_first",
]

def _variant(cfgs = [], deps = {}, search = {}, entry = _DISPATCH, testonly = False, layout = "", wrapped = [], roots = []):
    return struct(cfgs = cfgs, deps = deps, search = search, entry = entry, testonly = testonly, layout = layout, wrapped = wrapped, roots = roots)

# The persistence lock's refusers (`replacement/persistence_guard`), linked as roots: nothing in the
# bank calls them; the stager publishes each over its stock entry (`Artifact.hs` `issuerGuards`,
# `lockGuards`).
C1_GUARD_ISSUERS = [
    "xm1_c1_guard_write_pages",
    "xm1_c1_guard_write_pages_dma",
    "xm1_c1_guard_write_transfer",
    "xm1_c1_guard_erase_block",
    "xm1_c1_guard_erase_repeated",
]

C1_GUARD_LOCK = [
    "xm1_c1_guard_write_physical_blocks",
    "xm1_c1_guard_erase_physical_blocks",
    "xm1_c1_guard_write_mapped_blocks",
    "xm1_c1_guard_erase_mapped_blocks",
    "xm1_c1_guard_write_mapped_blocks_default",
    "xm1_c1_guard_write_mapped_bytes",
    "xm1_c1_guard_raw_erase",
    "xm1_c1_guard_raw_write",
    "xm1_c1_guard_trailer_erase",
    "xm1_c1_guard_firmware_write",
    "xm1_c1_guard_configuration_flush_all",
    "xm1_c1_guard_configuration_flush",
    "xm1_c1_guard_backup_write",
    "xm1_c1_guard_flash_start_output",
    "xm1_c1_guard_fifo_control",
    "xm1_c1_guard_lens_link_open",
]

# The linker-script stock functions whose direct calls `-c1-stubs` counts (counters 0..142, in this
# order): every absolute symbol the base bank references only through branch relocations (bl/b;
# X-M1 1.50 base link, `--emit-relocs`), so each is a function, except the scheduler and timer
# internals of the owned scheduler (`xm1_rtos_*`, on every task switch), the interrupt-mask and
# critical-section primitives, and the pure arithmetic, copy and fill helpers. No target reads ip
# or the flags on entry before setting them (their first instructions, images 4/5 and loaders).
C1_WRAPPED = [
    "__saclac_runtime_create_task",
    "__saclac_runtime_malloc",
    "file_service_after_written_close",
    "file_service_cache_claim",
    "file_service_cache_release",
    "file_service_catalog_find",
    "file_service_catalog_locate",
    "file_service_catalog_rebuild",
    "file_service_catalog_window",
    "file_service_cluster_path",
    "file_service_current_task",
    "file_service_delete_directory_request",
    "file_service_delete_file_request",
    "file_service_device_for_letter",
    "file_service_device_state",
    "file_service_directory_number",
    "file_service_directory_reserved",
    "file_service_directory_slot",
    "file_service_entry_update",
    "file_service_entry_update_one",
    "file_service_extension_byte4",
    "file_service_extension_byte5",
    "file_service_extension_key",
    "file_service_file_number",
    "file_service_find_first",
    "file_service_find_first_entry",
    "file_service_find_next",
    "file_service_find_next_entry",
    "file_service_flagged_prepare",
    "file_service_flagged_select",
    "file_service_format_timestamp",
    "file_service_fs_close",
    "file_service_fs_close_entry",
    "file_service_fs_close_named",
    "file_service_fs_delete",
    "file_service_fs_open",
    "file_service_fs_read",
    "file_service_fs_release",
    "file_service_fs_seek",
    "file_service_fs_write",
    "file_service_local_open",
    "file_service_local_position",
    "file_service_local_read",
    "file_service_local_record",
    "file_service_local_size",
    "file_service_make_directory",
    "file_service_marked_before",
    "file_service_media_refresh",
    "file_service_media_report",
    "file_service_media_snapshot",
    "file_service_name_rejected",
    "file_service_no_volume_status",
    "file_service_page_cluster",
    "file_service_page_counted",
    "file_service_page_selected",
    "file_service_parse_path",
    "file_service_path_wildcard",
    "file_service_pattern_pass",
    "file_service_query_path",
    "file_service_readonly_request",
    "file_service_receive_request",
    "file_service_register_written",
    "file_service_rescan",
    "file_service_semaphore_signal",
    "file_service_semaphore_wait",
    "file_service_send",
    "file_service_set_level",
    "file_service_sleep",
    "file_service_split_path",
    "file_service_ticks",
    "file_service_volume_attach",
    "file_service_volume_detach",
    "file_service_volume_flag",
    "file_service_volume_format",
    "file_service_volume_geometry",
    "file_service_volume_other",
    "file_service_volume_reattach",
    "file_service_volume_record",
    "file_service_volume_reformat",
    "file_service_volume_release",
    "file_service_volume_switch",
    "file_service_volume_units",
    "file_service_wake",
    "rb_call_draw_root_prepare",
    "rb_call_modal_query",
    "rb_call_redraw",
    "rb_call_stage_open",
    "rb_call_transition",
    "rb_lifecycle_class",
    "rb_lifecycle_current",
    "rb_lifecycle_mode_d0",
    "rb_lifecycle_node",
    "rb_lifecycle_token",
    "rb_render_stock_6c7318",
    "rb_render_stock_6d7f30",
    "scanout_irq_configure",
    "scanout_irq_release",
    "xm1_backup_diagnostic726c74",
    "xm1_backup_report633594",
    "xm1_backup_write6a59b8",
    "xm1_bank_current_selection",
    "xm1_decoder_clock_give",
    "xm1_decoder_clock_take",
    "xm1_decoder_current_task",
    "xm1_decoder_give",
    "xm1_decoder_irq_attach",
    "xm1_decoder_irq_detach",
    "xm1_decoder_marker",
    "xm1_decoder_route",
    "xm1_decoder_take",
    "xm1_kernel_console9",
    "xm1_loading_action1",
    "xm1_loading_action2",
    "xm1_loading_auxiliary",
    "xm1_loading_cache",
    "xm1_loading_create_channel",
    "xm1_loading_create_task",
    "xm1_loading_current_task",
    "xm1_loading_delay",
    "xm1_loading_extents",
    "xm1_loading_fill_request",
    "xm1_loading_give",
    "xm1_loading_initialize_storage",
    "xm1_loading_mode",
    "xm1_loading_plain_progress",
    "xm1_loading_receive_message",
    "xm1_loading_region",
    "xm1_loading_register_completion",
    "xm1_loading_section3",
    "xm1_loading_segment",
    "xm1_loading_selected",
    "xm1_loading_send_message",
    "xm1_loading_signal_reserved",
    "xm1_loading_take",
    "xm1_loading_wait_reserved",
    "xm1_lower_read_clean_invalidate",
    "xm1_stock_61d59c",
    "xm1_stock_61d5f0",
    "xm1_stock_61d618",
    "xm1_stock_61d65c",
    "xm1_stock_61d8a4",
    "xm1_stock_61df44",
    "xm1_stock_635944",
]

# Body-B candidate C1: every changed crate and its dependents cfg-compiled with `xm1_c1` (lens-absent
# admission, the refusing record medium, telemetry), linked under the lowered `c1` layout with the
# persistence lock (its issuer layer alone when `issuers_only`). A flavour (`toolchain/c1.bzl`) swaps the twins it lists; `wrapped`
# stock functions get counting stubs.
def _c1(cfgs = [], flavour = "-c1", wrapped = [], issuers_only = False, entry = _DISPATCH, guard_variant = ""):
    deps = [(crate, c1_label(label, None, flavour)) for crate, label in BANK_ARM_DEPS.items() if c1_label(label, None, flavour) != label]
    search = {label: c1_label(label, None, flavour) for label in BANK_ARM_SEARCH_DEPS if c1_label(label, None, flavour) != label}
    guard = "//replacement/persistence_guard:arm" + ("-issuers-only" if issuers_only else guard_variant)
    roots = C1_GUARD_ISSUERS + ([] if issuers_only else C1_GUARD_LOCK)
    return _variant(cfgs = [C1_CFG] + C1_FLAVOURS[flavour].cfgs + cfgs, deps = dict(deps + [("xm1_trace", C1_TRACE), ("xm1_persistence_guard", guard)]), search = search, entry = entry, layout = "c1", wrapped = wrapped, roots = roots)

def c1_wrap_source(symbols):
    """A32 `__wrap_<symbol>` stubs, which `saclac-c1-stubs.ld` binds each wrapped symbol to (its
    stock address becomes `__c1_stock_<symbol>`): each saves r0 and r1, loads its counter index
    and its stock target and branches to `xm1_c1_wrap_count`, which adds one to the running
    core's direct-call counter (core 0 when CP14 c2,c0,0 reads 0x4003) at
    `XM1_C1_WRAP_COUNTERS[core] + 4 * index` through the bit-30 alias (the arrays the bank root
    derives from the trace crate's layout), restores r0 and r1 and branches to the target. It clobbers ip and the
    flags and uses 8 bytes of stack; plain load, add and store, no masking. Each stub keeps its
    target in its own section, so an unreferenced stub and its target word are collected."""
    stubs = [
        "\n".join([
            "    .section .text.c1_wrap.%s,\"ax\",%%progbits" % symbol,
            "    .global __wrap_%s" % symbol,
            "    .type __wrap_%s,%%function" % symbol,
            "    .arm",
            "__wrap_%s:" % symbol,
            "    push {r0, r1}",
            "    movw r0, #%d" % index,
            "    ldr r12, 1f",
            "    b xm1_c1_wrap_count",
            "1:  .word __c1_stock_%s" % symbol,
            "    .size __wrap_%s, . - __wrap_%s" % (symbol, symbol),
        ])
        for index, symbol in enumerate(symbols)
    ]
    common = [
        "    .section .text.xm1_c1_wrap_count,\"ax\",%progbits",
        "    .global xm1_c1_wrap_count",
        "    .type xm1_c1_wrap_count,%function",
        "    .arm",
        "xm1_c1_wrap_count:",
        "    mrc p14, 0, r1, c2, c0, 0",
        "    sub r1, r1, #0x4000",
        "    cmp r1, #3",
        "    ldr r1, 2f",
        "    ldreq r1, [r1]",
        "    ldrne r1, [r1, #4]",
        "    add r1, r1, r0, lsl #2",
        "    orr r1, r1, #0x40000000",
        "    ldr r0, [r1]",
        "    add r0, r0, #1",
        "    str r0, [r1]",
        "    pop {r0, r1}",
        "    bx r12",
        "2:  .word XM1_C1_WRAP_COUNTERS",
        "    .size xm1_c1_wrap_count, . - xm1_c1_wrap_count",
    ]
    return "\n".join(stubs + common) + "\n"

BANK_VARIANTS = dict(
    [
        ("", _variant()),
        ("-wrong-r3", _variant(cfgs = ["saclac_wrong_r3"])),
        ("-wrong-driver-store", _variant(cfgs = ["saclac_wrong_driver_store"], entry = _DRIVER)),
        # The defect is the cfg-compiled root rlib's `publish_history` index advance.
        ("-wrong-wake-publication", _variant(
            cfgs = ["saclac_wrong_wake_publication"],
            deps = {"xm1_saclac_root": "//replacement/saclac/root:root-wrong-wake-publication"},
            entry = _DRIVER,
        )),
        ("-wrong-driver-playback", _variant(cfgs = ["saclac_wrong_driver_playback"], entry = _DRIVER)),
        ("-no-object-unlink", _variant(
            deps = {
                "xm1_rtos_objects_bank_a": "//replacement/rtos_objects:objects-bank-a-no-unlink",
                "xm1_rtos_objects_bank_b": "//replacement/rtos_objects:objects-bank-b-no-unlink",
            },
            testonly = True,
        )),
        # The loading owner's retention control: a false quiescence drain and an explicit test timeout.
        ("-retention-control", _variant(
            deps = {"xm1_loading_policy": "//replacement/executable_loading:policy-retention-root"},
            testonly = True,
        )),
        ("-c1", _c1()),
        # C1's telemetry completeness control (brief §5.5): Root acquisition's retained-entry hook
        # (site 0x0103, which the idle and menu routes run) removed, every other hook in place.
        ("-c1-control", _c1(flavour = "-c1-control")),
        # C1 with peers' StockLensDetect lens source (both S1 lens words) in place of the two-word one.
        ("-c1-lens-detect", _c1(flavour = "-c1-lens-detect")),
        # C1 with the counting stubs on direct linker-script stock calls (`C1_WRAPPED`); ships only
        # if its stack check and the emulator equality with base pass.
        ("-c1-stubs", _c1(wrapped = C1_WRAPPED)),
        # The persistence lock's issuer layer alone (`writers.md`, guard list): the power-off route's
        # settings programs refused at the NAND command issuers.
        ("-c1-guard-issuers", _c1(issuers_only = True)),
        # The FIFO-control mask's forced control: every driver_write_output_word_1c call takes the
        # masked path (the local's bit 16 set), so each FIFO_CONTROL store at 0x64c5e4 shows the masked
        # value. Never ships.
        ("-c1-fifo-forced", _c1(guard_variant = "-fifo-forced")),
        # The lens-link guard's forced control: the binding image with Root's first enable posting one
        # 0x7200 to lens communication (stock 0x6bd934(0, 0)), which the guard (site 0x0398) must
        # refuse with lens communication left in state 1. Never ships.
        ("-c1-lens-link-forced", _c1(flavour = "-c1-lens-link-forced")),
        # The Root judge's control for C1, as `-wrong-driver-store` is base's: the driver's
        # store defect on top of -c1. Never ships.
        ("-c1-wrong-driver-store", _c1(cfgs = ["saclac_wrong_driver_store"], entry = _DRIVER)),
        ("-c1-lens-detect-wrong-driver-store", _c1(flavour = "-c1-lens-detect", cfgs = ["saclac_wrong_driver_store"], entry = _DRIVER)),
        # The terminal-event controls (never shipped): Root's task (43) panics, or takes a CPU fault
        # through stock's exception dispatcher and C1's hook with stock's resume gate clear, on its
        # first cyclic wake at or after `c1::TERMINAL_EVENT_TICK`; the scanout commit interrupt
        # panics at its first commit from that tick; a core-1 task panics at its first `Kernel::context`
        # query from that tick.
        ("-c1-panic-task", _c1(cfgs = ["xm1_c1_panic_task"])),
        ("-c1-panic-handler", _c1(flavour = "-c1-panic-handler")),
        ("-c1-panic-core1-task", _c1(flavour = "-c1-panic-core1-task")),
        ("-c1-fault", _c1(cfgs = ["xm1_c1_fault_control"])),
        # The unit halt's park controls on C1 (never shipped), main's `menu-down` and `sleep-panic`: the engine halts on
        # task 1 at the first menu MoveDown, and in -c1-panic-sleep the park's sleep then panics.
        ("-c1-halt-task1", _c1(flavour = "-c1-halt-task1")),
        ("-c1-panic-sleep", _c1(flavour = "-c1-panic-sleep")),
        # The unit halt's heap-ceiling park control: the halt inside stock malloc's allocator lock under a ceiling
        # lowered to the C1 candidate's image base.
        ("-park-control-heap-ceiling", _variant(cfgs = ["saclac_park_control_heap_ceiling"])),
    ] + [
        # The unit halt's park controls over the engine adapter (menu_engine/park_controls.bzl).
        ("-park-control-" + control, _variant(
            deps = dict(
                {
                    "menu_engine_adapter": "//replacement/menu_engine:adapter-fixed-bank-park-control-" + control,
                    "render_adapter": "//replacement/render_adapter:arm-frame-fixed-bank-park-control-" + control,
                },
                **({"xm1_rtos_objects_bank_a": "//replacement/rtos_objects:objects-bank-a-handler-panic"} if control == "handler-panic" else {})
            ),
            testonly = control == "handler-panic",
        ))
        for control in PARK_CONTROLS
    ] + [
        ("-control-" + control.replace("_", "-"), _variant(
            deps = {"xm1_file_service": "//replacement/file_service:arm-control-" + control.replace("_", "-")},
        ))
        for control in FILE_SERVICE_CONTROLS
    ] + [
        ("-" + defect, _variant(deps = {"xm1_display_scanout": "//replacement/display_scanout:fixed-bank-" + defect}))
        for defect in ["register-order", "skipped-drain"]
    ],
)
