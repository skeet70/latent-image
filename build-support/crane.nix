# Crane at a pinned revision with `toolchain`, for the crates built outside Bazel.
{ pkgs, toolchain }:
(import (builtins.fetchTarball {
  url = "https://github.com/ipetkov/crane/archive/32daa78aa882b7a43c508d1d5a5ad18a7968d731.tar.gz";
  sha256 = "06y3dvs9ms4c70r2ia50k77650yrihc09jibqbqrzly23dn42s4m";
}) { inherit pkgs; }).overrideToolchain toolchain
