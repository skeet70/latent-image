"""A host program that compares stock's functions, run in Unicorn, with owned Rust."""

def stock_compare(name, crate_name, crate, crate_sources, main, extern_crates = {}, crate_externs = {}, files = {}):
    """Builds `<name>-bin`.

    Args:
      name: target name.
      crate_name: name of the owned crate.
      crate: its root source.
      crate_sources: its other sources.
      main: the comparison's source.
      extern_crates: crate name to the label of a host rlib that the comparison uses as well.
      crate_externs: the same for the owned crate.
      files: environment variable to the label of a file whose path the comparison's build finds there.
    """
    def flags(crates):
        return " ".join(["--extern %s=$(execpath %s) -L dependency=$$(dirname $(execpath %s))" % (extern, label, label) for extern, label in crates.items()])

    native.genrule(
        name = name,
        srcs = [crate, main, "//replacement/stock_compare:rlib", "//replacement/stock_compare:unicorn-library"] + crate_sources + extern_crates.values() + crate_externs.values() + files.values(),
        outs = [name + "-bin"],
        cmd = """
set -eu
library=$$(realpath $(execpath //replacement/stock_compare:unicorn-library))
mkdir -p $(@D)/link
for suffix in so dylib; do ln -sf $$library $(@D)/link/libunicorn.$$suffix; done
$(execpath @lab_xm1_rust//:bin/rustc) --edition=2021 -O --crate-type=rlib --crate-name={crate_name} {crate_externs} $(execpath {crate}) -o $(@D)/lib{crate_name}.rlib
{files} $(execpath @lab_xm1_rust//:bin/rustc) --edition=2021 -O --crate-name=stock_comparison --extern {crate_name}=$(@D)/lib{crate_name}.rlib \
  --extern stock_compare=$(execpath //replacement/stock_compare:rlib) {externs} \
  -L $(@D)/link -C link-arg=-Wl,-rpath,$$(dirname $$library) $(execpath {main}) -o $@
""".format(crate_name = crate_name, crate = crate, main = main, externs = flags(dict(extern_crates, **crate_externs)), crate_externs = flags(crate_externs), files = " ".join(["%s=$$(realpath $(execpath %s))" % (variable, label) for variable, label in files.items()])),
        executable = True,
        tools = ["@lab_xm1_rust//:bin/rustc"],
    )
