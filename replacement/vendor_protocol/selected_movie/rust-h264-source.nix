let
  pkgs = import ../../../build-support/nixpkgs.nix { config = {}; overlays = []; };
  archive = pkgs.fetchCrate {
    pname = "rust_h264";
    version = "0.6.1";
    unpack = false;
    # crates.io release checksum; MIT OR Apache-2.0.
    sha256 = "49a852e1544c48fba7d072620420c602f195092e3774655584ef5e4e6fd056a9";
  };
in pkgs.runCommand "rust-h264-source-0.6.1" {
  nativeBuildInputs = [ pkgs.gnutar pkgs.gzip ];
} ''
  mkdir -p "$out"
  tar -xzf ${archive} --strip-components=1 -C "$out"
''
