"""Freestanding X-M1 Rust cross-build and link entry points."""

load("@rules_shell//shell:sh_test.bzl", "sh_test")

load(":c1.bzl", "C1_CFG", "C1_FLAVOURS", "C1_RLIBS", "C1_TRACE", "c1_flavours", "c1_label", "c1_out")
load(":profiles.bzl", "root_crate")

_RUSTC = "@lab_xm1_rust//:bin/rustc"
_CLANG = "@lab_clang//:bin/clang"
_LLD = "@lab_lld//:bin/ld.lld"
_OBJCOPY = "@lab_llvm//:bin/llvm-objcopy"
_NM = "@lab_llvm//:bin/llvm-nm"
_OBJDUMP = "@lab_llvm//:bin/llvm-objdump"

_TARGET_FLAGS_HEAD = [
    "--target=armv7r-none-eabi",
    "-C",
    "panic=abort",
    "-C",
    "relocation-model=static",
    "-C",
    "target-cpu=cortex-r4f",
    "-C",
    "codegen-units=1",
]

# The trace crate's own dependency, which every C1 twin links through `C1_TRACE`.
_TRACE_WIRE = "//replacement/trace/wire:arm"
_FIXED_BODY_CODEGEN = "//replacement/toolchain:fixed_body_codegen"
_FIXED_BODY_WITHOUT_JUMP_TABLES = "//replacement/toolchain:fixed_body_without_jump_tables"
_DEBUG_FIXED_BODY_WITHOUT_JUMP_TABLES = "//replacement/toolchain:debug_fixed_body_without_jump_tables"
_LAYOUT_FIXED_BODY_WITHOUT_JUMP_TABLES = "//replacement/toolchain:layout_fixed_body_without_jump_tables"

def _fixed_body_codegen_setting_impl(ctx):
    return []

fixed_body_codegen_setting = rule(
    implementation = _fixed_body_codegen_setting_impl,
    build_setting = config.bool(flag = False),
)

def _fixed_body_codegen_impl(settings, attr):
    return {_FIXED_BODY_CODEGEN: True}

_fixed_body_codegen = transition(
    implementation = _fixed_body_codegen_impl,
    inputs = [],
    outputs = [_FIXED_BODY_CODEGEN],
)

def _fixed_body_archive_impl(ctx):
    return [DefaultInfo(files = ctx.attr.archive[0][DefaultInfo].files)]

# The native CFG and stack admission needs switch edges without jump tables.
fixed_body_archive = rule(
    implementation = _fixed_body_archive_impl,
    attrs = {
        "archive": attr.label(mandatory = True, cfg = _fixed_body_codegen),
        "_allowlist_function_transition": attr.label(default = "@bazel_tools//tools/allowlists/function_transition_allowlist"),
    },
)

def _jump_table_flags(fixed_body):
    return ["-C", "jump-tables=no"] if fixed_body else []

def _strict_align_flags(strict_align):
    return ["-C", "target-feature=" + ("+strict-align" if strict_align else "-strict-align")]

# The selected profile's flags (`profiles.bzl`), empty unless a Root image selects one.
_PROFILE_TOOLCHAINS = ["//replacement/toolchain:rust_profile_flags"]
_PROFILE_ENV = "$(XM1_RUST_PROFILE_ENV)"
_PROFILE = "$(XM1_RUST_PROFILE)"
_PROFILE_ROOT = "$(XM1_RUST_PROFILE_ROOT)"
_PROFILE_BANK = "$(XM1_RUST_PROFILE_BANK)"

_DEBUGINFO_SETTING = "//replacement/toolchain:xm1_rust_debuginfo_2"
_LAYOUT_SETTING = "//replacement/toolchain:xm1_rust_debuginfo_layout"

def _debuginfo_flags(debuginfo):
    return ["-C", "debuginfo=" + debuginfo]

def _rust_cmd(make_cmd, debuginfo_override, layout_receipt = False):
    if debuginfo_override != None:
        return select({
            _FIXED_BODY_WITHOUT_JUMP_TABLES: make_cmd(debuginfo_override, True),
            "//conditions:default": make_cmd(debuginfo_override, False),
        })
    settings = {
        _DEBUG_FIXED_BODY_WITHOUT_JUMP_TABLES: make_cmd("2", True),
        _DEBUGINFO_SETTING: make_cmd("2", False),
        _FIXED_BODY_WITHOUT_JUMP_TABLES: make_cmd("0", True),
        "//conditions:default": make_cmd("0", False),
    }
    if layout_receipt:
        settings.update({
            _LAYOUT_FIXED_BODY_WITHOUT_JUMP_TABLES: make_cmd("layout", True),
            _LAYOUT_SETTING: make_cmd("layout", False),
        })
    return select(settings)

