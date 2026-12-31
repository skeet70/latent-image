# A QEMU VM in which gphoto2, or with `--arg desktop true` KDE's file manager, copies from the owned picture transfer session, behind a software USB device
# (dummy_hcd and raw_gadget). It prints one line per check and powers off. It needs /dev/kvm and no host privilege.
# `nix-build replacement/usb/computer/vm.nix`, then `result/bin/run-xm1-usb-computer-vm -nographic`.
{ desktop ? false }:
let
  pkgs = import ../../../build-support/nixpkgs.nix { config = { }; overlays = [ ]; };
  camera = pkgs.rustPlatform.buildRustPackage {
    pname = "xm1-usb-computer";
    version = "0.1.0";
    src = builtins.path {
      path = ../.;
      name = "xm1-usb-source";
      filter = path: type:
        let relative = pkgs.lib.removePrefix (toString ../. + "/") (toString path);
        in builtins.baseNameOf path != "target"
          && builtins.any (root: relative == root || pkgs.lib.hasPrefix (root + "/") relative) [ "src" "computer" ];
    };
    cargoRoot = "computer";
    buildAndTestSubdir = "computer";
    cargoLock.lockFile = ./Cargo.lock;
    doCheck = false;
  };
  desktopCheck = pkgs.writeShellScript "desktop-check" ''
    export HOME=/tmp/home XDG_RUNTIME_DIR=/tmp/run DISPLAY=:7; mkdir -p "$HOME" run shown; chmod 700 run
    Xvfb :7 -screen 0 1280x800x24 > xvfb.log 2>&1 &
    udevadm settle
    k() { timeout 60 kioclient --noninteractive "$@"; }
    dbus-run-session -- bash -c '
      '"$(declare -f say k)"'
      k ls camera:/ > cameras.log 2>&1; say cameras "$(tr "\n" "|" < cameras.log)"
      camera="camera:/$(grep -m1 -i fuji cameras.log)"
      k ls "$camera/store_00010001/DCIM/100_FUJI" > files.log 2>&1; say files "$(tr "\n" "|" < files.log)"
      mkdir -p copied; for folder in 100_FUJI 101_FUJI; do k copy "$camera/store_00010001/DCIM/$folder" "file:///tmp/copied/" >> kopy.log 2>&1; done
      say copied "$(cd card && find . -name "DSCF*" | while read -r f; do cmp -s "$f" "../copied/$f" && echo equal; done | wc -l) of $(find card -name "DSCF*" | wc -l) files equal, $(tail -n 1 kopy.log)"
      k remove "$camera/store_00010001/DCIM/100_FUJI/DSCF0001.MOV" > remove.log 2>&1; say remove "exit $?, $(tail -n 2 remove.log | tr "\n" " "), $(find card -name "DSCF*" | wc -l) files left"
      dolphin "$camera/store_00010001/DCIM/101_FUJI" > dolphin.log 2>&1 &
      sleep 25; import -window root shown/dolphin.png; say dolphin "$(tail -n 2 dolphin.log | tr "\n" " ")"
      kill %1'
    echo PICTURE; base64 -w 76 shown/dolphin.png; echo PICTURE-END
    echo CAMERA-LOG; tail -n 25 camera.log
  '';
  check = pkgs.writeShellScript "check" ''
    set -u
    cd /tmp; mkdir -p card/100_FUJI card/101_FUJI
    bytes() { dd if=/dev/urandom of="card/$1" bs="$2" count=1 iflag=fullblock status=none; }
    # With the 12 bytes in front: a packet, a packet and one byte, two packets; then around a piece of 1 MiB.
    bytes 100_FUJI/DSCF0001.MOV 500; bytes 100_FUJI/DSCF0002.MOV 501; bytes 100_FUJI/DSCF0003.MOV 1012
    bytes 100_FUJI/DSCF0004.MOV 1; bytes 100_FUJI/DSCF0005.MOV 512
    bytes 100_FUJI/DSCF0006.MOV 1049076; bytes 100_FUJI/DSCF0007.MOV 1048576
    bytes 100_FUJI/DSCF0008.RAF 25892864
    printf '\xff\xd8\xff\xdbsmall picture\xff\xd9' > small
    # An EXIF part whose second directory names the 19 bytes at 56.
    { printf '\xff\xd8\xff\xe1\x00\x53Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x04\0\x01\0\0\0\x01\0\0\0\x1a\0\0\0\x02\0\x01\x02\x04\0\x01\0\0\0\x38\0\0\0\x02\x02\x04\0\x01\0\0\0\x13\0\0\0\0\0\0\0'; cat small; dd if=/dev/urandom bs=5000000 count=1 iflag=fullblock status=none; } > card/101_FUJI/DSCF0009.JPG
    bytes 101_FUJI/FAIL0010.MOV 5000000
    total=$(find card -name 'DSCF*' | wc -l)
    software-camera card > camera.log 2>&1 &
    for _ in $(seq 100); do grep -qlx 04cb /sys/bus/usb/devices/*/idVendor 2>/dev/null && break; sleep 0.1; done
    say() { echo "CHECK $1: $2"; }
    if [ -n "${pkgs.lib.optionalString desktop "desktop"}" ]; then . ${desktopCheck}; echo CHECK-END; exit; fi
    same() { local ok=0; while read -r f; do cmp -s "$f" "$1/$(basename "$f")" && ok=$((ok + 1)); done < <(find card -name 'DSCF*'); echo "$ok of $total files equal"; }
    g() { timeout 120 gphoto2 "$@"; }
    fetch() {
      local start; start=$(date +%s%N)
      mkdir "$1"; (cd "$1" && for folder in 100_FUJI 101_FUJI; do g --folder /store_00010001/DCIM/$folder --get-file 1-$(find ../card/$folder -name 'DSCF*' | wc -l); done > ../"$1".log 2>&1)
      say "$1" "$(same "$1"), $((($(date +%s%N) - start) / 1000000)) ms"
    }
    # interrupt SIGNAL FOLDER: gphoto2 gets SIGNAL after 4 MiB of the largest file.
    interrupt() {
      local seen; seen=$(grep -c 101b camera.log)
      mkdir "$2"
      (cd "$2" && exec env --default-signal=INT gphoto2 --debug --debug-logfile=../"$2".debug --folder /store_00010001/DCIM/100_FUJI --get-file 8 > ../"$2".log 2>&1) &
      local program=$!
      for _ in $(seq 2000); do [ "$(grep -c 101b camera.log)" -gt $((seen + 4)) ] && break; sleep 0.005; done
      echo "test: $1" >> camera.log
      kill -s "$1" "$program"; wait "$program"
      echo "exit $?, $(find "$2" -type f -size +25000000c | wc -l) whole files"
    }
    say seen "$(g --auto-detect | tail -n +3)"
    g --summary > summary.txt 2>&1; say summary "exit $?, $(grep -E 'Model|Version|Vendor Ext' summary.txt | tr '\n' ' ')"
    say list "$(g --list-files 2>&1 | grep -cE '^#[0-9]+ +DSCF') of $total files"
    fetch copy
    mkdir thumb; (cd thumb && g --folder /store_00010001/DCIM/101_FUJI --get-thumbnail 1 > ../thumb.log 2>&1); say thumbnail "$(cmp -s small thumb/* && echo equal || { echo differs; tail -n 3 thumb.log; })"
    g --debug --debug-logfile=delete.debug --folder /store_00010001/DCIM/100_FUJI --delete-file 1 > delete.log 2>&1; say delete "exit $?, $(grep -v '^$' delete.log | head -n 3 | tr '\n' ' '), $(find card -name 'DSCF*' | wc -l) of $total files left"
    g --folder /store_00010001/DCIM/100_FUJI --upload-file small > upload.log 2>&1; say upload "exit $?, $(tail -n 1 upload.log)"
    g --capture-image > capture.log 2>&1; say capture "exit $?, $(grep -m1 -i error capture.log)"
    say broken-off "$(interrupt INT cut)"
    fetch after-it
    say killed "$(interrupt KILL kill)"
    fetch after-a-kill
    start=$(date +%s%N); mkdir failing; (cd failing && g --folder /store_00010001/DCIM/101_FUJI --get-file 2 > ../failing.log 2>&1); say card-fails "exit $?, $(find failing -type f | wc -l) files, $((($(date +%s%N) - start) / 1000000)) ms"
    fetch after-the-card
    say card "$(find card -name 'DSCF*' | wc -l) of $total files left"
    echo DELETE-LOG; cat delete.log; grep -iE 'delet|support|0x100b|200e|error' delete.debug | head -n 20
    echo CAMERA-LOG; grep -vE '10(07|08|04|1b)$' camera.log
    dmesg | grep -iE 'usb|gadget' | tail -n 15
    echo CHECK-END
  '';
  vm = import (pkgs.path + "/nixos/lib/eval-config.nix") {
    system = "x86_64-linux";
    modules = [
      (pkgs.path + "/nixos/modules/virtualisation/qemu-vm.nix")
      {
        system.name = "xm1-usb-computer";
        system.stateVersion = "25.11";
        networking.hostName = "xm1-usb-computer";
        boot.kernelModules = [ "dummy_hcd" "raw_gadget" ];
        boot.initrd.systemd.enable = false;
        boot.kernelParams = [ "systemd.log_target=console" "systemd.journald.forward_to_console=1" ];
        virtualisation = {
          graphics = false;
          memorySize = 2048;
          diskImage = null;
          useNixStoreImage = true;
          sharedDirectories = pkgs.lib.mkForce { };
        };
        environment.systemPackages = pkgs.lib.optionals desktop (with pkgs.kdePackages; [ kamera kde-cli-tools kio kio-extras dolphin qtimageformats breeze-icons ]);
        qt.enable = desktop;
        fonts.packages = pkgs.lib.optionals desktop [ pkgs.dejavu_fonts ];
        systemd.services.xm1-usb-computer = {
          environment = pkgs.lib.optionalAttrs desktop {
            QT_PLUGIN_PATH = "/run/current-system/sw/lib/qt-6/plugins";
            XDG_DATA_DIRS = "/run/current-system/sw/share";
            XDG_CONFIG_DIRS = "/run/current-system/sw/etc/xdg";
          };
          wantedBy = [ "multi-user.target" ];
          after = [ "multi-user.target" ];
          serviceConfig = {
            Type = "oneshot";
            StandardOutput = "journal+console";
            StandardError = "journal+console";
          };
          path = pkgs.lib.optionals desktop [ "/run/current-system/sw" pkgs.xorg.xorgserver pkgs.imagemagick pkgs.dbus ] ++ [ camera pkgs.gphoto2 pkgs.coreutils pkgs.gnugrep pkgs.findutils pkgs.diffutils pkgs.util-linux pkgs.systemd ];
          script = ''
            trap 'systemctl poweroff' EXIT
            ${check}
          '';
        };
      }
    ];
  };
in
vm.config.system.build.vm
