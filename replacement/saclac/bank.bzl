"""The one fixed bank's linked variants.

Every variant links Root, the flag/mailbox family, the task60 loading owner, the file service and
the display scanout in one image; a non-empty suffix changes one unit. Fields: rustc cfgs of the
bank root, rlib overrides, linker entry, testonly, `-D` names for the bank's assembly sources, and
the suffix of the variant whose Rust archive the link reuses (None: its own).
"""

load("//replacement/file_service:controls.bzl", "FILE_SERVICE_CONTROLS")
load("//replacement/menu_engine:park_controls.bzl", "PARK_CONTROLS")

_DISPATCH = "xm1_saclac_dispatch_entry"
_DRIVER = "xm1_saclac_driver_entry"

def _variant(cfgs = [], deps = {}, entry = _DISPATCH, testonly = False, asm_defines = [], archive = None):
    return struct(cfgs = cfgs, deps = deps, entry = entry, testonly = testonly, asm_defines = asm_defines, archive = archive)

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
        # The unit halt's heap-ceiling park control: the halt inside stock malloc's allocator lock under a ceiling
        # lowered to the C1 candidate's image base.
        ("-park-control-heap-ceiling", _variant(cfgs = ["saclac_park_control_heap_ceiling"])),
        # The FIFO-control mask's forced control (fifo-control.S): every driver_write_output_word_1c call takes the
        # masked path, so each FIFO_CONTROL store at 0x64c5e4 is (FIFO_CONTROL & 0xffff0000) | 0x3311. The default's
        # Rust archive; never ships.
        ("-fifo-forced", _variant(asm_defines = ["XM1_SACLAC_FIFO_FORCED"], archive = "")),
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
