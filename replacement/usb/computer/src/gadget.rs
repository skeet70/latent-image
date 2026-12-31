//! `/dev/raw-gadget`, `include/uapi/linux/usb/raw_gadget.h`.

use std::ffi::{c_int, c_ulong, c_void};
use std::fs::OpenOptions;
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

unsafe extern "C" {
    fn ioctl(file: c_int, request: c_ulong, ...) -> c_int;
    fn signal(number: c_int, handler: extern "C" fn(c_int)) -> *mut c_void;
    fn pthread_self() -> c_ulong;
    fn pthread_kill(thread: c_ulong, number: c_int) -> c_int;
}

const fn request(direction: c_ulong, number: c_ulong, bytes: c_ulong) -> c_ulong {
    direction << 30 | bytes << 16 | (b'U' as c_ulong) << 8 | number
}
const INIT: c_ulong = request(1, 0, 257);
const RUN: c_ulong = request(0, 1, 0);
const EVENT_FETCH: c_ulong = request(2, 2, 8);
const CONTROL_WRITE: c_ulong = request(1, 3, 8);
const CONTROL_READ: c_ulong = request(3, 4, 8);
const ENABLE: c_ulong = request(1, 5, 9);
const WRITE: c_ulong = request(1, 7, 8);
const READ: c_ulong = request(3, 8, 8);
const CONFIGURE: c_ulong = request(0, 9, 0);
const DRAW: c_ulong = request(1, 10, 4);
const CONTROL_STALL: c_ulong = request(0, 12, 0);
const SET_HALT: c_ulong = request(1, 13, 4);

const HIGH_SPEED: u8 = 3;
/// What one call can carry.
const MOST: usize = 4096;
const ZERO: u16 = 1;
const BREAK: c_int = 10;

pub enum Event {
    Control([u8; 8]),
    /// A reset, or the cable is out.
    Gone,
    Other,
}

pub struct Gadget {
    file: std::fs::File,
    /// The kernel's numbers of the endpoints: from the host, to the host.
    bulk: OnceLock<[u16; 2]>,
    sender: AtomicU64,
    sending: AtomicBool,
    stopping: AtomicBool,
}

extern "C" fn woken(_: c_int) {}

impl Gadget {
    pub fn new() -> Self {
        let file = OpenOptions::new().read(true).write(true).open("/dev/raw-gadget").expect("/dev/raw-gadget opens");
        let gadget = Self { file, bulk: OnceLock::new(), sender: AtomicU64::new(0), sending: AtomicBool::new(false), stopping: AtomicBool::new(false) };
        let mut start = [0u8; 257];
        start[..9].copy_from_slice(b"dummy_udc");
        start[128..139].copy_from_slice(b"dummy_udc.0");
        start[256] = HIGH_SPEED;
        gadget.call(INIT, start.as_mut_ptr());
        gadget.call(RUN, std::ptr::null_mut());
        gadget
    }

    fn try_call(&self, request: c_ulong, argument: *mut u8) -> Result<c_int, i32> {
        // SAFETY: a request's argument is a number, or points to as many bytes as the request names.
        let result = unsafe { ioctl(self.file.as_raw_fd(), request, argument) };
        if result < 0 { Err(std::io::Error::last_os_error().raw_os_error().unwrap()) } else { Ok(result) }
    }

    fn call(&self, request: c_ulong, argument: *mut u8) -> c_int {
        self.try_call(request, argument).unwrap_or_else(|error| panic!("raw-gadget request {request:#x}: error {error}"))
    }

    pub fn event(&self) -> Event {
        let mut event = [0u8; 8 + 64];
        event[4..8].copy_from_slice(&64u32.to_ne_bytes());
        self.call(EVENT_FETCH, event.as_mut_ptr());
        match u32::from_ne_bytes(event[..4].try_into().unwrap()) {
            2 => Event::Control(event[8..16].try_into().unwrap()),
            5 | 6 => Event::Gone,
            _ => Event::Other,
        }
    }

