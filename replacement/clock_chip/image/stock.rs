use bounded_wait::{camera, until, Timer};
use core::arch::global_asm;
use core::mem::MaybeUninit;
use core::ptr::{read_volatile, write_volatile};
use xm1_clock_chip::calendar::{Counter, DateTime, LAST_YEAR};
use xm1_clock_chip::chip::{Chip, Field, Link, Part, PowerWrite, Silent, Status};
use xm1_clock_chip::ports::{configure, release, Board};
use xm1_clock_chip::start::{start, BootPins, Start};

const SELECT_MICROSECONDS: u32 = 1;
/// Of ten milliseconds, for sixteen bits.
const TRANSFER_TICKS: u32 = 2;
const BOOT_PINS: u32 = 0x400a_0000;
const BOOT_STATUS: u32 = 0x400a_00c0;
const UNKNOWN_DATE: i32 = -255;
#[cfg(sets_clock)]
const NOT_SET: i32 = -255;

extern "C" {
    static mut xm1_clock_chip_state: State;
    fn xm1_clock_chip_serial_open(descriptor: u32, mode: u32, handle: *mut u32) -> i32;
    fn xm1_clock_chip_serial_close(handle: u32) -> i32;
    fn xm1_clock_chip_serial_start(handle: u32, microseconds: u32) -> i32;
    fn xm1_clock_chip_serial_stop(handle: u32) -> i32;
    fn xm1_clock_chip_serial_send(handle: u32, word: u32) -> i32;
    fn xm1_clock_chip_serial_receive(handle: u32, word: *mut u16) -> i32;
    fn xm1_clock_chip_serial_status(handle: u32, words: *mut [u32; 7]) -> i32;
    fn xm1_clock_chip_configuration(item: u32) -> u32;
    fn xm1_clock_chip_mask() -> u32;
    fn xm1_clock_chip_unmask(saved: u32);
    fn xm1_clock_chip_yield(ticks: u32);
    /// `0x6a59b8`, whose first word is the persistence guard's.
    #[cfg(not(sets_clock))]
    fn xm1_clock_chip_guarded_write(field: u32, value: u32, keep: u32) -> i32;
    fn xm1_clock_chip_acknowledge_start();
}

/// Read over USB, but for the kind and the flags.
#[repr(C)]
struct State {
    /// Stock's kind of start plus one, 0 before the first question.
    start: u16,
    most_polls: u16,
    transfers: u32,
    silent: u32,
    /// Counts of the tick timer.
    longest_wait: u32,
    /// Stock's: the start status without bits 2 and 3. The start-up journal keeps it.
    start_status: u32,
    /// Stock's two-wire bus clears them.
    bus_done: [u32; 2],
}
const _: () = assert!(0x89_f814 + core::mem::offset_of!(State, start_status) == 0x89_f824 && 0x89_f814 + core::mem::offset_of!(State, bus_done) == 0x89_f828);

macro_rules! state {
    ($($field:tt)+) => { (&raw mut xm1_clock_chip_state.$($field)+) };
}

struct Tick;
impl Timer for Tick {
    fn count(&mut self) -> u32 { camera::count() }
    fn reload(&mut self) -> u32 { camera::reload() }
}

#[derive(Default)]
struct Serial { handle: u32 }
impl Serial {
    fn transferred(&self) -> bool {
        let mut words = MaybeUninit::<[u32; 7]>::uninit();
        unsafe {
            if xm1_clock_chip_serial_status(self.handle, words.as_mut_ptr()) != 0 { return false; }
            let words = words.assume_init_ref();
            words[3] != 0 && words[1] == 1
        }
    }
}
impl Link for Serial {
    fn open(&mut self, part: Part) -> Result<(), Silent> {
        let (descriptor, mode) = match part {
            Part::Clock => (9, 2),
            Part::Sound => (0, 0),
        };
        if unsafe { xm1_clock_chip_serial_open(descriptor, mode, &mut self.handle) } == 0 { Ok(()) } else { Err(Silent) }
    }
    #[inline(never)]
    fn transfer(&mut self, command: u16) -> Result<u8, Silent> {
        let mut received = 0;
        unsafe {
            xm1_clock_chip_serial_start(self.handle, SELECT_MICROSECONDS);
            xm1_clock_chip_serial_send(self.handle, command.into());
            let done = until(&mut Tick, TRANSFER_TICKS, |_| self.transferred());
            if done.is_ok() { xm1_clock_chip_serial_receive(self.handle, &mut received); }
            let (Ok(waited) | Err(waited)) = done;
            *state!(transfers) += 1;
            *state!(silent) += u32::from(done.is_err());
            *state!(longest_wait) = waited.counts.max(*state!(longest_wait));
            *state!(most_polls) = waited.polls.min(u16::MAX.into()).max((*state!(most_polls)).into()) as u16;
            // Waits without a limit while the serial port is busy.
            xm1_clock_chip_serial_stop(self.handle);
            done.map(|_| received as u8).map_err(|_| Silent)
        }
    }
    fn close(&mut self) { unsafe { xm1_clock_chip_serial_close(self.handle) }; }
}

