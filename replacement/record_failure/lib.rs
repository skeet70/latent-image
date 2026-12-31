//! Failure reporting for the stock first boot record and, with `xm1_started`, loader A's start (KD5a): blinks the green
//! lamp with the failure's code until the POWER switch stays off.

#![cfg_attr(not(test), no_std)]

#[cfg(xm1_started)]
#[path = "../trace/wire/src/lib.rs"]
#[allow(dead_code)]
mod wire;

#[cfg(test)]
mod tests;

#[cfg(xm1_started)]
#[path = "../witness/src/channel.rs"]
#[allow(dead_code)]
mod channel;

#[cfg(xm1_started)]
use wire::witness_progress;

const TIMER: u32 = 0xfff9_1000;
#[cfg(xm1_started)]
const TIMER_RELOAD: u32 = TIMER + 4;
#[cfg(xm1_started)]
/// Its prescale in bits 4 to 6: `BOOT_PRESCALE` from the boot records, 2 from the tick start. One less doubles the rate.
const TIMER_CONTROL: u32 = TIMER + 8;
#[cfg(xm1_started)]
const BOOT_PRESCALE: u32 = 6;
const LAMP_PAD: u32 = 0xfff8_93c0;
/// Holds `PEER_PENDING` until core 1 finishes its record, its last use of the serial link.
const PEER_CELL: u32 = 0x4002_0004;
const PEER_PENDING: u32 = 0x22b;
#[cfg(xm1_started)]
const PEER_FAULTS: u32 = witness_progress::ALIAS | witness_progress::FAULTS_B;

/// The witness's fault frame of an exception in a boot record: core 0's, then core 1's. Erased space until then.
#[cfg(xm1_started)]
const RECORD_FAULTS: [u32; 2] = [0x4000_6fe0, 0x4000_6ff0];
/// `code::MARKER` of the witness's page, and the bits above `code::CORE1`, which a record's code word leaves clear.
#[cfg(xm1_started)]
const FAULT_MARKER: u32 = 1 << 11;
#[cfg(xm1_started)]
const FAULT_CLEAR: u32 = !0x1fff;
#[cfg(xm1_started)]
const FRAME_HALF_BIT: u32 = milliseconds(100);

/// Pad writes carry a write mask in the upper half. Pin 2 low lights the lamp.
const LAMP_LIT: u32 = 0x0004_0000;
const LAMP_DARK: u32 = 0x0004_0004;

/// In counts at the boot records' prescale.
const fn milliseconds(count: u32) -> u32 {
    count * 375 / 2
}

