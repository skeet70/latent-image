#!/usr/bin/env bash
set -euo pipefail

root=$(git rev-parse --show-toplevel)
result=${XM1_RUN_RESULT:?run under run-output exec}
work=${XM1_RUN_WORK:?run under run-output exec}
if [[ -n $(git -C "$root" status --porcelain) ]]; then
    printf 'task43-miri requires a clean worktree\n' >&2
    exit 1
fi
cd "$root"
git rev-parse HEAD > "$result/source-commit.txt"
git ls-files -z -- build-support/task43-miri.nix build-support/task43-miri.sh replacement/saclac_interface replacement/saclac/{shared,calc,focus_search,controllers,profile_geometry,profile_records} replacement/focus_measurement/round |
    xargs -0 sha256sum > "$result/source.sha256"

export CARGO_HOME="$work/cargo" XDG_CACHE_HOME="$work/cache" CARGO_TARGET_DIR="$work/target"
crates="$work/crates"
crate() {
    local name=$1 path=$2 dependency
    shift 2
    mkdir -p "$crates/$name"
    {
        printf '[package]\nname = "%s"\nversion = "0.0.0"\nedition = "2021"\n[lib]\npath = "%s/%s/src/lib.rs"\n[dependencies]\n' "$name" "$root" "$path"
        for dependency in "$@"; do
            printf '%s = { path = "../%s" }\n' "$dependency" "$dependency"
        done
    } > "$crates/$name/Cargo.toml"
}
interface=xm1_saclac_interface
shared=xm1_saclac_shared
geometry=xm1_saclac_profile_geometry
records=xm1_saclac_profile_records
controllers=xm1_saclac_controllers
calc=xm1_saclac_calc
search=xm1_saclac_focus_search
round=xm1_focus_measurement_round
crate "$interface" replacement/saclac_interface
crate "$shared" replacement/saclac/shared "$interface"
crate "$geometry" replacement/saclac/profile_geometry "$interface" "$shared"
crate "$records" replacement/saclac/profile_records "$interface"
crate "$controllers" replacement/saclac/controllers "$interface" "$geometry" "$shared"
crate "$calc" replacement/saclac/calc "$interface" "$records" "$shared"
crate "$search" replacement/saclac/focus_search "$interface" "$controllers" "$geometry" "$shared"
crate "$round" replacement/focus_measurement/round "$interface" "$controllers" "$geometry" "$shared"

cargo miri --version > "$result/toolchain.txt"
for package in "$shared" "$calc" "$search" "$round"; do
    filter=over_nonzero_storage
    [[ $package != "$shared" ]] || filter=in_place::
    cargo miri test --manifest-path "$crates/$package/Cargo.toml" --offline --lib "$filter" 2>&1 | tee "$result/$package.log"
    if grep -q 'running 0 tests' "$result/$package.log"; then
        printf 'No matching Miri tests in %s\n' "$package" >&2
        exit 1
    fi
done