    fn block(endpoint: u16, flags: u16, data: &[u8]) -> Vec<u8> {
        [&endpoint.to_ne_bytes()[..], &flags.to_ne_bytes(), &(data.len() as u32).to_ne_bytes(), data].concat()
    }

    pub fn reply(&self, data: &[u8]) {
        // The computer may have given up.
        let _ = self.try_call(CONTROL_WRITE, Self::block(0, 0, data).as_mut_ptr());
    }

    pub fn accept(&self, length: usize) -> Vec<u8> {
        let mut block = Self::block(0, 0, &vec![0; length]);
        let _ = self.try_call(CONTROL_READ, block.as_mut_ptr());
        block.split_off(8)
    }

    pub fn refuse(&self) {
        let _ = self.try_call(CONTROL_STALL, std::ptr::null_mut());
    }

    /// From the host, to the host and the notices, seven bytes each.
    pub fn enable(&self, endpoints: &[u8]) {
        let numbers: Vec<u16> = endpoints.chunks_exact(7).map(|endpoint| {
            let mut described = [0u8; 9];
            described[..7].copy_from_slice(endpoint);
            self.call(ENABLE, described.as_mut_ptr()) as u16
        }).collect();
        self.bulk.set([numbers[0], numbers[1]]).unwrap();
    }

    pub fn configured(&self) {
        let _ = self.try_call(DRAW, std::ptr::without_provenance_mut(50));
        let _ = self.try_call(CONFIGURE, std::ptr::null_mut());
    }

    pub fn this_thread_sends(&self) {
        // SAFETY: the handler does nothing; the signal only ends a call.
        unsafe {
            signal(BREAK, woken);
            self.sender.store(pthread_self(), Ordering::SeqCst);
        }
    }

    pub fn start_sending(&self) {
        self.sending.store(true, Ordering::SeqCst);
    }

    pub fn sending_is_over(&self) {
        self.sending.store(false, Ordering::SeqCst);
    }

    pub fn stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    /// Returns when the sending thread has let go of its transfer.
    pub fn stop_sending(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        while self.sending.load(Ordering::SeqCst) {
            // The first signal can come just before the call that it has to end.
            let sender = self.sender.load(Ordering::SeqCst);
            if sender != 0 {
                // SAFETY: the thread lives as long as the program.
                unsafe { pthread_kill(sender, BREAK) };
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        self.stopping.store(false, Ordering::SeqCst);
    }

    /// One packet from the host.
    pub fn take(&self, packet: &mut [u8]) -> Option<usize> {
        let mut block = Self::block(self.bulk.get().unwrap()[0], 0, packet);
        match self.try_call(READ, block.as_mut_ptr()) {
            Ok(count) => {
                packet.copy_from_slice(&block[8..]);
                Some(count as usize)
            }
            Err(error) => {
                eprintln!("camera: no packet, error {error}");
                std::thread::sleep(Duration::from_millis(20));
                None
            }
        }
    }

    /// `None`: broken off.
    pub fn give(&self, data: &[u8], empty_packet: bool) -> Option<()> {
        let mut parts = data.chunks(MOST).peekable();
        while let Some(part) = parts.next() {
            if self.stopping() {
                return None;
            }
            let last = parts.peek().is_none();
            let mut block = Self::block(self.bulk.get().unwrap()[1], if last && empty_packet { ZERO } else { 0 }, part);
            self.try_call(WRITE, block.as_mut_ptr()).ok()?;
        }
        Some(())
    }

    /// Both bulk endpoints. This kernel ends the halt itself when the computer asks for it.
    pub fn halt(&self) {
        for number in self.bulk.get().unwrap() {
            if let Err(error) = self.try_call(SET_HALT, std::ptr::without_provenance_mut(usize::from(*number))) {
                eprintln!("camera: endpoint {number} not halted, error {error}");
            }
        }
    }
}
