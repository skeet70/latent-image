//! The serial sound unit at `0xfffa0000`, its clock and its transfer channel (stock `0x6e745c`, `0x6e75fc`, `0x6e6c94`,
//! `0x6e5590`, `0x6e5298`, `0x665880`). Interrupt `0x5c`.

use core::time::Duration;

use crate::clip::{BusAddress, Part};
use crate::engine::Register;
use crate::format::{Format, Rate, Size};

pub mod register {
    use super::Register;

    const UNIT: u32 = 0xfffa_0000;
    pub const UNIT_CLOCK: Register = Register(UNIT + 0x04);
    pub const FORMAT: Register = Register(UNIT + 0x08);
    pub const SIDES: Register = Register(UNIT + 0x0c);
    pub const RECEIVED: Register = Register(UNIT + 0x20);
    pub const WIDTH: Register = Register(UNIT + 0x100);

    const CLOCKS: u32 = 0xfff8_8000;
    pub const SOURCE: Register = Register(CLOCKS + 0x24);
    /// Shared with other devices.
    pub const GATES: Register = Register(CLOCKS + 0x2c);
    /// Bit 28: on. Bit 24: steady.
    pub const GENERATOR: Register = Register(CLOCKS + 0x40);
    pub const FIRST_DIVIDER: Register = Register(CLOCKS + 0x58);
    pub const SECOND_DIVIDER: Register = Register(CLOCKS + 0x5c);

    /// Which device each of the channels 0 to 3 serves, one byte each.
    pub const DEVICES: Register = Register(0xfff9_8500);

    const CHANNEL: u32 = 0xfff0_2040;
    pub const FROM: Register = Register(CHANNEL);
    pub const TO: Register = Register(CHANNEL + 0x04);
    pub const BYTES: Register = Register(CHANNEL + 0x08);
    pub const NEXT_FROM: Register = Register(CHANNEL + 0x0c);
    pub const NEXT_TO: Register = Register(CHANNEL + 0x10);
    pub const NEXT_BYTES: Register = Register(CHANNEL + 0x14);
    pub const STATUS: Register = Register(CHANNEL + 0x24);
    pub const CONTROL: Register = Register(CHANNEL + 0x28);
    pub const MODE: Register = Register(CHANNEL + 0x2c);
    pub const FIRST_ZERO: Register = Register(CHANNEL + 0x30);
    pub const SECOND_ZERO: Register = Register(CHANNEL + 0x34);
}
use register::*;

const GENERATOR_ON: u32 = 1 << 28;
const STEADY: u32 = 1 << 24;
const GATE: u32 = 1 << 31;

const RECEIVE: u32 = 1 << 16;
const STEREO: u32 = 2;

const CHANNEL_SHIFT: u32 = 8;
const MICROPHONES: u32 = 13;

const BUSY: u32 = 1 << 0;
const ENABLED: u32 = 1 << 2;
const PAUSED: u32 = 1 << 3;

const START: u32 = 1 << 0;
const DISABLE: u32 = 1 << 1;
const RESET: u32 = 1 << 3;
const PAUSE: u32 = 1 << 8;

const REPEAT: u32 = 0x4012_2011;
/// The next part is in place.
const NEXT_READY: u32 = 1 << 28;

/// Stock waits for each of these answers without an end.
const ANSWER_LIMIT: Duration = Duration::from_millis(5);

/// 50 ms of sound at 48 kHz. The last piece of a second holds up to twice as much.
const PIECE_BYTES: u32 = 9600;
/// If no interrupt comes for this long, the unit is silent: [`Recording::break_off`].
pub const PIECE_LIMIT: Duration = Duration::from_millis(150);

pub trait Port {
    fn read(&mut self, register: Register) -> u32;
    fn write(&mut self, register: Register, value: u32);
    /// Both cores use some of these registers: the read and the write belong together.
    fn change(&mut self, register: Register, clear: u32, set: u32);
    /// Time since the clock's start.
    fn now(&mut self) -> Duration;
    /// Writes this core's whole data cache back to memory. A line that is written back later would cover the sound.
    fn clean_cache(&mut self);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Silent;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speed {
    Idle,
    Recording,
    RecordingFullThirty,
}

impl Speed {
    /// Stock's choice (`0x11da7e8`, `0x6e745c`).
    pub const fn of(format: Format) -> Self {
        match (format.size(), format.rate()) {
            (Size::Full, Rate::Thirty) => Self::RecordingFullThirty,
            _ => Self::Recording,
        }
    }

