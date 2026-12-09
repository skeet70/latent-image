"""Fixed-image layout variants.

`layout.json` is the one bank layout. A named variant lowers `imageBase` by its shift, so its
image and BSS start lower and the general heap's ceiling with them; every other constant is
`layout.json`'s. Targets built through `layout_files(layout = NAME)` see the variant's
constants everywhere the layout is read: the Rust `xm1_fixed_image_layout` rlib, the
`Replacement.FixedImage.Layout` contract the linker script, stagers and first stage use.
"""

# The body-B candidate C1: its trace block (XM1_TRACE, 0x6140 bytes), hooks, the `-c1-stubs`
# counting stubs and the persistence lock (`replacement/persistence_guard`, with two 512-byte guard
# stacks). Measured on the linked `saclac-image-c1` at 0x7000: 0xb0 bytes left below the image-5
# base; the 143 stubs (20 bytes each) and their counting routine need 0xb6c more, so 0x7c00; the
# lock overflowed that by 0xd90 on `-c1-stubs`, so 0x8c00; its guard stacks overflowed that by
# 0x510, so 0x9400, rounded to 1 KiB. Every C1 variant links under this one shift. Re-measure when
# the C1 hooks change.
LAYOUT_SHIFTS = {
    "c1": 0x9400,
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