def xm1_rust_rlib_genrule(name, srcs, outs, cmd, tools, debuginfo = False, testonly = False, visibility = None):
    """A hand-written rustc rlib genrule; `debuginfo` wraps `cmd` in `xm1_rust_debuginfo_cmd`.

    A target listed in `c1.bzl`'s `C1_RLIBS` also gets its `<name>-c1` twin: every
    `$(location LABEL)` of a listed rlib names its twin, the outputs move under `c1/`, and the
    command compiles with `--cfg xm1_c1` and the trace crate. A flavour listing the target adds
    its `<name><flavour>` twin the same way, with the flavour's twins and cfgs and its outputs
    under the flavour's directory. `cmd` must end in ` -o $@`.
    Twins are `manual`: they build where a C1 image needs them.
    """
    native.genrule(
        name = name,
        srcs = srcs,
        outs = outs,
        cmd = _profiled(cmd, debuginfo),
        tools = tools,
        toolchains = _PROFILE_TOOLCHAINS,
        testonly = testonly,
        visibility = visibility,
    )
    package = native.package_name()
    flavours = c1_flavours("//%s:%s" % (package, name))
    if not flavours:
        return
    if not cmd.endswith(" -o $@"):
        fail("%s: a C1 rlib command must end in ' -o $@'" % name)
    for flavour in flavours:
        twin = cmd
        for label in srcs:
            if c1_label(label, package, flavour) != label:
                twin = twin.replace("$(location %s)" % label, "$(location %s)" % c1_label(label, package, flavour))
        cfgs = "".join([" --cfg %s" % cfg for cfg in [C1_CFG] + C1_FLAVOURS[flavour].cfgs])
        twin = twin[:-len(" -o $@")] + "%s --extern xm1_trace=$(location %s) -L dependency=$$(dirname $(location %s)) -L dependency=$$(dirname $(location %s)) -o $@" % (cfgs, C1_TRACE, C1_TRACE, _TRACE_WIRE)
        native.genrule(
            name = name + flavour,
            srcs = [c1_label(label, package, flavour) for label in srcs if label != _TRACE_WIRE] + [C1_TRACE, _TRACE_WIRE],
            outs = [c1_out(out, flavour) for out in outs],
            cmd = _profiled(twin, debuginfo),
            tools = tools,
            toolchains = _PROFILE_TOOLCHAINS,
            testonly = testonly,
            tags = ["manual"],
        )

def _crate_profile(crate_name):
    return _PROFILE + (_PROFILE_ROOT if root_crate(crate_name) else "")

def _profiled(cmd, debuginfo):
    cmd = _PROFILE_ENV + cmd + _PROFILE
    return xm1_rust_debuginfo_cmd(cmd) if debuginfo else cmd

def xm1_rust_debuginfo_cmd(cmd):
    """Adds DWARF only when `--define=xm1_rust_debuginfo=2` is set.

    Hand-written rustc genrules use this so their production command line is
    unchanged when the define is unset.
    """
    return select({
        _DEBUGINFO_SETTING: cmd + " -C debuginfo=2",
        "//conditions:default": cmd,
    })

def _qualification_out(out):
    if out.endswith(".rlib"):
        return out[:-5] + "-qualification.rlib"
    return out + "-qualification"

def _qualification_label(label):
    return label + "-qualification"


_C_FLAGS = [
    "--target=armv7r-none-eabi",
    "-march=armv7-r",
    "-marm",
    "-mfloat-abi=soft",
    "-ffreestanding",
    "-nostdlib",
    "-fno-builtin",
    "-fno-stack-protector",
    "-mno-unaligned-access",
    "-Oz",
    "-Wall",
    "-Wextra",
    "-c",
]

_LINK_FLAGS = [
    "--target=armv7r-none-eabi",
    "-march=armv7-r",
    "-marm",
    "-mfloat-abi=soft",
    "-nostdlib",
    "-static",
    "-fuse-ld=lld",
    "-Wl,--no-dynamic-linker",
    "-Wl,--build-id=none",
]