fn chip() -> Chip<Serial> { Chip(Serial::default()) }

/// 0 without an answer, as stock without a link.
#[no_mangle]
extern "C" fn xm1_clock_chip_read(field: u32) -> u32 { Field::new(field).and_then(|field| chip().field(field).ok()).unwrap_or(0).into() }

/// Behind the guard. A write outside `PowerWrite` is not made, and gets stock's 0 too.
#[no_mangle]
extern "C" fn xm1_clock_chip_write(field: u32, value: u32, keep: u32) -> i32 {
    if let Some(write) = PowerWrite::new(field, value, keep) { let _ = chip().power_write(write); }
    0
}

/// `again` is 0 to keep the first answer.
#[no_mangle]
extern "C" fn xm1_clock_chip_kind(again: u32) -> u32 {
    unsafe {
        if again != 0 || *state!(start) == 0 {
            let word = read_volatile(BOOT_STATUS as *const u32);
            *state!(start_status) = word & 0xf3;
            let status = Status(word as u8);
            xm1_clock_chip_acknowledge_start();
            *state!(start) = 1 + match start(status, BootPins(read_volatile(BOOT_PINS as *const u32))) {
                Start::SetUpChip => 0,
                Start::RunAtOnce => 1,
                Start::Run => 2,
                Start::RunIfHeld => 3,
                Start::SwitchOff => 4,
            };
        }
        u32::from(*state!(start)) - 1
    }
}

/// A part of the date by stock's number. The callers take a year past the last for a clock that has to be set. Without an
/// answer from the chip each part is `NO_ANSWER`, which stock's calendar takes for such a year in the year's place.
#[no_mangle]
extern "C" fn xm1_clock_chip_date_part(part: u32) -> u32 {
    const NO_ANSWER: u32 = 0xff;
    let Ok(seconds) = chip().seconds() else { return NO_ANSWER };
    let fields = match Counter::new(seconds) {
        Some(counter) => date(counter).fields(),
        None => [LAST_YEAR + 1, 0, 0, 0, 0, 0],
    };
    46u32.checked_sub(part).and_then(|index| fields.get(index as usize)).copied().unwrap_or(0).into()
}
#[inline(never)]
fn date(counter: Counter) -> DateTime { counter.into() }

/// # Safety
///
/// `date` is readable.
#[no_mangle]
unsafe extern "C" fn xm1_clock_chip_set_date(date: *const [u8; 6]) -> i32 {
    let Some(counter) = counter(unsafe { &*date }) else { return UNKNOWN_DATE };
    set(counter)
}

/// Not through the guard, which goes on refusing these writes to stock.
#[cfg(sets_clock)]
fn set(counter: Counter) -> i32 { chip().set_clock(counter).map_or(NOT_SET, |()| 0) }
/// The guard refuses them.
#[cfg(not(sets_clock))]
fn set(counter: Counter) -> i32 {
    let [first, second, third, fourth] = counter.seconds().to_le_bytes();
    for (field, value) in [(13, 0), (9, first), (10, second), (11, third), (12, fourth), (13, 1), (14, 0)] {
        unsafe { xm1_clock_chip_guarded_write(field, value.into(), 0) };
    }
    0
}

#[inline(never)]
fn counter(&[year, month, day, hour, minute, second]: &[u8; 6]) -> Option<Counter> {
    DateTime::new(year, month, day, hour, minute, second).map(DateTime::counter)
}

