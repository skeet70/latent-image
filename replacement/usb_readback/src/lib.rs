//! USB1: the owned driver with the memory readback alone, in place of stock's USB.

#![no_std]

use core::ptr::{addr_of_mut, read_volatile, write_volatile};
use core::time::Duration;
use xm1_usb::descriptors::Personality;
use xm1_usb::device::Device;
use xm1_usb::port::{Half, Port, Word};
use xm1_usb::readback::{Abort, Area, Areas, Build, Memory, Window};

type Callback = extern "C" fn();

#[repr(transparent)]
struct Critical(u32);

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
struct Status(i32);

/// A source of stock's interrupt table, `0x0064e918`. This one raises line 84.
#[repr(transparent)]
struct Source(u32);
const CONTROLLER: Source = Source(15);

unsafe extern "C" {
    fn usb_clock_request(clock: u32, user: u32, level: u32) -> Status;
    /// Counts a device timer, so it works with interrupts off.
    fn usb_wait_microseconds(time: u32);
    fn usb_interrupt_acquire(source: Source, handler: Callback, handle: *mut u32) -> Status;
    fn usb_critical_enter() -> Critical;
    fn usb_critical_leave(critical: Critical);
    fn usb_timer_start(milliseconds: u32, repeat: u32, handler: Callback, timer: *mut u32) -> Status;
    fn usb_clean_cache(address: u32, bytes: u32);
    /// 0, or 1 after an abort in a load.
    fn xm1_usb_copy(from: u32, to: *mut u8, bytes: usize) -> u32;
}

/// Core 0's clock in milliseconds.
const NOW: *const u32 = 0x4005_4770 as *const u32;
const TICK_MILLISECONDS: u32 = 10;
#[cfg(not(usb_readback_control_wrong_row))]
const PAST_CACHE: u32 = 0x4000_0000;
/// The guard covers the cached addresses alone.
#[cfg(usb_readback_control_wrong_row)]
const PAST_CACHE: u32 = 0;

const BUILD: Build = Build(u32::from_be_bytes(*b"U1\0\x01"));

/// Without the overlays' window: a read of a part that is not loaded waits for its load.
#[cfg(not(usb_readback_control_wrong_row))]
static AREAS: [Area; 2] = [Area { start: 0, end: 0x0110_0000 }, Area { start: 0x0146_0000, end: 0x2000_0000 }];
/// Holds the window that stock's MPU guards.
#[cfg(usb_readback_control_wrong_row)]
static AREAS: [Area; 1] = [Area { start: 0, end: 0x2000_0000 }];

struct Camera;

impl Port for Camera {
    fn half(&mut self, register: Half) -> u16 {
        unsafe { read_volatile(register.0 as *const u16) }
    }

    fn set_half(&mut self, register: Half, value: u16) {
        unsafe { write_volatile(register.0 as *mut u16, value) }
    }

    fn word(&mut self, register: Word) -> u32 {
        unsafe { read_volatile(register.0 as *const u32) }
    }

    fn set_word(&mut self, register: Word, value: u32) {
        unsafe { write_volatile(register.0 as *mut u32, value) }
    }

    fn wait(&mut self, time: Duration) {
        unsafe { usb_wait_microseconds(time.as_micros() as u32) }
    }

    fn clock(&mut self, on: bool) {
        const CLOCK: u32 = 0x70b;
        const USER: u32 = 30;
        const RUNNING: u32 = 11;
        unsafe { usb_clock_request(CLOCK, USER, if on { RUNNING } else { 0 }) };
    }

    fn clean_cache(&mut self) {
        unsafe { usb_clean_cache(0, 0) }
    }
}

struct PastCache;

impl Memory for PastCache {
    fn copy(&self, window: Window, to: &mut [u8]) -> Result<(), Abort> {
        match unsafe { xm1_usb_copy(window.address() | PAST_CACHE, to.as_mut_ptr(), window.bytes()) } {
            0 => Ok(()),
            _ => Err(Abort),
        }
    }
}

struct Unit {
    device: Device<PastCache>,
    interrupt: u32,
    timer: u32,
}

/// Only inside `with_unit`.
static mut UNIT: Unit = Unit { device: Device::new(Personality::Readback, BUILD, Areas::new(&AREAS), PastCache), interrupt: 0, timer: 0 };

/// The interrupt and the timer's task both come here.
fn with_unit(work: impl FnOnce(&mut Unit)) {
    let critical = unsafe { usb_critical_enter() };
    work(unsafe { &mut *addr_of_mut!(UNIT) });
    unsafe { usb_critical_leave(critical) };
}

/// In place of stock's reset of the controller, `0x00d7b2bc`, which its USB task calls once.
#[unsafe(no_mangle)]
pub extern "C" fn xm1_usb_start() {
    const PERIODIC: u32 = 1;
    const DONE: Status = Status(0);
    with_unit(|unit| {
        if unsafe { usb_interrupt_acquire(CONTROLLER, controller, &mut unit.interrupt) } != DONE
            || unsafe { usb_timer_start(TICK_MILLISECONDS, PERIODIC, tick, &mut unit.timer) } != DONE
        {
            return;
        }
        unit.device.start(&mut Camera);
    });
}

extern "C" fn controller() {
    with_unit(|unit| unit.device.interrupt(&mut Camera));
}

extern "C" fn tick() {
    with_unit(|unit| unit.device.tick(&mut Camera, Duration::from_millis(unsafe { read_volatile(NOW) }.into())));
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    unsafe { core::arch::asm!("udf #0", options(noreturn)) }
}