def xm1_rust_staticlib(
        name,
        src,
        crate_name = None,
        edition = "2021",
        opt_level = "z",
        rustc_flags = [],
        data = [],
        rlib_deps = {},
        env = {},
        strict_align = True,
        testonly = False,
        visibility = None,
        rlib_search_deps = [],
        dependency_archives = [],
        debuginfo_override = None,
        tags = [],
        target_compatible_with = None):
    """Compiles one no_std crate root to a staticlib for armv7r-none-eabi.

    `data` stages additional module files at their package paths; `mod` names in
    the crate root resolve against them. `env` sets compile-time variables for
    `include!` and `env!`.
    Search-only rlibs and dependency archives use the same scoped setup as `xm1_rust_rlib`.
    `debuginfo_override` pins the debuginfo level instead of following the
    `--define=xm1_rust_debuginfo=2` selection.
    """
    if crate_name == None:
        crate_name = name.replace("-", "_")

    def make_cmd(debuginfo, fixed_body):
        return _PROFILE_ENV + _rlib_archive_setup(dependency_archives) + " ".join(
            ["%s=%s" % (variable, value) for variable, value in env.items()] + [
                "$(location %s)" % _RUSTC,
                "--crate-name=%s" % crate_name,
                "--edition=%s" % edition,
                "--crate-type=staticlib",
                "-C",
                "opt-level=%s" % opt_level,
            ] + _TARGET_FLAGS_HEAD + _debuginfo_flags(debuginfo) + _jump_table_flags(fixed_body) + _strict_align_flags(strict_align) + rustc_flags + [
                "--extern=%s=$(location %s)" % (crate, label)
                for crate, label in rlib_deps.items()
            ] + [
                "-Ldependency=$$(dirname $(location %s))" % label
                for label in rlib_deps.values()
            ] + _rlib_search_flags(rlib_search_deps, dependency_archives) + [
                "$(location %s)" % src,
                "-o",
                "$@",
            ],
        ) + _crate_profile(crate_name) + _PROFILE_BANK

    native.genrule(
        name = name,
        srcs = [src] + data + rlib_deps.values() + rlib_search_deps + dependency_archives,
        outs = [name + ".a"],
        toolchains = _PROFILE_TOOLCHAINS,
        cmd = _rust_cmd(make_cmd, debuginfo_override),
        message = "Cross-compiling %s for armv7r-none-eabi" % crate_name,
        testonly = testonly,
        tags = tags,
        target_compatible_with = target_compatible_with,
        tools = [_RUSTC] + (["@lab_gnutar//:bin/tar"] if dependency_archives else []),
        visibility = visibility,
    )