struct Pads;
impl Board for Pads {
    fn configuration(&mut self, item: u32) -> u8 { unsafe { xm1_clock_chip_configuration(item) as u8 } }
    fn write(&mut self, address: u32, value: u32) { unsafe { write_volatile(address as *mut u32, value) } }
    fn clear(&mut self, address: u32, bits: u32) {
        unsafe {
            let saved = xm1_clock_chip_mask();
            self.write(address, read_volatile(address as *const u32) & !bits);
            xm1_clock_chip_unmask(saved);
        }
    }
}
#[no_mangle]
extern "C" fn xm1_clock_chip_set_functions() { configure(&mut Pads) }
#[no_mangle]
extern "C" fn xm1_clock_chip_release_ports() { release(&mut Pads) }

/// Handlers of the two-wire bus's interrupts, and the waits for them.
#[no_mangle]
extern "C" fn xm1_clock_chip_bus_done_0() { unsafe { state!(bus_done[0]).write_volatile(1) } }
#[no_mangle]
extern "C" fn xm1_clock_chip_bus_done_1() { unsafe { state!(bus_done[1]).write_volatile(1) } }
#[no_mangle]
extern "C" fn xm1_clock_chip_wait_bus_0() { unsafe { while state!(bus_done[0]).read_volatile() == 0 { xm1_clock_chip_yield(0) } } }
#[no_mangle]
extern "C" fn xm1_clock_chip_wait_bus_1() { unsafe { while state!(bus_done[1]).read_volatile() == 0 { xm1_clock_chip_yield(0) } } }

// The guard admits three calls by their return addresses. Its branch at 0x6a59b8 comes back to the word after it, with stock's first instruction done.
global_asm!(
    ".arm",
    ".section .text.guard_return,\"ax\",%progbits",
    ".global xm1_clock_chip_guard_return",
    "xm1_clock_chip_guard_return:",
    "pop {{r4, r5, r11, lr}}",
    "b xm1_clock_chip_write",
    ".section .text.configure_ports,\"ax\",%progbits",
    ".global xm1_clock_chip_configure_ports",
    "xm1_clock_chip_configure_ports:",
    "b xm1_clock_chip_set_functions",
    ".section .text.start_kind,\"ax\",%progbits",
    ".global xm1_clock_chip_start_kind",
    "xm1_clock_chip_start_kind:",
    "b xm1_clock_chip_kind",
    ".section .text.acknowledge_start,\"ax\",%progbits",
    ".global xm1_clock_chip_acknowledge_start",
    "xm1_clock_chip_acknowledge_start:",
    "push {{r4, lr}}",
    "mov r0, #7",
    "mov r1, #0",
    "mov r2, #1",
    "bl xm1_clock_chip_guarded_write",
    ".global xm1_clock_chip_acknowledged",
    "xm1_clock_chip_acknowledged:",
    "pop {{r4, pc}}",
    ".section .text.announce_off,\"ax\",%progbits",
    ".global xm1_clock_chip_announce_off",
    "xm1_clock_chip_announce_off:",
    "push {{r4, lr}}",
    "mov r0, #5",
    "mov r1, #0xf0",
    "mov r2, #0",
    "bl xm1_clock_chip_guarded_write",
    ".global xm1_clock_chip_announced",
    "xm1_clock_chip_announced:",
    "mov r0, #0",
    "pop {{r4, pc}}",
    ".section .text.switch_off,\"ax\",%progbits",
    ".global xm1_clock_chip_switch_off",
    "xm1_clock_chip_switch_off:",
    "b xm1_clock_chip_announce_off",
    ".section .text.announce_sleep,\"ax\",%progbits",
    ".global xm1_clock_chip_announce_sleep",
    "xm1_clock_chip_announce_sleep:",
    "push {{r4, lr}}",
    "mov r0, #5",
    "mov r1, #0xf4",
    "mov r2, #0",
    "nop",
    "bl xm1_clock_chip_guarded_write",
    ".global xm1_clock_chip_sleep_announced",
    "xm1_clock_chip_sleep_announced:",
    "pop {{r4, pc}}",
    // Eleven of stock's entries that answer 0.
    ".section .text.answers,\"ax\",%progbits",
    ".global xm1_clock_chip_answers",
    "xm1_clock_chip_answers:",
    ".rept 11",
    "mov r0, #0",
    "bx lr",
    ".fill 4, 4, 0xe7f0def0",
    ".endr",
    ".text",
);
