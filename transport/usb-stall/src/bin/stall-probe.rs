//! Runs the camera transport's USB provider against the stall gadget: lists,
//! opens and claims the one 04cb:ff80 device, then sends `stall-gadget`'s
//! vendor control writes, the 12 bytes of the LW1 D0 request, until one fails,
//! and once more after that. Each line gives the milliseconds since the probe
//! started, the provider's status and the transfer's trace. Before opening
//! anything it refuses a device that is not the VM gadget: one on a bus other
//! than dummy_hcd's, or without the gadget's bcdDevice 0x5a11 (the camera
//! reports 0x0100).

use std::ffi::{c_int, CStr};
use std::path::Path;
use std::time::Instant;

use fuji_usb::{fuji_usb_claim, fuji_usb_field, fuji_usb_init, fuji_usb_list, fuji_usb_load, fuji_usb_open, fuji_usb_path, fuji_usb_trace, fuji_usb_transfer};

const D0: [u8; 12] = [0xd0, 0, 0, 0, 0, 0, 0, 0, 0, 36, 0x07, 0xa1];

/// The sysfs device name of a provider path `BBB:p.p.p`: `B-p.p.p`.
fn sysfs_name(path: &str) -> Option<String> {
    let (bus, ports) = path.split_once(':')?;
    Some(format!("{}-{ports}", bus.parse::<u16>().ok()?))
}

/// Admits only the VM gadget: its host controller is a dummy_hcd device and
/// its bcdDevice is 0x5a11.
fn admitted(controller: &Path, bcd_device: &str) -> Result<(), String> {
    let on_dummy_hcd = controller.components().any(|part| part.as_os_str().to_string_lossy().starts_with("dummy_hcd."));
    if !on_dummy_hcd {
        return Err(format!("refused: {} is not a dummy_hcd bus", controller.display()));
    }
    if bcd_device.trim() != "5a11" {
        return Err(format!("refused: bcdDevice {} is not the stall gadget's 5a11", bcd_device.trim()));
    }
    Ok(())
}

fn require_gadget(path: &str) {
    let name = sysfs_name(path).unwrap_or_else(|| panic!("refused: unparsable device path {path}"));
    let bus = name.split_once('-').map_or(name.as_str(), |(bus, _)| bus);
    let controller = std::fs::canonicalize(format!("/sys/bus/usb/devices/usb{bus}")).expect("the device's bus in sysfs");
    let bcd_device = std::fs::read_to_string(format!("/sys/bus/usb/devices/{name}/bcdDevice")).expect("the device's bcdDevice in sysfs");
    if let Err(refusal) = admitted(&controller, &bcd_device) {
        eprintln!("stall-probe: {refusal}; nothing opened");
        std::process::exit(2);
    }
}

fn main() {
    let start = Instant::now();
    let at = || start.elapsed().as_millis();
    assert_eq!(fuji_usb_load(), 0);
    assert_eq!(fuji_usb_init(), 0);
    let count = fuji_usb_list();
    let path = (0..count)
        .find(|&index| fuji_usb_field(index, 0) == 0x04cb && fuji_usb_field(index, 1) == 0xff80)
        .map(|index| {
            // SAFETY: the provider returns a NUL-terminated path valid until the next listing.
            unsafe { CStr::from_ptr(fuji_usb_path(index)) }.to_owned()
        })
        .expect("one listed 04cb:ff80 device");
    require_gadget(&path.to_string_lossy());
    // SAFETY: a NUL-terminated path.
    assert_eq!(unsafe { fuji_usb_open(path.as_ptr()) }, 0, "open");
    assert_eq!(fuji_usb_claim(), 0, "claim");
    println!("{} ms: claimed {}", at(), path.to_string_lossy());
    let mut failed = false;
    for write in 1.. {
        let mut bytes = D0;
        let mut transferred: c_int = 0;
        let before = at();
        // SAFETY: 12 writable bytes and a writable count.
        let status = unsafe { fuji_usb_transfer(0, 0, bytes.as_mut_ptr(), 12, 5000, &mut transferred) };
        let mut trace = vec![0u8; 8192];
        // SAFETY: 8192 writable bytes.
        let length = unsafe { fuji_usb_trace(trace.as_mut_ptr(), 8192) };
        trace.truncate(length as usize);
        println!(
            "{} ms: control write {write} began at {before} ms: status {status} count {transferred}\n{}",
            at(),
            String::from_utf8_lossy(&trace)
        );
        if failed {
            break;
        }
        failed = status != 0;
    }
    println!("{} ms: exiting with the provider's device still open", at());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_paths_name_their_sysfs_device() {
        assert_eq!(sysfs_name("005:2").as_deref(), Some("5-2"));
        assert_eq!(sysfs_name("001:2.3").as_deref(), Some("1-2.3"));
        assert_eq!(sysfs_name("bus"), None);
    }

    /// Body B as this host lists it: xHCI at 0000:12:00.4, bcdDevice 1.00.
    #[test]
    fn a_real_camera_is_refused() {
        let xhci = Path::new("/sys/devices/pci0000:00/0000:00:08.1/0000:12:00.4/usb5");
        assert!(admitted(xhci, "0100\n").is_err());
        assert!(admitted(xhci, "5a11\n").is_err());
        assert!(admitted(Path::new("/sys/devices/platform/dummy_hcd.0/usb5"), "0100\n").is_err());
    }

    #[test]
    fn the_vm_gadget_is_admitted() {
        assert_eq!(admitted(Path::new("/sys/devices/platform/dummy_hcd.0/usb5"), "5a11\n"), Ok(()));
    }
}