def xm1_rust_elf(
        name,
        rust_staticlib,
        rust_components = [],
        c_srcs = [],
        asm_srcs = [],
        asm_defines = [],
        link_script = None,
        link_includes = [],
        entry = None,
        extra_ldflags = [],
        link_map = False,
        testonly = False,
        visibility = None,
        tags = [],
        target_compatible_with = None):
    """Links a Rust staticlib with C/assembly into an ELF, flat image and symbol list.

    The linker script owns the load addresses. `link_includes` are scripts it
    `INCLUDE`s by file name. `asm_defines` are `-D` names for
    the preprocessed assembly sources. The outputs are <name>.elf, <name>.bin,
    <name>.symbols and <name>.disasm in the caller's package.
    `link_map` adds <name>.map from the same link invocation.
    """
    srcs = [rust_staticlib] + rust_components + c_srcs + asm_srcs + link_includes
    if link_script != None:
        srcs.append(link_script)

    commands = ["set -e", "tmp=$$(mktemp -d)", "trap 'rm -rf \"$$tmp\"' EXIT", "objects=\"\""]
    index = 0
    for src in c_srcs:
        obj = "$$tmp/%d.o" % index
        commands.append(
            "NIX_HARDENING_ENABLE= $(location %s) %s $(location %s) -o %s" %
            (_CLANG, " ".join(_C_FLAGS), src, obj),
        )
        commands.append("objects=\"$$objects %s\"" % obj)
        index += 1
    for src in asm_srcs:
        obj = "$$tmp/%d.o" % index
        commands.append(
            "NIX_HARDENING_ENABLE= $(location %s) --target=armv7r-none-eabi -march=armv7-r -marm%s -c $(location %s) -o %s" %
            (_CLANG, "".join([" -D" + define for define in asm_defines]), src, obj),
        )
        commands.append("objects=\"$$objects %s\"" % obj)
        index += 1

    link = [
        "NIX_HARDENING_ENABLE= $(location %s)" % _CLANG,
        " ".join(_LINK_FLAGS),
        "--ld-path=$(location %s)" % _LLD,
    ]
    if link_script != None:
        link.append("-Wl,-T,$(location %s)" % link_script)
    link += ["-Wl,-L,$$(dirname $(location %s))" % include for include in link_includes]
    if entry != None:
        link.append("-Wl,-e,%s" % entry)
    link += extra_ldflags
    link += ["$$objects"]
    if rust_components:
        # The primary archive carries the Rust runtime; the group lets later component
        # references resolve against it.
        link += ["-Wl,--start-group", "$(location %s)" % rust_staticlib]
        link += ["$(location %s)" % component for component in rust_components]
        link += ["-Wl,--end-group"]
    else:
        link += ["$(location %s)" % rust_staticlib]
    if link_map:
        link.append("-Wl,--Map=$(@D)/%s.map" % name)
    link += [
        "-o",
        "$(@D)/%s.elf" % name,
    ]
    commands.append(" ".join(link))
    commands.append(
        "$(location %s) -O binary $(@D)/%s.elf $(@D)/%s.bin" % (_OBJCOPY, name, name),
    )
    commands.append(
        "$(location %s) -S --defined-only --numeric-sort $(@D)/%s.elf > $(@D)/%s.symbols" %
        (_NM, name, name),
    )
    commands.append(
        "$(location %s) -d --no-show-raw-insn --triple=armv7r-none-eabi --mcpu=cortex-r4f $(@D)/%s.elf > $(@D)/%s.disasm" %
        (_OBJDUMP, name, name),
    )

    native.genrule(
        name = name,
        srcs = srcs,
        outs = [name + ".elf", name + ".bin", name + ".symbols", name + ".disasm"] + ([name + ".map"] if link_map else []),
        cmd = "\n".join(commands),
        message = "Linking %s for armv7r-none-eabi" % name,
        testonly = testonly,
        tools = [_CLANG, _LLD, _OBJCOPY, _NM, _OBJDUMP],
        tags = tags,
        target_compatible_with = target_compatible_with,
        visibility = visibility,
    )

def _rlib_search_flags(rlib_search_deps, dependency_archives):
    flags = ["-Ldependency=$$(dirname $(location %s))" % label for label in rlib_search_deps]
    return flags + (["-Ldependency=\"$$rlib_dependencies\""] if dependency_archives else [])

def _rlib_archive_setup(dependency_archives):
    if not dependency_archives:
        return ""
    return "set -eu; rlib_dependencies=$$(mktemp -d); trap 'rm -rf \"$$rlib_dependencies\"' EXIT; " + " ".join([
        "$(location @lab_gnutar//:bin/tar) -xf $(location %s) -C \"$$rlib_dependencies\";" % archive
        for archive in dependency_archives
    ]) + " "