const PEER_LIMIT: u32 = milliseconds(2000);
const BLINK_HALF: u32 = milliseconds(250);
const CODE_GAP: u32 = milliseconds(1500);
const SWITCH_POLL: u32 = milliseconds(100);
/// Longer than one off period of the 0.75-second switch toggling that enters SD boot.
const SWITCH_OFF_HOLD: u32 = milliseconds(2000);
const SERIAL_LIMIT: u32 = milliseconds(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Failure {
    NandSetup = 1,
    BlockScan = 2,
    Trailer = 3,
    ImageStep = 4,
    PeerMissing = 5,
    #[cfg(xm1_started)]
    MeetingMissed = 6,
    #[cfg(xm1_started)]
    PeerFaulted = 7,
    #[cfg(xm1_started)]
    FirstTaskMissing = 8,
    /// The blinks are followed by the fault's frame.
    #[cfg(xm1_started)]
    RecordFault = 9,
}

pub trait Registers {
    fn read(&mut self, address: u32) -> u32;
    fn write(&mut self, address: u32, value: u32);

    fn modify(&mut self, address: u32, clear: u32, set: u32) {
        let value = self.read(address) & !clear | set;
        self.write(address, value);
    }
}

/// Extends the timer's low half; callers read it at least once per 0.35 s.
#[cfg(not(xm1_started))]
struct Clock {
    last: u16,
    ticks: u32,
}

#[cfg(not(xm1_started))]
impl Clock {
    fn start(registers: &mut impl Registers) -> Self {
        Clock { last: registers.read(TIMER) as u16, ticks: 0 }
    }

    fn now(&mut self, registers: &mut impl Registers) -> u32 {
        let count = registers.read(TIMER) as u16;
        self.ticks = self.ticks.wrapping_add(u32::from(count.wrapping_sub(self.last)));
        self.last = count;
        self.ticks
    }

    fn since(&mut self, registers: &mut impl Registers, start: u32) -> u32 {
        self.now(registers).wrapping_sub(start)
    }
}

/// Extends the timer, whose count wraps at 0x10000 or at the tick's reload. A step is the shorter way round, so callers read
/// at least once per 0.17 s, or twice per tick.
#[cfg(xm1_started)]
struct Clock {
    last: u32,
    wrap: u32,
    shift: u32,
    counts: u32,
    ticks: u32,
}

#[cfg(xm1_started)]
impl Clock {
    fn start(registers: &mut impl Registers) -> Self {
        let wrap = match registers.read(TIMER_RELOAD) {
            reload @ 1..0x1_0000 => reload,
            _ => 0x1_0000,
        };
        let prescale = registers.read(TIMER_CONTROL) >> 4 & 7;
        Clock { last: registers.read(TIMER) & 0xffff, wrap, shift: BOOT_PRESCALE.saturating_sub(prescale), counts: 0, ticks: 0 }
    }

    fn now(&mut self, registers: &mut impl Registers) -> u32 {
        let count = registers.read(TIMER) & 0xffff;
        let step = count.abs_diff(self.last);
        self.counts += step.min(self.wrap - step);
        self.last = count;
        self.ticks = self.ticks.wrapping_add(self.counts >> self.shift);
        self.counts &= (1 << self.shift) - 1;
        self.ticks
    }

    fn since(&mut self, registers: &mut impl Registers, start: u32) -> u32 {
        self.now(registers).wrapping_sub(start)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PowerSwitch {
    On,
    Off,
}

mod serial {
    use super::{Clock, PowerSwitch, Registers, SERIAL_LIMIT};

    const CONTROL: u32 = 0xfff8_4040;
    const DIVISOR: u32 = CONTROL + 0x04;
    const MODE: u32 = CONTROL + 0x08;
    const EVENTS: u32 = CONTROL + 0x0c;
    const RECEIVED: u32 = CONTROL + 0x10;
    const TRANSMITTED: u32 = CONTROL + 0x14;
    const RECEIVE: u32 = CONTROL + 0x18;
    const TRANSMIT: u32 = CONTROL + 0x1c;
    const SELECT_PAD: u32 = 0xfff8_9300;

    const READ_STATUS: u32 = 0x6000;
    const SWITCH_OFF: u32 = 1;
    const ENABLE: u32 = 0x80;
    const RESET: u32 = 1 << 28;
    const DONE: u32 = 0x200;

    /// Record 2's register-0x60 read, `0x12ad0..0x12d9c` with the descriptor at `0x146a8`: the same
    /// writes in the same order, with a time limit on the completion wait.
    pub(super) fn power_switch(registers: &mut impl Registers, clock: &mut Clock) -> Option<PowerSwitch> {
        for bit in [28, 16, 19, 24, 27, 0, 4, 8, 9, 12, 13] {
            registers.modify(MODE, 1 << bit, 0);
        }
        for (clear, set) in [(0, 0x40), (0x10, 0), (0x20, 0x20), (0xf_0000, 0)] {
            registers.modify(CONTROL, clear, set);
        }
        for (clear, set) in [(0x7ffe, 3 << 1), (0x1_0000, 0), (0x2_0000, 0), (0x8000, 0)] {
            registers.modify(DIVISOR, clear, set);
        }
        registers.modify(MODE, 0, RESET);
        registers.modify(MODE, RESET, 0);
        registers.write(SELECT_PAD, 0x0008_0000);
        for bit in [0, 4, 8, 9, 12, 13] {
            registers.modify(EVENTS, 0, 1 << bit);
        }
        registers.modify(RECEIVED, 0x1f, 1);
        registers.modify(TRANSMITTED, 0x1f, 1);
        registers.modify(CONTROL, 0, ENABLE);
        registers.modify(EVENTS, 0xffff, 0x3311);
        registers.write(TRANSMIT, READ_STATUS);

        let start = clock.now(registers);
        let complete = loop {
            if registers.read(RECEIVED) & 0x1f != 0 && registers.read(EVENTS) & DONE != 0 {
                break true;
            }
            if clock.since(registers, start) >= SERIAL_LIMIT {
                break false;
            }
        };
        let status = if complete { registers.read(RECEIVE) & 0xffff } else { 0xffff };
        registers.modify(CONTROL, ENABLE, 0);
        registers.write(SELECT_PAD, 0x0008_0008);
        match status {
            0xff.. => None,
            value if value & SWITCH_OFF != 0 => Some(PowerSwitch::Off),
            _ => Some(PowerSwitch::On),
        }
    }
}

struct SwitchWatch {
    polled: u32,
    off_since: Option<u32>,
}

impl SwitchWatch {
    fn stays_off(&mut self, registers: &mut impl Registers, clock: &mut Clock) -> bool {
        let now = clock.now(registers);
        if now.wrapping_sub(self.polled) < SWITCH_POLL || registers.read(PEER_CELL) == PEER_PENDING {
            return false;
        }
        self.polled = now;
        self.off_since = match serial::power_switch(registers, clock) {
            Some(PowerSwitch::Off) => self.off_since.or(Some(now)),
            Some(PowerSwitch::On) | None => None,
        };
        self.off_since.is_some_and(|since| now.wrapping_sub(since) >= SWITCH_OFF_HOLD)
    }

    #[cfg_attr(xm1_started, inline(never))]
    fn off_within(&mut self, registers: &mut impl Registers, clock: &mut Clock, period: u32) -> bool {
        let start = clock.now(registers);
        while clock.since(registers, start) < period {
            if self.stays_off(registers, clock) {
                return true;
            }
        }
        false
    }
}

#[cfg(xm1_started)]
pub fn meeting_failure(registers: &mut impl Registers) -> Failure {
    if record_fault(registers).is_some() {
        return Failure::RecordFault;
    }
    match registers.read(PEER_FAULTS) & 0xffff {
        0 => Failure::MeetingMissed,
        _ => Failure::PeerFaulted,
    }
}

#[cfg(xm1_started)]
fn record_fault(registers: &mut impl Registers) -> Option<[u32; 3]> {
    for cell in RECORD_FAULTS {
        let code = registers.read(cell);
        if code & FAULT_MARKER != 0 && code & FAULT_CLEAR == 0 {
            return Some([code, registers.read(cell + 4), registers.read(cell + 8)]);
        }
    }
    None
}

/// What core 0 reports when core 1's record has not ended in time.
#[cfg(xm1_started)]
pub fn peer_failure(registers: &mut impl Registers) -> Failure {
    match record_fault(registers) {
        Some(_) => Failure::RecordFault,
        None => Failure::PeerMissing,
    }
}

/// Whether the switch ended the report while the frame of a record's fault was sent.
#[cfg(xm1_started)]
fn frame_until_off(registers: &mut impl Registers, clock: &mut Clock, switch: &mut SwitchWatch, failure: Failure) -> bool {
    if failure != Failure::RecordFault {
        return false;
    }
    let Some(words) = record_fault(registers) else { return false };
    if switch.off_within(registers, clock, CODE_GAP) {
        return true;
    }
    for slot in 0..channel::slots(words.len() as u32) {
        let word = channel::position(slot).and_then(|(word, _, _)| words.get(word as usize)).map_or(0, |word| *word);
        registers.write(LAMP_PAD, if channel::lit(word, slot) { LAMP_LIT } else { LAMP_DARK });
        if switch.off_within(registers, clock, FRAME_HALF_BIT) {
            return true;
        }
    }
    false
}

macro_rules! blink_until_off {
    ($registers:ident, $failure:expr $(, $then:ident)?) => {
        let mut clock = Clock::start($registers);
        let mut switch = SwitchWatch { polled: 0, off_since: None };
        'reporting: loop {
            $registers.write(LAMP_PAD, LAMP_DARK);
            if switch.off_within($registers, &mut clock, CODE_GAP) {
                break;
            }
            let failure = $failure;
            for _ in 0..failure as u32 {
                for (lamp, period) in [(LAMP_LIT, BLINK_HALF), (LAMP_DARK, BLINK_HALF)] {
                    $registers.write(LAMP_PAD, lamp);
                    if switch.off_within($registers, &mut clock, period) {
                        break 'reporting;
                    }
                }
            }
            $(if $then($registers, &mut clock, &mut switch, failure) {
                break;
            })?
        }
        $registers.write(LAMP_PAD, LAMP_DARK);
    };
}

#[cfg(not(xm1_started))]
pub fn report(registers: &mut impl Registers, failure: Failure) {
    blink_until_off!(registers, failure);
}

/// Asks for the failure again before every group of blinks.
#[cfg(xm1_started)]
pub fn report<R: Registers>(registers: &mut R, failure: impl Fn(&mut R) -> Failure) {
    blink_until_off!(registers, failure(registers), frame_until_off);
}

pub fn wait_for_peer(registers: &mut impl Registers) -> Result<(), Failure> {
    let mut clock = Clock::start(registers);
    while registers.read(PEER_CELL) == PEER_PENDING {
        if clock.since(registers, 0) >= PEER_LIMIT {
            return Err(Failure::PeerMissing);
        }
    }
    Ok(())
}

#[cfg(not(test))]
mod target {
    #[cfg(xm1_started)]
    use super::{meeting_failure, peer_failure};
    use super::{report, wait_for_peer, Failure, Registers};
    use core::ptr::{read_volatile, write_volatile};

    extern "C" {
        /// Record 1's `0x1de8`: drives all 16 pad ports low, then clears the power hold.
        fn xm1_record_release_pads_and_power();
    }

    struct Device;

    impl Registers for Device {
        fn read(&mut self, address: u32) -> u32 {
            unsafe { read_volatile(address as *const u32) }
        }

        fn write(&mut self, address: u32, value: u32) {
            unsafe { write_volatile(address as *mut u32, value) }
        }
    }

    fn halt() -> ! {
        loop {
            core::hint::spin_loop();
        }
    }

    #[cfg(not(xm1_started))]
    type Source = Failure;
    #[cfg(xm1_started)]
    type Source = fn(&mut Device) -> Failure;

    #[cfg(not(xm1_started))]
    macro_rules! known {
        ($failure:expr) => { $failure };
    }
    #[cfg(xm1_started)]
    macro_rules! known {
        ($failure:expr) => { |_| $failure };
    }

    #[inline(never)]
    fn stop(failure: Source) -> ! {
        report(&mut Device, failure);
        unsafe { xm1_record_release_pads_and_power() }
        halt()
    }

    #[no_mangle]
    extern "C" fn xm1_record_nand_setup_failed() -> ! {
        stop(known!(Failure::NandSetup))
    }

    #[no_mangle]
    extern "C" fn xm1_record_block_scan_failed() -> ! {
        stop(known!(Failure::BlockScan))
    }

    #[no_mangle]
    extern "C" fn xm1_record_trailer_failed() -> ! {
        stop(known!(Failure::Trailer))
    }

    #[no_mangle]
    extern "C" fn xm1_record_image_step_failed() -> ! {
        stop(known!(Failure::ImageStep))
    }

    #[cfg(xm1_started)]
    #[no_mangle]
    extern "C" fn xm1_record_meeting_missed() -> ! {
        stop(meeting_failure)
    }

    #[cfg(xm1_started)]
    #[no_mangle]
    extern "C" fn xm1_record_first_task_missing() -> ! {
        stop(known!(Failure::FirstTaskMissing))
    }

    #[cfg(xm1_started)]
    #[no_mangle]
    extern "C" fn xm1_record_fault() -> ! {
        stop(known!(Failure::RecordFault))
    }

    #[no_mangle]
    extern "C" fn xm1_record_wait_for_peer() {
        #[cfg(not(xm1_started))]
        if let Err(failure) = wait_for_peer(&mut Device) {
            stop(failure)
        }
        #[cfg(xm1_started)]
        if wait_for_peer(&mut Device).is_err() {
            stop(peer_failure)
        }
    }

    #[panic_handler]
    fn panic(_: &core::panic::PanicInfo) -> ! {
        halt()
    }
}
