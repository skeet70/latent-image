//! The companion chip with the clock, the settings header and the power state: serial unit 1, select pin 12.3.

use core::time::Duration;

use crate::calendar::Counter;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Register(pub u32);

pub mod register {
    use super::Register;

    const UNIT: u32 = 0xfff8_4040;
    pub const CONTROL: Register = Register(UNIT);
    pub const CLOCK: Register = Register(UNIT + 0x04);
    pub const INTERRUPTS: Register = Register(UNIT + 0x08);
    pub const STATUS: Register = Register(UNIT + 0x0c);
    pub const RECEIVE_LEVEL: Register = Register(UNIT + 0x10);
    pub const TRANSMIT_LEVEL: Register = Register(UNIT + 0x14);
    pub const RECEIVE: Register = Register(UNIT + 0x18);
    pub const TRANSMIT: Register = Register(UNIT + 0x1c);
    /// The upper half selects the pins that a store changes.
    pub const SELECT: Register = Register(0xfff8_9300);
}

const ENABLE: u32 = 1 << 7;
const BUSY: u32 = 1 << 0;
const TRANSMITTED: u32 = 1 << 9;
const LEVEL: u32 = 0x1f;
const RESET: u32 = 1 << 28;

const SELECTED: u32 = 1 << (3 + 16);
const RELEASED: u32 = SELECTED | 1 << 3;

/// Longer than sixteen bits take at 10 kHz.
const TRANSFER_LIMIT: Duration = Duration::from_millis(5);
const SELECT_TIME: Duration = Duration::from_micros(1);

/// The caller holds stock's semaphore `0x16` around every call of [`Chip`]: the sound unit's codec and the panel use the same unit.
pub trait Port {
    fn read(&mut self, register: Register) -> u32;
    fn write(&mut self, register: Register, value: u32);
    fn hold(&mut self, time: Duration);
    /// Time since the clock's start.
    fn now(&mut self) -> Duration;
}

/// The unit is reset and the chip released.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Silent;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockFault {
    Silent,
    /// No two readings agreed.
    Unsteady,
    /// The counter was stopped to be set, and never started again.
    Stopped,
    OutOfRange,
}

impl From<Silent> for ClockFault {
    fn from(_: Silent) -> Self {
        Self::Silent
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    On,
    Off,
}

/// Chip register `0x60`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status(pub u8);

impl Status {
    pub(crate) const SWITCH_OFF: u8 = 1 << 0;

    pub const fn switch(self) -> Switch {
        if self.0 & Self::SWITCH_OFF != 0 { Switch::Off } else { Switch::On }
    }
}

#[derive(Clone, Copy)]
#[repr(u8)]
enum Address {
    Seconds0 = 0x41,
    Seconds1 = 0x42,
    Seconds2 = 0x43,
    Seconds3 = 0x44,
    Running = 0x45,
    /// Stock writes 0 after it has set the clock and never reads it.
    AfterSetting = 0x46,
    Power = 0x60,
}

/// A register of the chip's sound part. `xm1_movie` has the order of the writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoundRegister(u8);

impl SoundRegister {
    pub const fn new(address: u8) -> Option<Self> {
        if address < 0x30 { Some(Self(address)) } else { None }
    }
}

const SECONDS: [Address; 4] = [Address::Seconds0, Address::Seconds1, Address::Seconds2, Address::Seconds3];
/// One tick can spoil one reading, between two good ones that differ.
const READINGS: usize = 4;

/// The chip's two parts take their commands with different timing.
#[derive(Clone, Copy)]
enum Part {
    Clock,
    Sound,
}

pub struct Chip<P>(pub P);

impl<P: Port> Chip<P> {
    pub fn status(&mut self) -> Result<Status, Silent> {
        self.read(Address::Power).map(Status)
    }

    /// Clears the start's mark, bit 2. Stock `0x6a5b30`.
    pub fn acknowledge_start(&mut self) -> Result<(), Silent> {
        const MARK: u8 = 1 << 2;
        self.open(Part::Clock);
        let done = self.transfer(read_command(Address::Power)).and_then(|status| self.transfer(write_command(Address::Power as u8, status & !MARK)));
        self.close(done).map(drop)
    }

    /// Tells the chip that the camera switches off. The power hold is released after it. Stock `0x6a5c8c`.
    pub fn announce_power_off(&mut self) -> Result<(), Silent> {
        self.write(Address::Power, 0xf0)
    }

    pub fn clock(&mut self) -> Result<Counter, ClockFault> {
        if self.read(Address::Running)? & 1 == 0 {
            return Err(ClockFault::Stopped);
        }
        let mut before = self.seconds()?;
        for _ in 1..READINGS {
            let seconds = self.seconds()?;
            if seconds == before {
                return Counter::new(seconds).ok_or(ClockFault::OutOfRange);
            }
            before = seconds;
        }
        Err(ClockFault::Unsteady)
    }