def xm1_rust_rlib(
        name,
        src,
        crate_name = None,
        edition = "2021",
        opt_level = "z",
        rustc_flags = [],
        data = [],
        rlib_deps = {},
        env = {},
        out = None,
        strict_align = True,
        testonly = False,
        tags = [],
        visibility = None,
        rlib_search_deps = [],
        dependency_archives = [],
        debuginfo_override = None,
        qualification = False,
        qualification_deps = [],
        qualification_rustc_flags = [],
        qualification_tags = [],
        c1_rlib_deps = {}):
    """Compiles one no_std crate root to an rlib for armv7r-none-eabi.

    The rlib carries no panic handler unless its root declares one, so a final
    image can own the single handler. `env` sets compile-time variables for
    `include!` and `env!`.
    `rlib_search_deps` stages dependency rlibs without extern bindings.
    `dependency_archives` supplies dependency files unpacked into a scoped temporary directory.
    `debuginfo_override` pins the debuginfo level instead of following the
    `--define=xm1_rust_debuginfo=2` selection.
    `qualification` adds a test-only `<name>-qualification` rlib compiled with
    `--cfg saclac_qualification -C debuginfo=2`; labels named in
    `qualification_deps` are rewritten to their qualification targets.
    A target listed in `c1.bzl`'s `C1_RLIBS` also gets its `<name>-c1` twin, which also takes
    `c1_rlib_deps`, the crates only its `xm1_c1` code uses.
    """
    if crate_name == None:
        crate_name = name.replace("-", "_")
    if out == None:
        out = name + ".rlib"

    _xm1_rust_rlib(
        name = name,
        src = src,
        crate_name = crate_name,
        edition = edition,
        opt_level = opt_level,
        rustc_flags = rustc_flags,
        data = data,
        rlib_deps = rlib_deps,
        env = env,
        out = out,
        strict_align = strict_align,
        testonly = testonly,
        tags = tags,
        visibility = visibility,
        rlib_search_deps = rlib_search_deps,
        dependency_archives = dependency_archives,
        debuginfo_override = debuginfo_override,
    )

    if qualification:
        qualified = {
            crate: (_qualification_label(label) if label in qualification_deps else label)
            for crate, label in rlib_deps.items()
        }
        qualified_search = [
            (_qualification_label(label) if label in qualification_deps else label)
            for label in rlib_search_deps
        ]
        _xm1_rust_rlib(
            name = name + "-qualification",
            src = src,
            crate_name = crate_name,
            edition = edition,
            opt_level = opt_level,
            rustc_flags = rustc_flags + ["--cfg", "saclac_qualification"] + qualification_rustc_flags,
            data = data,
            rlib_deps = qualified,
            env = env,
            out = _qualification_out(out),
            strict_align = strict_align,
            testonly = True,
            tags = tags + qualification_tags,
            visibility = visibility,
            rlib_search_deps = qualified_search,
            dependency_archives = dependency_archives,
            debuginfo_override = "2",
        )

    package = native.package_name()
    for flavour in c1_flavours("//%s:%s" % (package, name)):
        _xm1_rust_rlib(
            name = name + flavour,
            src = src,
            crate_name = crate_name,
            edition = edition,
            opt_level = opt_level,
            rustc_flags = rustc_flags + [flag for cfg in [C1_CFG] + C1_FLAVOURS[flavour].cfgs for flag in ["--cfg", cfg]],
            data = data,
            rlib_deps = dict({crate: c1_label(label, package, flavour) for crate, label in (rlib_deps | c1_rlib_deps).items()}.items() + [("xm1_trace", C1_TRACE)]),
            env = env,
            out = c1_out(out, flavour),
            strict_align = strict_align,
            testonly = testonly,
            tags = tags + ["manual"],
            visibility = visibility,
            rlib_search_deps = [c1_label(label, package, flavour) for label in rlib_search_deps if label != _TRACE_WIRE] +
                               ([] if _TRACE_WIRE in [c1_label(label, package, flavour) for label in (rlib_deps | c1_rlib_deps).values()] else [_TRACE_WIRE]),
            dependency_archives = dependency_archives,
            debuginfo_override = debuginfo_override,
        )

def _xm1_rust_rlib(
        name,
        src,
        crate_name,
        edition,
        opt_level,
        rustc_flags,
        data,
        rlib_deps,
        env,
        out,
        strict_align,
        testonly,
        tags,
        visibility,
        rlib_search_deps,
        dependency_archives,
        debuginfo_override):
    def make_cmd(debuginfo, fixed_body):
        return _PROFILE_ENV + _rlib_archive_setup(dependency_archives) + " ".join(
            (["RUSTC_BOOTSTRAP=1"] if debuginfo == "layout" else []) +
            ["%s=%s" % (variable, value) for variable, value in env.items()] + [
                "$(location %s)" % _RUSTC,
                "--crate-name=%s" % crate_name,
                "--edition=%s" % edition,
                "--crate-type=rlib",
                "-C",
                "opt-level=%s" % opt_level,
            ] + _TARGET_FLAGS_HEAD + _debuginfo_flags("0" if debuginfo == "layout" else debuginfo) +
                (["-Zprint-type-sizes=yes"] if debuginfo == "layout" else []) +
                _jump_table_flags(fixed_body) + _strict_align_flags(strict_align) + rustc_flags + [
                "--extern=%s=$(location %s)" % (crate, label)
                for crate, label in rlib_deps.items()
            ] + [
                "-Ldependency=$$(dirname $(location %s))" % label
                for label in rlib_deps.values()
            ] + _rlib_search_flags(rlib_search_deps, dependency_archives) + [
                "$(location %s)" % src,
                "-o",
                "$@",
            ],
        ) + _crate_profile(crate_name)

    native.genrule(
        name = name,
        srcs = [src] + data + rlib_deps.values() + rlib_search_deps + dependency_archives,
        outs = [out],
        toolchains = _PROFILE_TOOLCHAINS,
        cmd = _rust_cmd(make_cmd, debuginfo_override, layout_receipt = crate_name == "xm1_saclac_root"),
        message = "Cross-compiling %s as an rlib" % crate_name,
        testonly = testonly,
        tags = tags,
        tools = [_RUSTC] + (["@lab_gnutar//:bin/tar"] if dependency_archives else []),
        visibility = visibility,
    )

