# A QEMU VM whose kernel (the pinned nixpkgs kernel, which builds dummy_hcd and
# raw_gadget) runs the stall gadget and the provider's stall probe, captures
# the gadget's bus with usbmon, prints the results between STALL markers on
# its serial console and powers off. It needs /dev/kvm and no host privilege.
# Build with `nix-build transport/usb-stall/vm.nix`, then run
# `result/bin/run-fuji-usb-stall-vm -nographic`.
let
  pkgs = import ../../build-support/nixpkgs.nix { config = { }; overlays = [ ]; };
  stall = pkgs.rustPlatform.buildRustPackage {
    pname = "fuji-usb-stall";
    version = "0.1.0";
    src = builtins.path {
      path = ../.;
      name = "fuji-usb-stall-source";
      filter = path: type:
        let relative = pkgs.lib.removePrefix (toString ../. + "/") (toString path);
        in builtins.baseNameOf path != "target"
          && builtins.any (root: relative == root || pkgs.lib.hasPrefix (root + "/") relative) [ "usb" "usb-stall" ];
    };
    cargoRoot = "usb-stall";
    buildAndTestSubdir = "usb-stall";
    cargoLock.lockFile = ./Cargo.lock;
  };
  vm = import (pkgs.path + "/nixos/lib/eval-config.nix") {
    system = "x86_64-linux";
    modules = [
      (pkgs.path + "/nixos/modules/virtualisation/qemu-vm.nix")
      {
        system.name = "fuji-usb-stall";
        system.stateVersion = "25.11";
        networking.hostName = "fuji-usb-stall";
        boot.kernelModules = [ "dummy_hcd" "raw_gadget" "usbmon" ];
        boot.initrd.systemd.enable = false;
        boot.kernelParams = [ "systemd.log_target=console" "systemd.journald.forward_to_console=1" ];
        virtualisation = {
          graphics = false;
          memorySize = 1024;
          diskImage = null;
          # The host's unprivileged virtiofsd fails here, and a broken share
          # stops the guest's systemd, so the guest shares nothing.
          useNixStoreImage = true;
          sharedDirectories = pkgs.lib.mkForce { };
        };
        systemd.services.fuji-usb-stall = {
          wantedBy = [ "multi-user.target" ];
          after = [ "multi-user.target" ];
          serviceConfig = {
            Type = "oneshot";
            StandardOutput = "journal+console";
            StandardError = "journal+console";
          };
          path = [ stall pkgs.tcpdump pkgs.coreutils pkgs.gnugrep pkgs.kmod pkgs.systemd pkgs.util-linux ];
          # Results go to the serial console between markers.
          script = ''
            set -u
            trap 'systemctl poweroff' EXIT
            mkdir -p /tmp/stall && cd /tmp/stall
            echo "STALL-BEGIN kernel $(uname -r)"
            stall-gadget 2 >gadget.log 2>&1 &
            for _ in $(seq 100); do grep -qlx 04cb /sys/bus/usb/devices/*/idVendor 2>/dev/null && break; sleep 0.1; done
            device=$(dirname "$(grep -lx 04cb /sys/bus/usb/devices/*/idVendor)")
            bus=$(<"$device/busnum"); devnum=$(<"$device/devnum")
            echo "STALL device $device bus $bus devnum $devnum"
            tcpdump -i "usbmon$bus" -s 128 -U -w usbmon.pcap "link[11] = $devnum" 2>tcpdump.log &
            capture=$!
            sleep 1
            start=$(date +%s%N)
            timeout 120 stall-probe >probe.txt 2>&1
            status=$?
            echo "probe exit $status after $(( ($(date +%s%N) - start) / 1000000 )) ms" >>probe.txt
            sleep 1
            kill -INT "$capture"; wait "$capture"
            tcpdump -r usbmon.pcap -nn -tt -v >usbmon.txt 2>&1
            dmesg >dmesg.txt
            for file in probe.txt gadget.log usbmon.txt dmesg.txt; do
              echo "STALL-FILE $file"
              sed 's/^/| /' "$file"
            done
            echo "STALL-PCAP"
            base64 usbmon.pcap
            echo "STALL-END"
          '';
        };
      }
    ];
  };
in
vm.config.system.build.vm