    /// Stock `0x6a5ed0`. After a failure the counter may stand still; [`Self::clock`] then says so.
    pub fn set_clock(&mut self, counter: Counter) -> Result<(), Silent> {
        self.write(Address::Running, 0)?;
        for (address, byte) in SECONDS.into_iter().zip(counter.seconds().to_le_bytes()) {
            self.write(address, byte)?;
        }
        self.write(Address::Running, 1)?;
        self.write(Address::AfterSetting, 0)
    }

    /// Stock `0x6e7858`.
    pub fn write_sound(&mut self, register: SoundRegister, value: u8) -> Result<(), Silent> {
        self.store(Part::Sound, register.0, value)
    }

    fn seconds(&mut self) -> Result<u32, Silent> {
        let mut bytes = [0; 4];
        for (byte, address) in bytes.iter_mut().zip(SECONDS) {
            *byte = self.read(address)?;
        }
        Ok(u32::from_le_bytes(bytes))
    }

    fn read(&mut self, address: Address) -> Result<u8, Silent> {
        self.open(Part::Clock);
        let done = self.transfer(read_command(address));
        self.close(done)
    }

    fn write(&mut self, address: Address, value: u8) -> Result<(), Silent> {
        self.store(Part::Clock, address as u8, value)
    }

    fn store(&mut self, part: Part, address: u8, value: u8) -> Result<(), Silent> {
        self.open(part);
        let done = self.transfer(write_command(address, value));
        self.close(done).map(drop)
    }

    fn change(&mut self, register: Register, clear: u32, set: u32) {
        let value = self.0.read(register);
        self.0.write(register, value & !clear | set);
    }

    /// Stock `0x64a65c` with row 9 or 0 of `0x7c884c`.
    fn open(&mut self, part: Part) {
        for bit in [28, 16, 19, 24, 27, 0, 4, 8, 9, 12, 13] {
            self.change(register::INTERRUPTS, 1 << bit, 0);
        }
        self.change(register::CONTROL, 1 << 6, 1 << 6);
        self.change(register::CONTROL, 1 << 4, 0);
        self.change(register::CONTROL, 1 << 5, 1 << 5);
        self.change(register::CONTROL, 0xf << 16, 0);
        let (divider, edges) = match part {
            Part::Clock => (3 << 1, [0, 0]),
            Part::Sound => (2 << 1, [1 << 16, 1 << 17]),
        };
        self.change(register::CLOCK, 0x3fff << 1, divider);
        self.change(register::CLOCK, 1 << 16, edges[0]);
        self.change(register::CLOCK, 1 << 17, edges[1]);
        self.change(register::CLOCK, 1 << 15, 0);
        self.change(register::INTERRUPTS, 0, RESET);
        self.change(register::INTERRUPTS, RESET, 0);
        for bit in [0, 4, 8, 9, 12, 13] {
            self.change(register::STATUS, 0, 1 << bit);
        }
        self.change(register::RECEIVE_LEVEL, LEVEL, 1);
        self.change(register::TRANSMIT_LEVEL, LEVEL, 1);
    }

    fn transfer(&mut self, command: u16) -> Result<u8, Silent> {
        const FLAGS: u32 = 0x3311;
        self.0.write(register::SELECT, SELECTED);
        self.0.hold(SELECT_TIME);
        self.change(register::CONTROL, 0, ENABLE);
        let status = self.0.read(register::STATUS);
        self.0.write(register::STATUS, status & 0xffff_0000 | FLAGS);
        self.0.write(register::TRANSMIT, command.into());
        let done = self.wait(|port| port.read(register::STATUS) & TRANSMITTED != 0 && port.read(register::RECEIVE_LEVEL) & LEVEL != 0);
        let received = done.map(|()| self.0.read(register::RECEIVE) as u8);
        let stopped = self.disable();
        self.0.write(register::SELECT, RELEASED);
        stopped.and(received)
    }

    fn close<T>(&mut self, done: Result<T, Silent>) -> Result<T, Silent> {
        let done = self.disable().and(done);
        if done.is_err() {
            self.change(register::INTERRUPTS, 0, RESET);
            self.change(register::INTERRUPTS, RESET, 0);
        }
        done
    }

    fn disable(&mut self) -> Result<(), Silent> {
        self.change(register::CONTROL, ENABLE, 0);
        self.wait(|port| port.read(register::CONTROL) & BUSY == 0)
    }

    fn wait(&mut self, mut done: impl FnMut(&mut P) -> bool) -> Result<(), Silent> {
        let start = self.0.now();
        loop {
            // The time first: an interrupt between the two must not turn an answer into a fault.
            let late = self.0.now().saturating_sub(start) >= TRANSFER_LIMIT;
            if done(&mut self.0) {
                return Ok(());
            }
            if late {
                return Err(Silent);
            }
        }
    }
}

const fn read_command(address: Address) -> u16 {
    (address as u16) << 8
}

const fn write_command(address: u8, value: u8) -> u16 {
    0x8000 | (address as u16) << 8 | value as u16
}
