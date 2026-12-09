//! Runs the camera transport's USB provider against the stall gadget: lists,
//! opens and claims the one 04cb:ff80 device, then sends `stall-gadget`'s
//! vendor control writes, the 12 bytes of the LW1 D0 request, until one fails,
//! and once more after that. Each line gives the milliseconds since the probe
//! started, the provider's status and the transfer's trace.

use std::ffi::{c_int, CStr};
use std::time::Instant;

use fuji_usb::{fuji_usb_claim, fuji_usb_field, fuji_usb_init, fuji_usb_list, fuji_usb_load, fuji_usb_open, fuji_usb_path, fuji_usb_trace, fuji_usb_transfer};

const D0: [u8; 12] = [0xd0, 0, 0, 0, 0, 0, 0, 0, 0, 36, 0x07, 0xa1];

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
