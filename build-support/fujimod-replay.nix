{ pkgs ? import ./nixpkgs.nix { config = { }; overlays = [ ]; }
, fujimod ? import ./fujimod.nix { inherit pkgs; }
}:
# emulation/fujimod-replay against FujiMod's two processor crates alone. The engine's source enters by the content of
# those crates, so neither a device model nor emulation/fujimod-xm1 rebuilds this, and a changed replay rebuilds
# nothing else.
let
  craneLib = import ./crane.nix { inherit pkgs; inherit (fujimod.passthru) toolchain; };
  members = [ "crates/emulator-cpu" "crates/emulator-cpu-unicorn" "crates/emulator-cpu-unicorn/sys" "crates/workspace-hack" ];
  processor = builtins.path {
    path = fujimod.src;
    name = "fujimod-processor-source";
    filter = path: type:
      let relative = pkgs.lib.removePrefix "${fujimod.src}/" path; in
      relative == "Cargo.toml" || relative == "crates"
      || builtins.any (member: relative == member || pkgs.lib.hasPrefix "${member}/" relative) members;
  };
  upstream = builtins.fromTOML (builtins.readFile "${processor}/Cargo.toml");
  engineManifest = (pkgs.formats.toml { }).generate "fujimod-processor-Cargo.toml"
    (upstream // { workspace = removeAttrs upstream.workspace [ "default-members" ] // { inherit members; }; });
  crate = builtins.path {
    path = ../emulation/fujimod-replay;
    name = "fujimod-replay-source";
    filter = path: type: builtins.baseNameOf path != "target";
  };
  cargoLock = ../emulation/fujimod-replay/Cargo.lock;
  target = pkgs.stdenv.targetPlatform.rust.rustcTargetSpec;
  cargoFlags = "--profile release --target ${target} --offline --locked";
  workspace = source: pkgs.runCommand "fujimod-replay-workspace" { } ''
    mkdir -p $out
    cp -r --no-preserve=mode ${processor} $out/fujimod
    cp ${engineManifest} $out/fujimod/Cargo.toml
    cp -r ${source} $out/fujimod-replay
  '';
  common = {
    pname = "fujimod-replay";
    version = "0.1.0";
    sourceRoot = "fujimod-replay-workspace/fujimod-replay";
    inherit cargoLock;
    cargoVendorDir = craneLib.vendorCargoDeps { inherit cargoLock; };
    nativeBuildInputs = [ pkgs.cmake pkgs.pkg-config pkgs.jq ];
    dontUseCmakeConfigure = true;
  };
  deps = craneLib.buildDepsOnly (common // {
    dummySrc = workspace (craneLib.mkDummySrc { src = crate; inherit cargoLock; });
    buildPhaseCargoCommand = "cargo build ${cargoFlags}";
    doCheck = false;
  });
in
craneLib.mkCargoDerivation (common // {
  cargoArtifacts = deps;
  doInstallCargoArtifacts = false;
  src = workspace crate;
  buildPhaseCargoCommand = ''
    cargo build ${cargoFlags} --message-format json-render-diagnostics > build-artifacts.json
  '';
  installPhaseCommand = ''
    mkdir -p $out/bin
    jq -r 'select(.reason == "compiler-artifact" and .target.kind == ["bin"]) | .executable' build-artifacts.json \
      | while read -r executable; do cp "$executable" "$out/bin/$(basename "$executable" | tr _ -)"; done
  '';
})
