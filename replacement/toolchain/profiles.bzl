"""Code-generation profiles of the separate Root image (`//replacement/saclac/root_image`).

`rust_profile` names one; its flags reach every rustc command of `rust.bzl` through the make variables
`XM1_RUST_PROFILE_ENV`, `XM1_RUST_PROFILE`, `XM1_RUST_PROFILE_ROOT` for Root's own crates and `XM1_RUST_PROFILE_BANK` for
static libraries. The default profile's are empty, so its commands are the ones without a profile. Later codegen options
override earlier ones.
"""

def root_crate(crate_name):
    """Root's own crates: `replacement/saclac`, `saclac_interface`, `shot_sequence` and `focus_measurement`."""
    return crate_name.startswith("xm1_saclac") or crate_name in ["xm1_shot_sequence", "xm1_focus_measurement_round"]

def _profile(rlib = [], root = [], bank = [], link = [], nightly = False):
    return struct(rlib = rlib, root = root, bank = bank, link = link, nightly = nightly)

def _join(profiles):
    return _profile(
        rlib = [flag for profile in profiles for flag in profile.rlib],
        root = [flag for profile in profiles for flag in profile.root],
        bank = [flag for profile in profiles for flag in profile.bank],
        link = [flag for profile in profiles for flag in profile.link],
        nightly = any([profile.nightly for profile in profiles]),
    )

def _inline(threshold):
    return _profile(rlib = ["-C", "llvm-args=-inline-threshold=%d" % threshold])

# One change each against the composed bank's profile (`opt-level=z`, fat LTO, `merge-functions=disabled`).
_CHANGES = {
    "s": _profile(rlib = ["-C", "opt-level=s"]),
    "inline-0": _inline(0),
    "inline-10": _inline(10),
    "inline-25": _inline(25),
    "inline-40": _inline(40),
    "inline-100": _inline(100),
    "thin-lto": _profile(bank = ["-C", "lto=thin"]),
    "no-lto": _profile(bank = ["-C", "lto=off"]),
    "merge": _profile(bank = ["-Z", "merge-functions=aliases"]),
    "icf": _profile(link = ["-Wl,--icf=all"]),
    "panic": _profile(rlib = ["--cfg", "xm1_root_panic"]),
    "no-location": _profile(rlib = ["-Z", "location-detail=none"], nightly = True),
    "line-column-location": _profile(rlib = ["-Z", "location-detail=line,column"], nightly = True),
    "line-location": _profile(rlib = ["-Z", "location-detail=line"], nightly = True),
    "no-trace": _profile(rlib = ["--cfg", "xm1_trace_null"]),
    "outline": _profile(bank = ["-C", "llvm-args=-enable-machine-outliner=always"]),
    "outline-4": _profile(bank = ["-C", "llvm-args=-enable-machine-outliner=always", "-C", "llvm-args=-machine-outliner-reruns=3"]),
    # The separate image's form: other units' services at their stock entries, and no merged globals, so
    # `--gc-sections` drops the state of a service this image does not enter.
    "placed": _profile(rlib = ["--cfg", "xm1_root_placed"], bank = ["-C", "llvm-args=-arm-global-merge=false"]),
    "no-debug": _profile(rlib = ["-Z", "fmt-debug=none"], nightly = True),
    # Root's own crates in Thumb-2; the others hold ARM-only assembly. In soft float their operations
    # call the ARM runtime: the lazy float trap retries correctly in ARM state only.
    "thumb": _profile(root = ["-C", "target-feature=+thumb-mode,+soft-float", "--cfg", "xm1_root_thumb"]),
}

_SIZE = ["placed", "merge", "icf", "panic", "line-location", "no-debug", "no-trace"]

# An inlining threshold of 25 is smaller but merges frames: task 43's owned static depth passes its budget
# (`Artifact.hs` `ownedStackBudget`).
_COMBINED = {
    "arm-size": _SIZE,
    "arm-size-outline-4": _SIZE + ["outline-4"],
    "arm-size-inline-10-outline-4": _SIZE + ["inline-10", "outline-4"],
    "arm-size-inline-25-outline-4": _SIZE + ["inline-25", "outline-4"],
    "thumb-size": _SIZE + ["thumb"],
    "thumb-size-no-location": [change for change in _SIZE if change != "line-location"] + ["no-location", "thumb"],
    "thumb-size-line-column": [change for change in _SIZE if change != "line-location"] + ["line-column-location", "thumb"],
    "thumb-size-trace": [change for change in _SIZE if change != "no-trace"] + ["thumb"],
    "thumb-size-outline-4": _SIZE + ["thumb", "outline-4"],
    "thumb-size-inline-10": _SIZE + ["inline-10", "thumb"],
    "thumb-size-inline-10-outline-4": _SIZE + ["inline-10", "thumb", "outline-4"],
    "thumb-size-inline-25-outline-4": _SIZE + ["inline-25", "thumb", "outline-4"],
}

RUST_PROFILES = dict(
    [("", _profile())] +
    _CHANGES.items() +
    [(name, _join([_CHANGES[part] for part in parts])) for name, parts in _COMBINED.items()],
)

RustProfileInfo = provider("The selected code-generation profile.", fields = ["name"])

def _rust_profile_impl(ctx):
    if ctx.build_setting_value not in RUST_PROFILES:
        fail("unknown Rust profile %s" % ctx.build_setting_value)
    return [RustProfileInfo(name = ctx.build_setting_value)]

rust_profile = rule(
    implementation = _rust_profile_impl,
    build_setting = config.string(flag = False),
)

def _flags(flags):
    return "".join([" " + flag for flag in flags])

def _rust_profile_flags_impl(ctx):
    profile = RUST_PROFILES[ctx.attr.profile[RustProfileInfo].name]
    return [platform_common.TemplateVariableInfo({
        "XM1_RUST_PROFILE_ENV": "export RUSTC_BOOTSTRAP=1; " if profile.nightly else "",
        "XM1_RUST_PROFILE": _flags(profile.rlib),
        "XM1_RUST_PROFILE_ROOT": _flags(profile.root),
        "XM1_RUST_PROFILE_BANK": _flags(profile.bank),
    })]

rust_profile_flags = rule(
    implementation = _rust_profile_flags_impl,
    attrs = {"profile": attr.label(mandatory = True, providers = [RustProfileInfo])},
)

_PROFILE = "//replacement/toolchain:rust_profile"
_FIXED_BODY_CODEGEN = "//replacement/toolchain:fixed_body_codegen"

def _profiled_transition_impl(_settings, attr):
    return {_FIXED_BODY_CODEGEN: True, _PROFILE: attr.profile}

_profiled_transition = transition(
    implementation = _profiled_transition_impl,
    inputs = [],
    outputs = [_FIXED_BODY_CODEGEN, _PROFILE],
)

def _profiled_archive_impl(ctx):
    return [DefaultInfo(files = ctx.attr.archive[0][DefaultInfo].files)]

# `fixed_body_archive` (`rust.bzl`) with every crate of the archive built under `profile`.
profiled_archive = rule(
    implementation = _profiled_archive_impl,
    attrs = {
        "archive": attr.label(mandatory = True, cfg = _profiled_transition),
        "profile": attr.string(values = RUST_PROFILES.keys()),
        "_allowlist_function_transition": attr.label(default = "@bazel_tools//tools/allowlists/function_transition_allowlist"),
    },
)
