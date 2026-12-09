let
  pkgs = import ./nixpkgs.nix { config = {}; overlays = []; };
  archive = pkgs.fetchCrate {
    pname = "jpeg-encoder";
    version = "0.6.1";
    unpack = false;
    # crates.io release checksum, (MIT OR Apache-2.0) AND IJG.
    sha256 = "b454d911ac55068f53495488d8ccd0646eaa540c033a28ee15b07838afafb01f";
  };
in pkgs.runCommand "jpeg-encoder-source-0.6.1" {
  nativeBuildInputs = [ pkgs.gnutar pkgs.gzip ];
} ''
  mkdir -p "$out"
  tar -xzf ${archive} --strip-components=1 -C "$out"
''
