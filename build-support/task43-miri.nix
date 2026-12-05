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
  runtimeInputs = [ toolchain pkgs.coreutils pkgs.git pkgs.gnugrep ];
  text = builtins.readFile ./task43-miri.sh;
}
