"""A host program that compares stock's functions, run in Unicorn, with owned Rust."""

def stock_compare(name, main, crate_name = None, crate = None, crate_sources = [], extern_crates = {}):
    """Builds `<name>-bin`.

    Args:
      name: target name.
      main: the comparison's source.
      crate_name: name of the owned crate, or None for a comparison of an image.
      crate: its root source.
      crate_sources: its other sources, and main's.
      extern_crates: crate name to the label of a host rlib that the crate or the comparison uses.
    """
    libraries = " ".join(["--extern %s=$(execpath %s) -L dependency=$$(dirname $(execpath %s))" % (extern, label, label) for extern, label in extern_crates.items()])
    owned = ""
    externs = libraries
    if crate != None:
        owned = "$(execpath @lab_xm1_rust//:bin/rustc) --edition=2021 -O --crate-type=rlib --crate-name=%s %s $(execpath %s) -o $(@D)/lib%s.rlib" % (crate_name, libraries, crate, crate_name)
        externs = "--extern %s=$(@D)/lib%s.rlib %s" % (crate_name, crate_name, libraries)
    native.genrule(
        name = name,
        srcs = ([] if crate == None else [crate]) + [main, "//replacement/stock_compare:rlib", "//replacement/stock_compare:unicorn-library"] + crate_sources + extern_crates.values(),
        outs = [name + "-bin"],
        cmd = """
set -eu
library=$$(realpath $(execpath //replacement/stock_compare:unicorn-library))
mkdir -p $(@D)/link
for suffix in so dylib; do ln -sf $$library $(@D)/link/libunicorn.$$suffix; done
{owned}
$(execpath @lab_xm1_rust//:bin/rustc) --edition=2021 -O --crate-name=stock_comparison \
  --extern stock_compare=$(execpath //replacement/stock_compare:rlib) {externs} \
  -L $(@D)/link -C link-arg=-Wl,-rpath,$$(dirname $$library) $(execpath {main}) -o $@
""".format(owned = owned, main = main, externs = externs),
        executable = True,
        tools = ["@lab_xm1_rust//:bin/rustc"],
    )
