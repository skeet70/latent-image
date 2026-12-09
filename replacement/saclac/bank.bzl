"""The one fixed bank's linked variants.

Every variant links Root, the flag/mailbox family, the task60 loading owner, the file service and
the display scanout in one image; a non-empty suffix changes one unit. Fields: rustc cfgs of the
bank root, rlib overrides by crate, search-only rlib overrides by label, linker entry, testonly,
and the fixed-image layout variant (`replacement/fixed_image/layout.bzl`) the image links under.
"""

load("//replacement/file_service:controls.bzl", "FILE_SERVICE_CONTROLS")
load("//replacement/toolchain:c1.bzl", "C1_CFG", "C1_FLAVOURS", "C1_TRACE", "c1_label")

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
    "//replacement/power_lifecycle:arm-core",
    "//replacement/vendor_protocol:core-arm",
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
    "//replacement/settings_storage:record-store-guest-rlib",
    "//replacement/settings_storage:property-core",
    "//replacement/settings_storage:area3-validator-arm-rlib",
    "//replacement/power_lifecycle:services-arm",
    "//replacement/callback_core:arm",
    "//replacement/vendor_protocol:settings-core-arm",
    "//replacement/vendor_protocol:arm/libxm1_wireless_crypto.rlib",
    "//replacement/lens_transport:libxm1_lens_transport",
    "//replacement/rtos_own_first:libxm1_rtos_own_first",
]

def _variant(cfgs = [], deps = {}, search = {}, entry = _DISPATCH, testonly = False, layout = ""):
    return struct(cfgs = cfgs, deps = deps, search = search, entry = entry, testonly = testonly, layout = layout)

# Body-B candidate C1: every changed crate and its dependents cfg-compiled with `xm1_c1` (lens-absent
# admission, the refusing record medium, telemetry), linked under the lowered `c1` layout, with the
# persistence lock `guard`. A flavour (`toolchain/c1.bzl`) swaps the twins it lists.
def _c1(cfgs = [], flavour = "-c1", guard = "//replacement/persistence_guard:arm"):
    deps = [(crate, c1_label(label, None, flavour)) for crate, label in BANK_ARM_DEPS.items() if c1_label(label, None, flavour) != label]
    search = {label: c1_label(label, None, flavour) for label in BANK_ARM_SEARCH_DEPS if c1_label(label, None, flavour) != label}
    return _variant(cfgs = [C1_CFG] + C1_FLAVOURS[flavour].cfgs + cfgs, deps = dict(deps + [("xm1_trace", C1_TRACE), ("xm1_persistence_guard", guard)]), search = search, layout = "c1")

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
        # C1's telemetry completeness control (brief §5.5): the dispatcher's retained-entry hook
        # (`StockPorts::enter`, site 0x0102) removed, every other hook in place.
        ("-c1-control", _c1(cfgs = ["xm1_c1_control_no_enter_word"])),
        # C1 with peers' StockLensDetect lens source (both S1 lens words) in place of the two-word one.
        ("-c1-lens-detect", _c1(flavour = "-c1-lens-detect")),
        # The persistence lock's issuer layer alone (`writers.md`, guard list): the power-off route's
        # settings programs refused at the NAND command issuers.
        ("-c1-guard-issuers", _c1(guard = "//replacement/persistence_guard:arm-issuers-only")),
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
