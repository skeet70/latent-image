{ pkgs ? import ./nixpkgs.nix { config = { }; overlays = [ ]; }, extraPatches ? [ ] }:
# jitl (justjake)'s FujiMod via skeet70's fork, unlicensed (LICENSING.md);
# statically links vendored skeet70/unicorn ba96845e.
let
  rev = "3d90035d7d8d651e126f89f94f30765506e6f53f";
  src = pkgs.applyPatches {
    name = "fujimod-${builtins.substring 0 8 rev}";
    src = pkgs.fetchgit {
      url = "https://github.com/skeet70/fujimod.git";
      inherit rev;
      fetchSubmodules = true;
      hash = "sha256-det+qP0ksHxacoT6ijSLVp1tU4oTsjkgEUG8Ww6OGR8=";
    };
    # uc_context's data starts 8 bytes past a 16-byte boundary, and the
    # optimized Unicorn build reads the CPUARMState copy there with movdqa.
    # The classified memory watch adds per-range access kinds and a
    # fixed-view policy. The composite patches add CPU mutation admission and
    # the opt-in composite write and mapping guard. The timer patch makes the
    # kernel counter rise in mode 0x23 (E-XM1-TIMER-IRQ-LAWS-150). The Wi-Fi
    # patch ends CMD53 to an enumeration-only module with a command timeout
    # (E-WIFI-CMD53-UNANSWERED-150, a declared assumption). The R-profile
    # exclusive patch adds byte and halfword LDREX/STREX (#157).
    # Translation admission checks A32 and Thumb instructions before execution.
    # The LZ patch latches a completion inside a transient enable clear
    # pending on its start route (E-FUJIMOD-LZ-ENABLE-WINDOW-150, source-inferred).
    # The output-clock patch lets a scenario change the output banks' shared
    # transfer clock at run time (E-MENU-VALUE-CHANGED-SELECTION-150). The
    # R-profile substitution patch adds an opt-in, off by default, that answers
    # MIDR, MPUIR and MPIDR with 0x5a5a0000 | opc2 and keeps PMSELR,
    # PMXEVTYPER and PMXEVCNTR as storage reading 0, for the timer sampler e2e.
    # The LZ diagnostics patch adds two session controls, off by default and
    # outside saved state: refuse LZ register accesses while a clock-control
    # enable bit reads clear, and leave jobs to one destination pending.
    # The code-tracker patch ports upstream d9e71322f: a write to code
    # translated again on a page whose earlier invalidation a non-running
    # peer still holds invalidates it (dropped when the pin passes d9e71322f).
    # The frame-edge patch lets the next live-frame edge latch beside a
    # completed, unacknowledged image-output or statistics transfer; only an
    # unfinished transfer refuses an edge (counted per node), and a second
    # completion before the first is acknowledged stops as an unsupported
    # overrun. The one-frame transfer clocks stay declared assumptions
    # (E-XM1-IMAGE-PIPELINE-EVENT-BOUNDARY-150); see the patch header.
    # The exception-entry patch takes the ARMv7-R supervisor call, undefined
    # (UDF and disabled VFP) and PMSAv7 permission abort exceptions through one
    # entry, whose laws are emulator premises from the architecture.
    # The ARM exit patch clears the flag a Thumb IT block leaves set, so ARM
    # instruction hooks that replace their instruction take effect.
    # The HDMI patch lets the host attach a declared television during a run,
    # with its capability blocks and how it answers.
    # The video patch reads encoder starts as the camera makes them and gives
    # the parameter sets the lengths the clip header expects. The sound patch
    # adds a serial audio node with both directions. Both port upstream
    # (76832f248, e3da89e09).
    # The output-feedback patch lets a board name pins whose input follows their
    # output.
    # The first-line patch lets a run document name the interrupt line served
    # first at equal priority. The latched-line patch adds the registers that
    # show a disabled line's edge. The packed12-scale patch brings a packed
    # still to the scale of its black level. The USB host patch lets the host
    # choose the link's speed and the bulk endpoints' addresses, and reset the
    # bus during a transfer.
    patches = [
      ./fujimod-unicorn-context-align.patch
      ./fujimod-classified-watch.patch
      ./fujimod-fetch-attribution.patch
      ./fujimod-composite-cpu.patch
      ./fujimod-composite-watch.patch
      ./fujimod-timer-upcount.patch
      ./fujimod-wifi-unanswered-cmd53.patch
      ./fujimod-rprofile-byte-exclusives.patch
      ./fujimod-translation-admission.patch
      ./fujimod-observation-context.patch
      ./fujimod-observation-backing-tests.patch
      ./fujimod-owned-nand-pages.patch
      ./fujimod-passive-af-retention.patch
      ./fujimod-preservation-evidence.patch
      ./fujimod-lz-masked-completion.patch
      ./fujimod-output-clock.patch
      ./fujimod-rprofile-substitution.patch
      ./fujimod-lz-diagnostics.patch
      ./fujimod-code-tracker-invalidation.patch
      ./fujimod-frame-edge-completion.patch
      ./fujimod-rprofile-exception-entry.patch
      ./fujimod-arm-exit-after-it.patch
      ./fujimod-hdmi-television.patch
      ./fujimod-video-starts.patch
      ./fujimod-sound-duplex.patch
      ./fujimod-irq-first-line.patch
      ./fujimod-run-faults.patch
      ./fujimod-output-feedback.patch
      ./fujimod-irq-latched.patch
      ./fujimod-packed12-scale.patch
      ./fujimod-usb-host.patch
    ] ++ extraPatches;
  };
  # Upstream's mise.toml pins Rust 1.99.1; cargo 1.98 rejects the workspace's
  # `default-features = false` overrides of inherited dependencies.
  rustOverlay = import (builtins.fetchTarball {
    url = "https://github.com/oxalica/rust-overlay/archive/b0829a2cc9f7b596583331d78a942c1e5170d8a0.tar.gz";
    sha256 = "sha256-M2rr/yPbTHvgAzCyZ+zHJHflFM0XU7t42Sw2skA3TQM=";
  });
  toolchain = (pkgs.extend rustOverlay).rust-bin.stable."1.99.1".minimal;
  rustPlatform = pkgs.makeRustPlatform {
    cargo = toolchain;
    rustc = toolchain;
  };