def xm1_rust_host_rlib(
        name,
        src,
        crate_name,
        data = [],
        rlib_deps = {},
        testonly = False,
        visibility = None,
        rlib_search_deps = [],
        dependency_archives = [],
        rustc_flags = [],
        out = None,
        qualification = False,
        qualification_deps = []):
    """Compiles a host rlib; search-only rlibs and dependency archives add no extern bindings.

    `qualification` adds a test-only `<name>-qualification` host rlib compiled
    with `--cfg saclac_qualification`; labels named in `qualification_deps` are
    rewritten to their host qualification targets.
    """
    if out == None:
        out = "lib" + crate_name + ".rlib"
    _xm1_rust_host_rlib(name, src, crate_name, data, rlib_deps, testonly, visibility, rlib_search_deps, dependency_archives, rustc_flags, out)
    if qualification:
        qualified = {
            crate: (_qualification_label(label) if label in qualification_deps else label)
            for crate, label in rlib_deps.items()
        }
        qualified_search = [
            (_qualification_label(label) if label in qualification_deps else label)
            for label in rlib_search_deps
        ]
        _xm1_rust_host_rlib(
            name + "-qualification",
            src,
            crate_name,
            data,
            qualified,
            True,
            visibility,
            qualified_search,
            dependency_archives,
            rustc_flags + ["--cfg", "saclac_qualification"],
            _qualification_out(out),
        )

def _xm1_rust_host_rlib(name, src, crate_name, data, rlib_deps, testonly, visibility, rlib_search_deps, dependency_archives, rustc_flags, out):
    native.genrule(
        name = name,
        srcs = [src] + data + rlib_deps.values() + rlib_search_deps + dependency_archives,
        outs = [out],
        cmd = _rlib_archive_setup(dependency_archives) + " ".join([
            "$(location %s)" % _RUSTC,
            "--edition=2021 --crate-type=rlib --crate-name=" + crate_name,
        ] + rustc_flags + ["--extern=%s=$(location %s)" % (crate, label) for crate, label in rlib_deps.items()] + [
            "-Ldependency=$$(dirname $(location %s))" % label for label in rlib_deps.values()
        ] + _rlib_search_flags(rlib_search_deps, dependency_archives) + ["$(location %s) -o $@" % src]),
        tools = [_RUSTC] + (["@lab_gnutar//:bin/tar"] if dependency_archives else []),
        testonly = testonly,
        visibility = visibility,
    )

def xm1_rust_host_test(name, src, crate_name, data = [], rlib_deps = {}, size = "small", visibility = None, rlib_search_deps = [], dependency_archives = [], rustc_flags = [], tags = []):
    """Builds and runs host tests with optional search-only rlibs and scoped dependency archives."""
    binary = name + "-binary"
    native.genrule(
        name = binary,
        srcs = [src] + data + rlib_deps.values() + rlib_search_deps + dependency_archives,
        outs = [binary + ".bin"],
        cmd = _rlib_archive_setup(dependency_archives) + " ".join([
            "$(location %s)" % _RUSTC,
            "--edition=2021 --test --crate-name=" + crate_name,
        ] + rustc_flags + ["--extern=%s=$(location %s)" % (crate, label) for crate, label in rlib_deps.items()] + [
            "-Ldependency=$$(dirname $(location %s))" % label for label in rlib_deps.values()
        ] + _rlib_search_flags(rlib_search_deps, dependency_archives) + ["$(location %s) -o $@" % src]),
        tools = [_RUSTC] + (["@lab_gnutar//:bin/tar"] if dependency_archives else []),
        executable = True,
        testonly = True,
    )
    sh_test(
        name = name,
        srcs = ["//replacement/toolchain:host-test.sh"],
        args = ["$(location :%s)" % binary],
        data = [":" + binary],
        size = size,
        tags = tags,
        visibility = visibility,
    )
