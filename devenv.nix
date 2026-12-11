{ pkgs, config, ... }:
let
  xm1Python = pkgs.python3.withPackages (p: [ p.numpy p.unicorn ]);
  xm1Native = import ./build-support/xm1-native.nix { inherit pkgs; };
  unicornX70 = import ./build-support/unicorn-x70.nix { inherit pkgs; };
  hostBuild = import ./build-support/host-build.nix;
  runOutput = import ./build-support/run-output.nix;
in {
  packages = with pkgs; [
    git
    ripgrep
    jq
    bazel_7
    # Admitted Bazel commands (build-support/README.md#commands).
    hostBuild
    # Run directories (build-support/README.md#run-output).
    runOutput
    buildifier
    coreutils
    diffutils
    util-linux
    btrfs-progs
    lsof
    gnumake
    pkg-config
    clang
    lld
    unicorn
    # Internal rules_haskell helpers and the host-only viewer require Python.
    xm1Python
    # Run the audited upstream firmware patcher in its original language.
    nodejs
    libusb1
    usbutils
    # Host-only static firmware analysis of ignored private-data/ inputs:
    # llvm-objdump/llvm-objcopy for quick ARM listings, Ghidra headless for
    # mapped projects. Neither is part of the Bazel graph.
    llvm
    ghidra
    # Host-only annotation of external session recordings (//af-session).
    ffmpeg
    exiftool
  ];

  profiles.task43-miri.module.packages = [ (import ./build-support/task43-miri.nix { inherit pkgs; }) ];

  languages.haskell = {
    enable = true;
    package = import ./build-support/ghc.nix;
    cabal.enable = false;
    stack.enable = false;
    lsp.enable = false;
  };

  env.XM1_VIEWER_PYTHON = "${xm1Python}/bin/python3";
  env.XM1_VIEWER_NATIVE_PACKAGE = "${xm1Native}";
  env.X70_UNICORN_LIBRARY = unicornX70.library;
  # Emulator checkpoint keys hash multi-GiB card images with it.
  env.XM1_OPENSSL = "${pkgs.openssl.bin}/bin/openssl";
  # /tmp is RAM-backed on the host; temporaries go to disk (AGENTS.md).
  # Exported here because devenv resets TMPDIR after env.* is applied.
  enterShell = ''
    export TMPDIR="${config.devenv.root}/private-data/tmp"
    mkdir -p "$TMPDIR"
  '';

  # No activation hook may enumerate or open a camera.
}
