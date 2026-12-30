let
  pkgs = import ./nixpkgs.nix { config = {}; overlays = []; };
  archive = pkgs.fetchCrate {
    pname = "ttf-parser";
    version = "0.25.1";
    unpack = false;
    sha256 = "d2df906b07856748fa3f6e0ad0cbaa047052d4a7dd609e231c4f72cee8c36f31";
  };
in pkgs.runCommand "ttf-parser-source-0.25.1" {
  nativeBuildInputs = [ pkgs.gnutar pkgs.gzip ];
} ''
  mkdir -p "$out"
  tar -xzf ${archive} --strip-components=1 -C "$out"
''
