"""The body-B candidate C1's cfg-compiled rlibs (`--cfg xm1_c1`).

Each label here has a `<label>-c1` twin: the same sources compiled with `--cfg xm1_c1`, the trace
crate as `xm1_trace`, and every dependency in this list replaced by its twin. The list is the
crates whose source changes under the cfg plus every bank crate that depends on one, so no twin
links against a base rlib of a changed crate. `xm1_rust_rlib` makes the twin of a listed target
itself; the hand-written rlib genrules in the list declare theirs through `xm1_rust_rlib_genrule`.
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

def is_c1_rlib(name, package):
    return "//%s:%s" % (package, name) in C1_RLIBS

def c1_label(label, package = None):
    """The `-c1` twin of `label` when it is a C1 rlib, else `label`. `package` resolves `:name` labels."""
    if _absolute(label, package) in C1_RLIBS:
        return (_absolute(label, None) if label.startswith("//") else label) + "-c1"
    return label

def c1_out(out):
    return "c1/" + out
