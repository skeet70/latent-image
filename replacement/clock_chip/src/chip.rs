//! The companion chip with the clock, the settings header and the power state, and the converter of the camera's sound.

use crate::calendar::Counter;

/// The chip's two parts take their words with different timing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Clock,
    Sound,
}

/// The link to the chip. Its parts and the panel use the same serial unit, so an open link keeps the others out.
pub trait Link {
    fn open(&mut self, part: Part) -> Result<(), Silent>;
    /// Sixteen bits both ways, with the chip selected for them alone.
    fn transfer(&mut self, command: u16) -> Result<u8, Silent>;
    fn close(&mut self);
}

/// No answer within the link's limit.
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

/// A part of a register by stock's number, `0x7c9b54`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field {
    address: u8,
    shift: u8,
    width: u8,
}

const fn whole(address: u8) -> Field {
    Field { address, shift: 0, width: 8 }
}

/// From number 5. Stock's first five are only for writing.
static FIELDS: [Field; 30] = {
    let mut fields = [whole(0); 30];
    let whole_registers: [(usize, u8, u8); 5] = [(5, 0x60, 1), (9, 0x41, 4), (15, 0x50, 16), (31, 0x69, 2), (33, 0x58, 1)];
    let mut run = 0;
    while run < whole_registers.len() {
        let (first, address, count) = whole_registers[run];
        let mut index = 0;
        while index < count {
            fields[first - 5 + index as usize] = whole(address + index);
            index += 1;
        }
        run += 1;
    }
    let parts = [(6, 0x60, 4, 4), (7, 0x60, 2, 1), (8, 0x60, 0, 2), (13, 0x45, 0, 1), (14, 0x46, 0, 1), (34, 0x68, 0, 1)];
    let mut index = 0;
    while index < parts.len() {
        let (number, address, shift, width) = parts[index];
        fields[number - 5] = Field { address, shift, width };
        index += 1;
    }
    fields
};

impl Field {
    pub fn new(number: u32) -> Option<Self> {
        FIELDS.get(number.checked_sub(5)? as usize).copied()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Setting {
    field: u8,
    address: u8,
    value: u8,
}

const fn setting(field: u8, address: u8, value: u8) -> Setting {
    Setting { field, address, value }
}

const ANNOUNCE_POWER_OFF: Setting = setting(5, Address::Power as u8, 0xf0);
const ANNOUNCE_SLEEP: Setting = setting(5, Address::Power as u8, 0xf4);
static SETTINGS: [Setting; 8] = [
    // After the chip has lost its supply.
    setting(0, 0x49, 0x02),
    setting(1, 0x4a, 0x02),
    setting(2, 0x4b, 0xf0),
    setting(3, 0x4c, 0x0e),
    setting(4, 0x4e, 0x02),
    // Its meaning is open.
    setting(34, 0x68, 0x00),
    ANNOUNCE_POWER_OFF,
    ANNOUNCE_SLEEP,
];

/// A write at a start or at its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerWrite {
    AcknowledgeStart,
    Setting(Setting),
}

impl PowerWrite {
    /// By the arguments of stock's `0x6a59b8`: a field, its value, and 1 to keep the register's other bits.
    pub fn new(field: u32, value: u32, keep: u32) -> Option<Self> {
        match (field, value, keep) {
            (7, 0, 1) => Some(Self::AcknowledgeStart),
            (_, _, 0) => SETTINGS.iter().find(|known| (u32::from(known.field), u32::from(known.value)) == (field, value)).copied().map(Self::Setting),
            _ => None,
        }
    }
}

pub struct Chip<L>(pub L);

impl<L: Link> Chip<L> {
    pub fn status(&mut self) -> Result<Status, Silent> {
        self.read(Address::Power as u8).map(Status)
    }

    pub fn field(&mut self, field: Field) -> Result<u8, Silent> {
        Ok(self.read(field.address)? >> field.shift & (0xff >> (8 - field.width)))
    }

    pub fn power_write(&mut self, write: PowerWrite) -> Result<(), Silent> {
        match write {
            PowerWrite::AcknowledgeStart => self.acknowledge_start(),
            PowerWrite::Setting(setting) => self.write(setting.address, setting.value),
        }
    }

    /// Clears the start's mark, bit 2. Stock `0x6a5b30`.
    pub fn acknowledge_start(&mut self) -> Result<(), Silent> {
        const MARK: u8 = 1 << 2;
        self.session(Part::Clock, |link| {
            let status = link.transfer(read_command(Address::Power as u8))?;
            link.transfer(write_command(Address::Power as u8, status & !MARK)).map(drop)
        })
    }

    /// Tells the chip that the camera switches off. The power hold is released after it. Stock `0x6a5c8c`.
    pub fn announce_power_off(&mut self) -> Result<(), Silent> {
        self.write(ANNOUNCE_POWER_OFF.address, ANNOUNCE_POWER_OFF.value)
    }

    pub fn clock(&mut self) -> Result<Counter, ClockFault> {
        if self.read(Address::Running as u8)? & 1 == 0 {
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
        let [first, second, third, fourth] = counter.seconds().to_le_bytes();
        let writes = [
            (Address::Running, 0),
            (Address::Seconds0, first),
            (Address::Seconds1, second),
            (Address::Seconds2, third),
            (Address::Seconds3, fourth),
            (Address::Running, 1),
            (Address::AfterSetting, 0),
        ];
        writes.into_iter().try_for_each(|(address, value)| self.write(address as u8, value))
    }

    /// Stock `0x6e7858`.
    pub fn write_sound(&mut self, register: SoundRegister, value: u8) -> Result<(), Silent> {
        self.session(Part::Sound, |link| link.transfer(write_command(register.0, value)).map(drop))
    }

    /// One reading, which a tick between two of its bytes spoils.
    pub fn seconds(&mut self) -> Result<u32, Silent> {
        let mut bytes = [0; 4];
        for (byte, address) in bytes.iter_mut().zip(SECONDS) {
            *byte = self.read(address as u8)?;
        }
        Ok(u32::from_le_bytes(bytes))
    }

    fn read(&mut self, address: u8) -> Result<u8, Silent> {
        self.session(Part::Clock, |link| link.transfer(read_command(address)))
    }

    fn write(&mut self, address: u8, value: u8) -> Result<(), Silent> {
        self.session(Part::Clock, |link| link.transfer(write_command(address, value)).map(drop))
    }

    fn session<T>(&mut self, part: Part, work: impl FnOnce(&mut L) -> Result<T, Silent>) -> Result<T, Silent> {
        self.0.open(part)?;
        let done = work(&mut self.0);
        self.0.close();
        done
    }
}

const fn read_command(address: u8) -> u16 {
    (address as u16) << 8
}

const fn write_command(address: u8, value: u8) -> u16 {
    0x8000 | (address as u16) << 8 | value as u16
}
