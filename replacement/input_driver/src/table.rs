//! The words the driver shares with stock and with its own interrupt handlers, in stock's layout.
use core::sync::atomic::{AtomicU16, AtomicU32, AtomicU8, Ordering::Relaxed};

macro_rules! shared {
    ($name:ident, $atomic:ident, $value:ident) => {
        #[repr(transparent)]
        #[derive(Debug)]
        pub struct $name($atomic);
        impl $name {
            pub const fn new(value: $value) -> Self { Self($atomic::new(value)) }
            pub fn get(&self) -> $value { self.0.load(Relaxed) }
            pub fn set(&self, value: $value) { self.0.store(value, Relaxed) }
            pub fn as_ptr(&self) -> *mut $value { self.0.as_ptr() }
        }
    };
}
shared!(Byte, AtomicU8, u8);
shared!(Half, AtomicU16, u16);
shared!(Word, AtomicU32, u32);

/// A key or state code as Task 1 receives it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct Code(pub u32);
impl Code {
    pub const MENU_OK: Self = Self(0x01);
    pub const UP: Self = Self(0x02);
    pub const DOWN: Self = Self(0x03);
    pub const LEFT: Self = Self(0x04);
    pub const RIGHT: Self = Self(0x05);
    pub const POWER: Self = Self(0x06);
    pub const HALF: Self = Self(0x07);
    pub const FULL: Self = Self(0x08);
    pub const DISP_BACK: Self = Self(0x09);
    pub const PLAY: Self = Self(0x0b);
    pub const MAINS: Self = Self(0x0f);
    pub const CARD: Self = Self(0x11);
    pub const FLASH_LEVER: Self = Self(0x1c);
    pub const MAIN_DIAL_UP: Self = Self(0x1d);
    pub const MAIN_DIAL_DOWN: Self = Self(0x1e);
    pub const FN: Self = Self(0x28);
    pub const SUB_DIAL: Self = Self(0x2b);
    pub const SUB_DIAL_LEFT: Self = Self(0x2c);
    pub const SUB_DIAL_RIGHT: Self = Self(0x2d);
    pub const Q: Self = Self(0x32);
    pub const MOVIE: Self = Self(0x34);
    pub const LENS: Self = Self(0x38);
    pub const CARD_CHANGED: Self = Self(0x210);
    pub const AUTO_MODE: Self = Self(0x302);
    pub const SUPPLY_NORMAL: Self = Self(0x600);
    pub const SUPPLY_1: Self = Self(0x601);
    pub const SUPPLY_2: Self = Self(0x602);
    pub const SUPPLY_3: Self = Self(0x603);

    pub const fn released(self) -> Self { Self(self.0 + 0x80) }
    pub const fn repeated(self) -> Self { Self(self.0 + 0x40) }
    /// Stock drops a code that names none.
    pub const fn names_a_key(self) -> bool { self.0 & 0xff3f != 0 }
    pub const fn is_release(self) -> bool { self.0 & 0xff00 == 0 && self.0 & !0xff00 > 0x7f }
    pub const fn is_supply(self) -> bool { self.0 & 0xff00 == 0x600 }
}

/// A port in the high half and its bit in the low half.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Pin(pub u32);
impl Pin {
    pub const POWER_CHANGED: Self = Self::new(0, 5);
    pub const SUB_DIAL_PUSHED: Self = Self::new(0, 10);
    pub const SUB_DIAL_A: Self = Self::new(3, 8);
    pub const SUB_DIAL_B: Self = Self::new(3, 9);

    pub const fn new(port: u16, bit: u16) -> Self { Self((port as u32) << 16 | bit as u32) }
    pub const fn port(self) -> u32 { self.0 >> 16 }
    pub const fn bit(self) -> u32 { self.0 & 0xffff }
}

/// An entry of stock's interrupt pad table at `0x7c9124`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PadIndex(pub u16);

/// An address of retained code that a row asks for its reading.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Query(pub u32);

/// A byte of the configuration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Item(pub u16);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(usize)]
pub enum Channel {
    Remote = 2,
    Mode = 3,
    MainDial = 4,
    Supply = 5,
    Arrows = 8,
    Keys = 9,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Kind {
    /// A voltage between two limits.
    Voltage = 0,
    /// A voltage between two limits that the configuration holds.
    ConfiguredVoltage = 1,
    Pad = 2,
    /// A pad whose press is an interrupt and whose release is scanned.
    Interrupt = 4,
    Query = 5,
}

/// Bits of a row's flags. The rest belong to keys this camera does not have.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Flags(pub u32);
impl Flags {
    pub const SKIPPED: u32 = 1;
    /// Read by the early start, then skipped.
    pub const START_ONLY: u32 = 2;
    /// The key's voltage ladder. Stock tests these only for rows of `Kind::Voltage`, which have none.
    const LADDER: u32 = 0xf0;
    const KNOWN: u32 = Self::SKIPPED | Self::START_ONLY | Self::LADDER;

