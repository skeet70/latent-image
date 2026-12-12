"""The body-B candidate C1's cfg-compiled rlibs (`--cfg xm1_c1`).

Each label here has a `<label>-c1` twin: the same sources compiled with `--cfg xm1_c1`, the trace
crate as `xm1_trace`, and every dependency in this list replaced by its twin. The list is the
crates whose source changes under the cfg plus every bank crate that depends on one, so no twin
links against a base rlib of a changed crate. `xm1_rust_rlib` makes the twin of a listed target
itself; the hand-written rlib genrules in the list declare theirs through `xm1_rust_rlib_genrule`.

A flavour adds cfgs to the twins of the crates it lists and of nothing else; every other crate
keeps its `-c1` twin. `-c1-lens-detect` selects peers' `StockLensDetect` lens source
(`C1LensSource`), so peers and Root, its one dependent among the twins, carry the cfg.
`-c1-control` removes Root acquisition's retained-entry hook (site 0x0103); only the bank root
depends on Root. `-c1-panic-handler` (a terminal-event control, never shipped) panics in the
scanout commit interrupt at a set kernel tick; only the bank root depends on the scanout rlib.
`-c1-panic-core1-task` (likewise) panics in a core-1 task's `Kernel::context`; every twin
depends on the kernel, so the flavour covers them all. `-c1-halt-task1` and `-c1-panic-sleep` (likewise)
take main's `menu-down` and `sleep-panic` park controls (`menu_engine/park_controls.bzl`) into the engine
adapter; the render adapter is its one dependent among the twins. `-c1-lens-link-forced` (a
mechanism control, never shipped) is `-c1-lens-detect` with Root's first enable posting one `0x7200`
to lens communication through stock `0x6bd934`; only `saclac/root` carries the call.
"""

C1_CFG = "xm1_c1"

C1_TRACE = "//replacement/trace:arm"

C1_RLIBS = [
    "//replacement/callback_core:arm",
    "//replacement/display_scanout:fixed-bank-owned",
    "//replacement/executable_loading:arm-root",
    "//replacement/executable_loading:policy-fujimod-root",
    "//replacement/file_service:arm",
    "//replacement/focus_measurement/round:round",
    "//replacement/kernel:arm",
    "//replacement/lens_transport:libxm1_lens_transport",
    "//replacement/menu_engine:adapter-fixed-bank",
    "//replacement/menu_engine:arm",
    "//replacement/menu_widgets:arm",
    "//replacement/modal_runtime:arm-modal75-fixed-bank",
    "//replacement/owned_menu:arm",
    "//replacement/power_lifecycle:arm-core",
    "//replacement/power_lifecycle:arm-core-fixed-bank",
    "//replacement/power_lifecycle:services-arm",
    "//replacement/power_lifecycle:services-arm-fixed-bank",
    "//replacement/property_service:property-service-fixed-bank",
    "//replacement/render_adapter:arm-frame-fixed-bank",
    "//replacement/rtos_objects:objects-bank-a",
    "//replacement/rtos_objects:objects-bank-b",
    "//replacement/saclac/calc:calc",
    "//replacement/saclac/config:config",
    "//replacement/saclac/controllers:controllers",
    "//replacement/saclac/focus_search:focus-search",
    "//replacement/saclac/imaging:imaging",
    "//replacement/saclac/lens_drive:lens-drive",
    "//replacement/saclac/peers:peers",
    "//replacement/saclac/profile_geometry:profile_geometry",
    "//replacement/saclac/profile_records:profile_records",
    "//replacement/saclac/root/search_bindings:bindings",
    "//replacement/saclac/root:root",
    "//replacement/saclac/shared:shared",
    "//replacement/settings_storage:property-core",
    "//replacement/settings_storage:record-store-guest-rlib",
    "//replacement/settings_storage:record-store-guest-rlib-fixed-bank",
    "//replacement/shot_sequence:shot-sequence",
    "//replacement/vendor_protocol:core-arm",
    "//replacement/vendor_protocol:core-arm-fixed-bank",
    "//replacement/vendor_protocol:settings-core-arm",
    "//replacement/vendor_protocol:settings-core-arm-fixed-bank",
]

def _absolute(label, package):
    if package != None and label.startswith(":"):
        return "//%s%s" % (package, label)
    if label.startswith("//") and ":" not in label:
        return "%s:%s" % (label, label.split("/")[-1])
    return label

_LENS_DETECT_RLIBS = [
    "//replacement/saclac/peers:peers",
    "//replacement/saclac/root:root",
]

_ADAPTER_RLIBS = [
    "//replacement/menu_engine:adapter-fixed-bank",
    "//replacement/render_adapter:arm-frame-fixed-bank",
]

C1_FLAVOURS = {
    "-c1": struct(cfgs = [], rlibs = C1_RLIBS),
    "-c1-lens-detect": struct(cfgs = ["xm1_c1_lens_detect"], rlibs = _LENS_DETECT_RLIBS),
    "-c1-lens-link-forced": struct(cfgs = ["xm1_c1_lens_detect", "xm1_c1_lens_link_forced"], rlibs = _LENS_DETECT_RLIBS),
    "-c1-control": struct(cfgs = ["xm1_c1_control_no_acquisition_enter"], rlibs = ["//replacement/saclac/root:root"]),
    "-c1-panic-handler": struct(cfgs = ["xm1_c1_panic_handler"], rlibs = ["//replacement/display_scanout:fixed-bank-owned"]),
    "-c1-panic-core1-task": struct(cfgs = ["xm1_c1_panic_core1_task"], rlibs = C1_RLIBS),
    "-c1-halt-task1": struct(cfgs = ["rb_park_control_menu_down"], rlibs = _ADAPTER_RLIBS),
    "-c1-panic-sleep": struct(cfgs = ["rb_park_control_menu_down", "rb_park_control_sleep_panic"], rlibs = _ADAPTER_RLIBS),
}

def c1_flavours(label):
    """The flavour suffixes whose twin `label` has."""
    return [suffix for suffix, flavour in C1_FLAVOURS.items() if label in flavour.rlibs]

def c1_label(label, package = None, flavour = "-c1"):
    """The `flavour` twin of `label` when it has one, else its `-c1` twin when it is a C1 rlib, else
    `label`. `package` resolves `:name` labels."""
    absolute = _absolute(label, package)
    for suffix in [flavour, "-c1"]:
        if absolute in C1_FLAVOURS[suffix].rlibs:
            return (_absolute(label, None) if label.startswith("//") else label) + suffix
    return label

def c1_out(out, flavour = "-c1"):
    return flavour[1:] + "/" + out
