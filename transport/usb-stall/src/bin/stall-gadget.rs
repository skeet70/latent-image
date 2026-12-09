//! A 04cb:ff80 device on dummy_hcd through raw-gadget, shaped like the camera's
//! ff80 interface (one vendor interface, bulk IN 0x82 and bulk OUT 0x01), that
//! accepts the host's 0x43 vendor control writes and leaves the N-th one
//! without its data and status stages, so the host's request is never given
//! back by the device. Usage: `stall-gadget N`. Linux only; needs the
//! dummy_hcd and raw_gadget modules and root, inside the stall VM.

use std::ffi::{c_int, c_ulong};
use std::fs::OpenOptions;
use std::os::fd::AsRawFd;

extern "C" {
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
}

const fn io(nr: c_ulong) -> c_ulong {
    (b'U' as c_ulong) << 8 | nr
}
const fn iow(nr: c_ulong, size: c_ulong) -> c_ulong {
    1 << 30 | size << 16 | io(nr)
}
const fn ior(nr: c_ulong, size: c_ulong) -> c_ulong {
    2 << 30 | size << 16 | io(nr)
}
const fn iowr(nr: c_ulong, size: c_ulong) -> c_ulong {
    3 << 30 | size << 16 | io(nr)
}

// include/uapi/linux/usb/raw_gadget.h
const INIT: c_ulong = iow(0, 257);
const RUN: c_ulong = io(1);
const EVENT_FETCH: c_ulong = ior(2, 8);
const EP0_WRITE: c_ulong = iow(3, 8);
const EP0_READ: c_ulong = iowr(4, 8);
const EP_ENABLE: c_ulong = iow(5, 9);
const CONFIGURE: c_ulong = io(9);
const VBUS_DRAW: c_ulong = iow(10, 4);
const EP0_STALL: c_ulong = io(12);

const EVENT_CONTROL: u32 = 2;
const SPEED_HIGH: u8 = 3;

/// bcdDevice 0x5a11, which `stall-probe` requires; the camera reports 0x0100.
const DEVICE: [u8; 18] = [18, 1, 0x00, 0x02, 0, 0, 0, 64, 0xcb, 0x04, 0x80, 0xff, 0x11, 0x5a, 0, 0, 0, 1];
const BULK_IN: [u8; 9] = [7, 5, 0x82, 2, 0x00, 0x02, 0, 0, 0];
const BULK_OUT: [u8; 9] = [7, 5, 0x01, 2, 0x00, 0x02, 0, 0, 0];

fn configuration() -> Vec<u8> {
    let mut bytes = vec![9, 2, 32, 0, 1, 1, 0, 0xc0, 50, 9, 4, 0, 0, 2, 0xff, 0, 0, 0];
    bytes.extend_from_slice(&BULK_IN[..7]);
    bytes.extend_from_slice(&BULK_OUT[..7]);
    bytes
}

struct Gadget(std::fs::File);

impl Gadget {
    fn call(&self, request: c_ulong, argument: *mut u8) -> c_int {
        // SAFETY: each request's argument points at a buffer of the size the request names.
        let result = unsafe { ioctl(self.0.as_raw_fd(), request, argument) };
        assert!(result >= 0, "raw-gadget ioctl {request:#x}: {}", std::io::Error::last_os_error());
        result
    }

    /// One `usb_raw_ep_io` header followed by `data`.
    fn ep0(&self, request: c_ulong, data: &[u8]) -> c_int {
        let mut io = Vec::with_capacity(8 + data.len());
        io.extend_from_slice(&0u16.to_ne_bytes());
        io.extend_from_slice(&0u16.to_ne_bytes());
        io.extend_from_slice(&(data.len() as u32).to_ne_bytes());
        io.extend_from_slice(data);
        self.call(request, io.as_mut_ptr())
    }

    fn reply(&self, data: &[u8], length: usize) {
        self.ep0(EP0_WRITE, &data[..data.len().min(length)]);
    }

    fn accept(&self, length: usize) {
        self.ep0(EP0_READ, &vec![0; length]);
    }

    fn stall(&self) {
        self.call(EP0_STALL, std::ptr::null_mut());
    }
}

fn main() {
    let stall_at: usize = std::env::args().nth(1).and_then(|n| n.parse().ok()).expect("usage: stall-gadget N");
    let gadget = Gadget(OpenOptions::new().read(true).write(true).open("/dev/raw-gadget").expect("open /dev/raw-gadget"));
    let mut init = [0u8; 257];
    init[..9].copy_from_slice(b"dummy_udc");
    init[128..139].copy_from_slice(b"dummy_udc.0");
    init[256] = SPEED_HIGH;
    gadget.call(INIT, init.as_mut_ptr());
    gadget.call(RUN, std::ptr::null_mut());
    let mut writes = 0;
    loop {
        let mut event = [0u8; 8 + 64];
        event[4..8].copy_from_slice(&64u32.to_ne_bytes());
        gadget.call(EVENT_FETCH, event.as_mut_ptr());
        if u32::from_ne_bytes(event[..4].try_into().unwrap()) != EVENT_CONTROL {
            continue;
        }
        let setup = &event[8..16];
        let (request_type, request) = (setup[0], setup[1]);
        let value = u16::from_le_bytes([setup[2], setup[3]]);
        let length = usize::from(u16::from_le_bytes([setup[6], setup[7]]));
        match (request_type, request) {
            (0x80, 6) => match value >> 8 {
                1 => gadget.reply(&DEVICE, length),
                2 => gadget.reply(&configuration(), length),
                _ => gadget.stall(),
            },
            (0x80, 0) => gadget.reply(&[0, 0], length),
            (0x00, 9) => {
                for mut endpoint in [BULK_IN, BULK_OUT] {
                    gadget.call(EP_ENABLE, endpoint.as_mut_ptr());
                }
                let mut milliamps = 100u32.to_ne_bytes();
                gadget.call(VBUS_DRAW, milliamps.as_mut_ptr());
                gadget.call(CONFIGURE, std::ptr::null_mut());
                gadget.accept(0);
            }
            (0x01, 11) => gadget.accept(0),
            (0x43, 0) => {
                writes += 1;
                if writes == stall_at {
                    eprintln!("stall-gadget: vendor control write {writes} left without its data and status stages");
                } else {
                    gadget.accept(length);
                    eprintln!("stall-gadget: vendor control write {writes} accepted");
                }
            }
            _ => gadget.stall(),
        }
    }
}