in
rustPlatform.buildRustPackage {
  pname = "fujimod-emulator";
  version = "0.1.0-${builtins.substring 0 8 rev}";
  inherit src;
  cargoHash = "sha256-5xQkfvock/4MC7VwU2TPUI26ZK1SYL1dKWRF1GqPMm8=";
  cargoBuildFlags = [ "-p" "fujimod-emulator-cli" "--bin" "fujimod-emulator" ];
  cargoTestFlags = [ "-p" "fujimod-emulator-cpu-unicorn" ];
  CARGO_BUILD_JOBS = 2;
  RUST_TEST_THREADS = 1;
  dontUseCargoParallelTests = true;
  preCheck = ''
    cargo test -p fujimod-emulator-devices --test owned_nand_pages --locked -j "$CARGO_BUILD_JOBS" --profile release \
      --target ${pkgs.stdenv.targetPlatform.rust.rustcTargetSpec} --offline
    cargo test -p fujimod-emulator-devices -p fujimod-emulator-exr2-io hdmi --locked -j "$CARGO_BUILD_JOBS" --profile release \
      --target ${pkgs.stdenv.targetPlatform.rust.rustcTargetSpec} --offline --lib
    cargo test -p fujimod-emulator-devices --locked -j "$CARGO_BUILD_JOBS" --profile release \
      --target ${pkgs.stdenv.targetPlatform.rust.rustcTargetSpec} --offline --lib exr2::irq
    cargo test -p fujimod-emulator-exr2-codecs --all-features --locked -j "$CARGO_BUILD_JOBS" --profile release \
      --target ${pkgs.stdenv.targetPlatform.rust.rustcTargetSpec} --offline
    cargo test -p fujimod-emulator --locked -j "$CARGO_BUILD_JOBS" --profile release \
      --target ${pkgs.stdenv.targetPlatform.rust.rustcTargetSpec} \
      --offline --lib
    cargo test -p fujimod-emulator-exr2-system --locked -j "$CARGO_BUILD_JOBS" --profile release \
      --target ${pkgs.stdenv.targetPlatform.rust.rustcTargetSpec} --offline --lib
    cargo test -p fujimod-emulator-exr2-storage --locked -j "$CARGO_BUILD_JOBS" --profile release \
      --target ${pkgs.stdenv.targetPlatform.rust.rustcTargetSpec} --offline --lib
    cargo test -p fujimod-emulator-exr2-isp-output -p fujimod-emulator-exr2-audio -p fujimod-emulator-image-codecs \
      --locked -j "$CARGO_BUILD_JOBS" --profile release \
      --target ${pkgs.stdenv.targetPlatform.rust.rustcTargetSpec} --offline --lib
    cargo test -p fujimod-emulator-exr2-isp-statistics --locked -j "$CARGO_BUILD_JOBS" --profile release \
      --target ${pkgs.stdenv.targetPlatform.rust.rustcTargetSpec} --offline --lib
  '';
  # apple-cf, a macOS-only FujiMod dependency, builds its Swift bridge with SwiftPM.
  nativeBuildInputs = [ pkgs.cmake pkgs.pkg-config ]
    ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isDarwin [ pkgs.swift pkgs.swiftpm ];
  # The JIT execution-gate tests run their emitted Wasm under Node.
  nativeCheckInputs = [ pkgs.nodejs ];
  dontUseCmakeConfigure = true;
  passthru = { inherit rev src rustPlatform toolchain; };
}
