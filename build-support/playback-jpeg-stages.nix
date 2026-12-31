{ pkgs ? import ./nixpkgs.nix { config = {}; overlays = []; }
, fujimod ? import ./fujimod.nix { inherit pkgs; }
}:
# Compile only the pinned safe JPEG backend and the actual pixel arithmetic
# from the pinned FujiMod decoder. No engine, adapter, SDK or checkpoint build.
let
  lock = builtins.fromTOML (builtins.readFile "${fujimod.src}/Cargo.lock");
  version = name: (builtins.head (builtins.filter (p: p.name == name) lock.package)).version;
  source = name: "${fujimod.cargoDeps}/source-registry-0/${name}-${version name}/src/lib.rs";
  decoder = "${fujimod.src}/crates/emulator-exr2-codecs/src/jpeg/decoder.rs";
in pkgs.runCommand "playback-jpeg-stages" { nativeBuildInputs = [ fujimod.toolchain ]; } ''
  mkdir -p "$out/bin"
  rustc --edition=2021 --crate-type=rlib --crate-name=zune_core --cfg 'feature="std"' -O ${source "zune-core"}
  rustc --edition=2021 --crate-type=rlib --crate-name=zune_jpeg --cfg 'feature="std"' -O \
    --extern zune_core=libzune_core.rlib -L . ${source "zune-jpeg"}
  # Extract the unchanged pure stage, not an independent reimplementation of
  # it. This diagnostic is tied to the source pin; a structural change must
  # update these boundaries (or expose the upstream pure stage directly).
  awk '/^fn rgb_pixel\(/ { active=1; found=1 } /^impl Decoder/ { active=0; end=1 } active { print } END { if (!found || !end) exit 1 }' ${decoder} > decoder_pixels.rs
  echo 'fn pack(rgb: &[u8], sw: usize, sh: usize, shift: usize) -> Result<Vec<u8>, String> {' >> decoder_pixels.rs
  awk '/let \(w, h\) = \(sw >> shift/ { active=1; found=1 } active { print } /let written = row_bytes \* rows;/ { if (active) { end=1; exit } } END { if (!found || !end) exit 1 }' ${decoder} |
    sed 's/return self.refuse(cx, DAMAGED);/return Err("JPEG decode dimensions are unsupported".into());/' >> decoder_pixels.rs
  echo 'let mut pixels = vec![0; written];' >> decoder_pixels.rs
  awk '/let factor = 1usize << shift;/ { active=1; found=1 } active && /decoded\.map_err/ { end=1; exit } active { print } END { if (!found || !end) exit 1 }' ${decoder} >> decoder_pixels.rs
  echo 'Ok(pixels) }' >> decoder_pixels.rs
  cp ${../emulation/PlaybackJpegStages.rs} main.rs
  rustc --edition=2021 -O --extern zune_core=libzune_core.rlib --extern zune_jpeg=libzune_jpeg.rlib -L . -o "$out/bin/playback-jpeg-stages" main.rs
''