    const fn dividers(self) -> [u32; 2] {
        match self {
            Self::Idle => [9 << 16 | 15, 10 << 16 | 49],
            Self::Recording => [9 << 16 | 125, 10 << 16 | 387],
            Self::RecordingFullThirty => [9 << 16 | 135, 10 << 16 | 412],
        }
    }
}

fn wait<P: Port>(port: &mut P, mut done: impl FnMut(&mut P) -> bool) -> Result<(), Silent> {
    let start = port.now();
    loop {
        // The time first: an interrupt between the two must not turn an answer into a fault.
        let late = port.now().saturating_sub(start) >= ANSWER_LIMIT;
        if done(port) {
            return Ok(());
        }
        if late {
            return Err(Silent);
        }
    }
}

/// Only while nothing is recorded.
pub fn set_clock<P: Port>(port: &mut P, speed: Speed) -> Result<(), Silent> {
    port.change(GENERATOR, GENERATOR_ON, 0);
    port.change(SOURCE, 7 << 20, 0);
    port.change(GENERATOR, 3, 2);
    port.change(GENERATOR, 0xf << 8, 3 << 8);
    if speed == Speed::Idle {
        port.change(UNIT_CLOCK, 1, 0);
        port.change(UNIT_CLOCK, 0, 1 << 24);
    }
    port.change(UNIT_CLOCK, 3 << 16, 0);
    port.change(GATES, GATE, 0);
    let [first, second] = speed.dividers();
    port.write(FIRST_DIVIDER, first);
    port.write(SECOND_DIVIDER, second);
    port.change(GATES, 0, GATE);
    port.change(GENERATOR, 0, GENERATOR_ON);
    wait(port, |port| port.read(GENERATOR) & STEADY != 0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Piece {
    part: Part,
    last: bool,
}

fn cut(rest: &mut Option<Part>) -> Option<Piece> {
    let part = rest.take()?;
    if part.bytes < 2 * PIECE_BYTES {
        return Some(Piece { part, last: true });
    }
    *rest = Some(Part { at: BusAddress(part.at.0 + PIECE_BYTES), bytes: part.bytes - PIECE_BYTES });
    Some(Piece { part: Part { at: part.at, bytes: PIECE_BYTES }, last: false })
}

/// The sound came to its end before the next buffer was named.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooLate;

pub enum Heard<P> {
    More(Recording<P>),
    /// The oldest buffer is full.
    Buffer(Recording<P>),
    End(P),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ending {
    No,
    AfterTwo,
    AfterOne,
}

/// The channel runs through one part while the next one is in place. With no buffer left it fills `spill`.
pub struct Recording<P> {
    port: P,
    spill: Part,
    first: Part,
    running: Option<Piece>,
    next: Option<Piece>,
    rest: Option<Part>,
    after: Option<Part>,
    ending: Ending,
}

impl<P: Port> Recording<P> {
    /// `spill` holds whatever comes while no buffer is named: stock's has 2,048 bytes.
    pub fn start(mut port: P, spill: Part, buffer: Part) -> Result<Self, (P, Silent)> {
        port.change(SIDES, 1, 0);
        port.change(SIDES, 1 << 16, 0);
        port.change(FORMAT, 3, STEREO);
        port.change(FORMAT, 1 << 15, 0);
        port.write(WIDTH, 0);

        let mut rest = Some(buffer);
        let running = cut(&mut rest);
        let first = running.map_or(buffer, |piece| piece.part);
        let mut recording = Self { port, spill, first, running, next: None, rest, after: None, ending: Ending::No };
        recording.describe(REPEAT);
        recording.port.write(CONTROL, RESET);
        if !cfg!(movie_control_no_clean) {
            recording.port.clean_cache();
        }
        recording.port.write(CONTROL, START);
        if let Err(silent) = wait(&mut recording.port, |port| port.read(STATUS) & ENABLED != 0) {
            return Err((recording.break_off(), silent));
        }
        recording.describe(REPEAT | NEXT_READY);
        recording.port.change(FORMAT, 0, RECEIVE);
        recording.next = cut(&mut recording.rest);
        if recording.next.is_some() {
            recording.describe(REPEAT | NEXT_READY);
        }
        Ok(recording)
    }

    /// It follows the buffers named before. At most two are open.
    pub fn follow(&mut self, buffer: Part) -> Result<(), TooLate> {
        if self.next.is_none() {
            return Err(TooLate);
        }
        debug_assert!(self.after.is_none());
        self.after = Some(buffer);
        Ok(())
    }

    /// The unit stops after two more pieces: [`Heard::End`]. The buffers stay in use until then.
    pub fn stop(&mut self) {
        self.ending = Ending::AfterTwo;
    }

    pub fn interrupt(mut self) -> Result<Heard<P>, (P, Silent)> {
        match self.ending {
            Ending::No => {}
            Ending::AfterTwo => {
                self.ending = Ending::AfterOne;
                return Ok(Heard::More(self));
            }
            Ending::AfterOne => {
                if let Err(silent) = wait(&mut self.port, |port| port.read(STATUS) & BUSY == 0) {
                    return Err((self.break_off(), silent));
                }
                self.port.change(FORMAT, RECEIVE, 0);
                return Ok(Heard::End(self.port));
            }
        }
        let heard = core::mem::replace(&mut self.running, self.next);
        if self.rest.is_none() {
            self.rest = self.after.take();
        }
        self.next = cut(&mut self.rest);
        self.describe(REPEAT | NEXT_READY);
        Ok(if heard.is_some_and(|piece| piece.last) { Heard::Buffer(self) } else { Heard::More(self) })
    }

    /// Stops at once, in the middle of a piece.
    pub fn break_off(mut self) -> P {
        let port = &mut self.port;
        port.change(CONTROL, 0, PAUSE);
        let paused = wait(port, |port| port.read(STATUS) & (BUSY | PAUSED) != BUSY);
        if paused.is_err() || port.read(STATUS) & BUSY != 0 {
            port.change(CONTROL, 0, DISABLE);
            // Without an answer the reset decides.
            let _ = wait(port, |port| port.read(STATUS) & ENABLED == 0);
        }
        port.change(CONTROL, 0, RESET);
        port.change(FORMAT, RECEIVE, 0);
        self.port
    }

    fn describe(&mut self, mode: u32) {
        let next = self.next.map_or(self.spill, |piece| piece.part);
        self.port.change(DEVICES, 0x1f << CHANNEL_SHIFT, MICROPHONES << CHANNEL_SHIFT);
        for (register, value) in [
            (MODE, mode),
            (FROM, RECEIVED.0),
            (TO, self.first.at.0),
            (BYTES, self.first.bytes),
            (NEXT_FROM, RECEIVED.0),
            (NEXT_TO, next.at.0),
            (NEXT_BYTES, next.bytes),
            (FIRST_ZERO, 0),
            (SECOND_ZERO, 0),
        ] {
            self.port.write(register, value);
        }
    }
}
