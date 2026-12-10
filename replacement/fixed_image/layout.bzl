"""Fixed-image layout variants.

`layout.json` is the one bank layout. A named variant lowers `imageBase` by its shift, so its
image and BSS start lower and the general heap's ceiling with them; every other constant is
`layout.json`'s. Targets built through `layout_files(layout = NAME)` see the variant's
constants everywhere the layout is read: the Rust `xm1_fixed_image_layout` rlib, the
`Replacement.FixedImage.Layout` contract the linker script, stagers and first stage use.
"""

# The body-B candidate C1: its trace block (XM1_TRACE 0x6f00 bytes with the dispatch census, the
# CPU exception records, the painted-stack marks and the refusal area), hooks and the persistence
# lock (`replacement/persistence_guard`, with two 512-byte guard stacks). At 0xaa00 the lock's
# FIFO-control guard overflowed `-c1-lens-detect` by 0x10 bytes, so 0xae00, the next 1 KiB. The
# architect's bound (no 32 KiB cap): every route outside the Q-menu exclusions keeps its 16 KiB heap
# margin, which holds up to 0x293e0 (the highest such peak, 0xa9d000, is `oracle-push-classifier`,
# `oracle-push-same-parent` and body-b `shooting-menu-ok-iso`; at 0xae00 the same 12 Q-menu routes
# and no other fail `stock-heap-demand.json`'s peaks). Every staged C1 variant links under this one
# shift; `-c1-stubs` (the counting stubs) does not fit and is out of the staged set. Re-measure when
# the C1 hooks change.
LAYOUT_SHIFTS = {
    "c1": 0xae00,
}

def _layout_setting_impl(_ctx):
    return []

layout_setting = rule(
    implementation = _layout_setting_impl,
    build_setting = config.string(flag = False),
)

_LAYOUT = "//replacement/fixed_image:layout_variant"

def _layout_transition_impl(_settings, attr):
    return {_LAYOUT: attr.layout}

_layout_transition = transition(
    implementation = _layout_transition_impl,
    inputs = [],
    outputs = [_LAYOUT],
)

def _layout_files_impl(ctx):
    return [DefaultInfo(files = depset(transitive = [target[DefaultInfo].files for target in ctx.attr.srcs]))]

layout_files = rule(
    implementation = _layout_files_impl,
    doc = "The files of `srcs` built with the fixed-image layout variant `layout`.",
    attrs = {
        "layout": attr.string(mandatory = True, values = LAYOUT_SHIFTS.keys()),
        "srcs": attr.label_list(cfg = _layout_transition, allow_files = True),
        "_allowlist_function_transition": attr.label(default = "@bazel_tools//tools/allowlists/function_transition_allowlist"),
    },
)

def layout_compatible(layout):
    """`target_compatible_with` for a target that links only under `layout`."""
    return select({
        "//replacement/fixed_image:layout-" + layout: [],
        "//conditions:default": ["@platforms//:incompatible"],
    })
