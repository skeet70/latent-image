"""A host program that compares stock's functions, run in Unicorn, with owned Rust."""

def stock_compare(name, crate_name, crate, crate_sources, main, extern_crates = {}):
    """Builds `<name>-bin`.

    Args:
      name: target name.
      crate_name: name of the owned crate.
      crate: its root source.
      crate_sources: its other sources.
      main: the comparison's source.
      extern_crates: crate name to the label of a host rlib that the crate or the comparison uses.
    """
    externs = " ".join(["--extern %s=$(execpath %s) -L dependency=$$(dirname $(execpath %s))" % (extern, label, label) for extern, label in extern_crates.items()])
    native.genrule(
        name = name,
        srcs = [crate, main, "//replacement/stock_compare:rlib", "//replacement/stock_compare:unicorn-library"] + crate_sources + extern_crates.values(),
        outs = [name + "-bin"],
        cmd = """
set -eu
library=$$(realpath $(execpath //replacement/stock_compare:unicorn-library))
mkdir -p $(@D)/link
for suffix in so dylib; do ln -sf $$library $(@D)/link/libunicorn.$$suffix; done
$(execpath @lab_xm1_rust//:bin/rustc) --edition=2021 -O --crate-type=rlib --crate-name={crate_name} {externs} $(execpath {crate}) -o $(@D)/lib{crate_name}.rlib
$(execpath @lab_xm1_rust//:bin/rustc) --edition=2021 -O --crate-name=stock_comparison --extern {crate_name}=$(@D)/lib{crate_name}.rlib \
  --extern stock_compare=$(execpath //replacement/stock_compare:rlib) {externs} \
  -L $(@D)/link -C link-arg=-Wl,-rpath,$$(dirname $$library) $(execpath {main}) -o $@
""".format(crate_name = crate_name, crate = crate, main = main, externs = externs),
        executable = True,
        tools = ["@lab_xm1_rust//:bin/rustc"],
    )
