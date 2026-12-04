{ pkgs }:
let
  rustOverlay = import (builtins.fetchTarball {
    url = "https://github.com/oxalica/rust-overlay/archive/1928353e39033deab9c4e158c48ece41258878ce.tar.gz";
    sha256 = "024n2i20yxg9nvbzjjqb2ycrsrk7dzkkzxggg8s7pk4rg2g61aml";
  });
  toolchain = (pkgs.extend rustOverlay).rust-bin.nightly."2026-12-04".minimal.override {
    extensions = [ "miri" "rust-src" ];
  };
in pkgs.writeShellApplication {
  name = "task43-miri";
  runtimeInputs = [ toolchain pkgs.coreutils ];
  text = ''
    source_file=$PWD/replacement/saclac/shared/src/in_place.rs
    export CARGO_HOME="$XM1_RUN_WORK/cargo" XDG_CACHE_HOME="$XM1_RUN_WORK/cache"
    cd "$XM1_RUN_WORK"
    printf '[package]\nname = "task43-storage-test"\nversion = "0.0.0"\nedition = "2021"\n[lib]\npath = "%s"\n' "$source_file" > Cargo.toml
    cargo miri test --offline 2>&1 | tee "$XM1_RUN_RESULT/miri.log"
  '';
}