    pub const fn has(self, flag: u32) -> bool { self.0 & flag != 0 }
    pub const fn unknown(self) -> bool { self.0 & !Self::KNOWN != 0 }
}

#[repr(C)]
#[derive(Debug)]
pub struct Row {
    code: Word,
    flags: Word,
    /// Of adjacent rows with the same class other than 0, the first that reads down wins.
    class: Byte,
    kind: Byte,
    unused: [Byte; 2],
    pub(crate) operand: Word,
    pub(crate) lower: Half,
    pub(crate) upper: Half,
    /// Equal readings a change takes.
    pub(crate) threshold: Byte,
    pub(crate) settled: Byte,
    pub(crate) raw: Byte,
    pub(crate) previous: Byte,
    pub(crate) count: Byte,
    /// Scans until the next repeat; 0 for none.
    pub(crate) countdown: Byte,
    pub(crate) delay: Byte,
    pub(crate) interval: Byte,
}
const _: () = assert!(core::mem::size_of::<Row>() == 28);
const _: () = assert!(core::mem::offset_of!(Row, settled) == 0x15);

pub(crate) const DOWN: u8 = 1;
impl Row {
    pub const fn new(code: Code, flags: u32, class: u8, kind: Kind, operand: u32, limits: [u16; 2], threshold: u8) -> Self {
        Self {
            code: Word::new(code.0),
            flags: Word::new(flags),
            class: Byte::new(class),
            kind: Byte::new(kind as u8),
            unused: [Byte::new(0), Byte::new(0)],
            operand: Word::new(operand),
            lower: Half::new(limits[0]),
            upper: Half::new(limits[1]),
            threshold: Byte::new(threshold),
            settled: Byte::new(0),
            raw: Byte::new(0),
            previous: Byte::new(0),
            count: Byte::new(0),
            countdown: Byte::new(0),
            delay: Byte::new(0),
            interval: Byte::new(0),
        }
    }
    pub fn code(&self) -> Code { Code(self.code.get()) }
    pub fn flags(&self) -> Flags { Flags(self.flags.get()) }
    pub fn class(&self) -> u8 { self.class.get() }
    pub fn kind(&self) -> Option<Kind> {
        Some(match self.kind.get() {
            0 => Kind::Voltage,
            1 => Kind::ConfiguredVoltage,
            2 => Kind::Pad,
            4 => Kind::Interrupt,
            5 => Kind::Query,
            _ => return None,
        })
    }
    pub fn is_down(&self) -> bool { self.settled.get() == DOWN }
    pub fn reads_down(&self) -> bool { self.raw.get() == DOWN }

    pub(crate) fn skip(&self, skipped: bool) {
        let flags = self.flags.get();
        self.flags.set(if skipped { flags | Flags::SKIPPED } else { flags & !Flags::SKIPPED });
    }
    pub(crate) fn end_start(&self) {
        if self.flags().has(Flags::START_ONLY) { self.flags.set(self.flags.get() & !Flags::START_ONLY | Flags::SKIPPED); }
    }
    pub(crate) fn take(&self, source: Source) {
        self.kind.set(source.kind as u8);
        self.operand.set(source.operand);
        self.lower.set(source.limits[0]);
        self.upper.set(source.limits[1]);
    }
}

/// Where a shutter stage is read.
#[derive(Clone, Copy)]
pub(crate) struct Source {
    kind: Kind,
    operand: u32,
    limits: [u16; 2],
}
/// Half press, then full press.
pub(crate) const BODY: [Source; 2] = [
    Source { kind: Kind::Interrupt, operand: Pin::new(0, 2).0, limits: [1, 31] },
    Source { kind: Kind::Interrupt, operand: Pin::new(0, 3).0, limits: [1, 33] },
];
pub(crate) const REMOTE: [Source; 2] = [
    Source { kind: Kind::Voltage, operand: Channel::Remote as u32, limits: [0, 0x1d0] },
    Source { kind: Kind::Voltage, operand: Channel::Remote as u32, limits: [0, 0x28] },
];

/// Stock's `0x828120`. The stage checks its codes, kinds and flags.
#[repr(transparent)]
#[derive(Debug)]
pub struct Rows(pub [Row; ROWS]);
pub const ROWS: usize = 36;
impl Rows {
    pub(crate) const SUPPLY_1: usize = 0;
    pub(crate) const SUPPLY_2: usize = 1;
    pub(crate) const SUPPLY_3: usize = 2;
    pub(crate) const SUPPLY_NORMAL: usize = 3;
    pub(crate) const MAINS: usize = 4;
    pub(crate) const HALF: usize = 5;
    pub(crate) const FULL: usize = 6;
    pub(crate) const CARD: usize = 8;
    pub(crate) const UP: usize = 14;
    pub(crate) const DISP_BACK: usize = 20;

    pub(crate) fn find(&self, code: Code) -> Option<&Row> { self.0.iter().find(|row| row.code() == code) }
}

/// Which interrupt handler serves a row, and the attached interrupt's handle or 0.
#[repr(C)]
#[derive(Debug)]
pub struct Slot {
    pub(crate) row: Byte,
    unused: [Byte; 3],
    pub handle: Word,
}
impl Slot {
    pub const EMPTY: Self = Self { row: Byte::new(0), unused: [const { Byte::new(0) }; 3], handle: Word::new(0) };
}
pub const SLOTS: usize = 5;
