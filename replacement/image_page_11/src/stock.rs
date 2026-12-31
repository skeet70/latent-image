use crate::block::{self, Device, Register};
use bounded_wait::{camera, Timer};
use core::cell::UnsafeCell;
use core::ptr::{read_volatile, write_volatile};
use image_blocks::{Telemetry, Waiting};

const REGISTERS: u32 = 0xfff1_1000;

#[repr(transparent)]
struct Shared(UnsafeCell<Telemetry>);
// SAFETY: only Task 47 calls the entries.
unsafe impl Sync for Shared {}
/// In stock's place for its copy of the tables, where the image holds zeros. Read whole over USB.
#[used]
static TELEMETRY: Shared = Shared(UnsafeCell::new(Telemetry::new()));

struct Camera;
impl Device for Camera {
    fn read(&mut self, register: Register) -> u32 { unsafe { read_volatile((REGISTERS + register.offset()) as *const u32) } }
    fn write(&mut self, register: Register, value: u32) { unsafe { write_volatile((REGISTERS + register.offset()) as *mut u32, value) } }
}
impl Timer for Camera {
    fn count(&mut self) -> u32 { camera::count() }
    fn reload(&mut self) -> u32 { camera::reload() }
}
impl Waiting for Camera {
    fn note(&mut self, act: impl FnOnce(&mut Telemetry)) { act(unsafe { &mut *TELEMETRY.0.get() }) }
}

#[no_mangle]
extern "C" fn xm1_image_page_11_prepare() { block::prepare(&mut Camera); }
/// Stock's caller passes two selections, which are the same for each of its fourteen readouts.
#[no_mangle]
extern "C" fn xm1_image_page_11_configure() { block::configure(&mut Camera); }
#[no_mangle]
extern "C" fn xm1_image_page_11_start() { block::start(&mut Camera); }
#[no_mangle]
extern "C" fn xm1_image_page_11_stop() { block::stop(&mut Camera); }
#[no_mangle]
extern "C" fn xm1_image_page_11_reset() {
    // A lost reset is counted; no caller has a use for it.
    let _ = block::reset(&mut Camera);
}
