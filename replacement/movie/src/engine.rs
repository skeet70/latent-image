//! The H.264 engine at `0xfff60000`: coding (stock `0xd9a420`, `0xd9aa44`, `0xd9ab84`) and decoding (`0xd9ad1c`,
//! `0xd9b014`, `0xd9b130`). Interrupt `0x52`.

use core::time::Duration;

use crate::clip::{BusAddress, Coded, Part};
use crate::file::ParameterSets;
use crate::format::{Format, Rate, Size};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Register(pub u32);

pub mod register {
    use super::Register;

    const ENGINE: u32 = 0xfff6_0000;
    /// Four picture addresses.
    pub const PICTURES: u32 = ENGINE + 0x400;
    pub const FIRST_BANK: Register = Register(ENGINE + 0x490);
    pub const FIRST_BANK_BYTES: Register = Register(ENGINE + 0x494);
    pub const SECOND_BANK: Register = Register(ENGINE + 0x498);
    pub const SECOND_BANK_BYTES: Register = Register(ENGINE + 0x49c);
    /// Bit 2, 3: the bank may be used. Bit 4: stream on. Bit 5: the bank in use.
    pub const BANKS: Register = Register(ENGINE + 0x4a4);
    /// In the bank in use.
    pub const OFFSET: Register = Register(ENGINE + 0x4ac);
    pub const COMMAND: Register = Register(ENGINE + 0xc00);
    pub const MODE: Register = Register(ENGINE + 0xc20);
    pub const NOTICES: Register = Register(ENGINE + 0xc24);
    pub const BLOCKS: Register = Register(ENGINE + 0xca8);
    pub const BITS_LOW: Register = Register(ENGINE + 0xd88);
    pub const BITS_HIGH: Register = Register(ENGINE + 0xd8c);
    pub const DECODED: Register = Register(ENGINE + 0xfc0);
}
use register::*;

const RESET: u32 = 1 << 11;
const STOP_DECODING: u32 = 1 << 12;
const FINISH: u32 = 1 << 13;
const DECODE: u32 = 1 << 14;
const CODE: u32 = 1 << 15;

/// In [`NOTICES`].
const FINISHED: u32 = 0b101 << 13;

const BANKS_ON: u32 = 0b111 << 2;
const IN_USE: u32 = 1 << 5;

const RESET_READS: u32 = 50;
const NOTICE_READS: u32 = 3;

/// Stock's for one decoded picture (`0x127c364`). It has none for coding.
pub const PICTURE_LIMIT: Duration = Duration::from_millis(200);

pub trait Port {
    fn read(&mut self, register: Register) -> u32;
    fn write(&mut self, register: Register, value: u32);
    /// From memory, past the cache.
    fn fetch(&mut self, from: BusAddress, to: &mut [u8]);
    /// Writes this core's whole data cache back to memory. The engine reads memory alone.
    fn clean_cache(&mut self);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bank {
    First,
    Second,
}

impl Bank {
    const fn bit(self) -> u32 {
        match self {
            Self::First => 1 << 2,
            Self::Second => 1 << 3,
        }
    }

    pub const fn other(self) -> Self {
        match self {
            Self::First => Self::Second,
            Self::Second => Self::First,
        }
    }
}

/// The stream runs through both in turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Banks {
    pub first: Part,
    pub second: Part,
}

impl Banks {
    const fn get(&self, bank: Bank) -> Part {
        match bank {
            Bank::First => self.first,
            Bank::Second => self.second,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Notice {
    BankDone(Bank),
    Coded,
    Decoded,
    Finished,
}

impl Notice {
    /// In stock's order.
    const ALL: [(u32, Self); 6] = [
        (9, Self::BankDone(Bank::First)),
        (10, Self::BankDone(Bank::Second)),
        (12, Self::Coded),
        (11, Self::Decoded),
        (15, Self::Finished),
        (13, Self::Finished),
    ];
}

fn wait<P: Port>(port: &mut P, reads: u32) {
    for _ in 0..reads {
        port.read(MODE);
    }
}

fn reset<P: Port>(port: &mut P) {
    port.write(COMMAND, RESET);
    wait(port, RESET_READS);
}

/// For a picture, which the engine takes from memory.
fn command<P: Port>(port: &mut P, picture: u32) {
    if !cfg!(movie_control_no_clean) {
        port.clean_cache();
    }
    port.write(COMMAND, picture);
}

fn set_banks<P: Port>(port: &mut P, banks: &Banks) {
    port.write(FIRST_BANK, banks.first.at.0);
    port.write(SECOND_BANK, banks.second.at.0);
    port.write(FIRST_BANK_BYTES, banks.first.bytes);
    port.write(SECOND_BANK_BYTES, banks.second.bytes);
}

fn take_notice<P: Port>(port: &mut P) -> Option<Notice> {
    port.read(NOTICES);
    wait(port, NOTICE_READS);
    let pending = port.read(NOTICES);
    let (bit, notice) = Notice::ALL.into_iter().find(|(bit, _)| pending & 1 << bit != 0)?;
    port.write(NOTICES, 1 << bit);
    Some(notice)
}

/// For notices that nobody waits for.
pub fn discard_notices<P: Port>(port: &mut P) {
    let pending = port.read(NOTICES);
    port.write(NOTICES, pending);
}

fn position<P: Port>(port: &mut P) -> (Bank, u32) {
    let offset = port.read(OFFSET);
    let bank = if port.read(BANKS) & IN_USE == 0 { Bank::First } else { Bank::Second };
    (bank, offset)
}

fn release<P: Port>(port: &mut P, bank: Bank) {
    let kept = port.read(BANKS) & (1 | IN_USE);
    port.write(BANKS, kept | 1 << 4 | bank.bit());
}

fn setup(format: Format, limit: u16) -> [(u32, u32); 19] {
    let (size, rate) = (format.size(), format.rate());
    let hidden = size.coded_height() > size.height();
    let limit = u32::from(limit);
    let named_rate = match rate {
        Rate::Sixty => 59,
        Rate::Thirty => 29,
        Rate::TwentyFour => 24,
    };
    let cropped = if hidden { 1 << 15 } else { 0 };
    let crop_below = if hidden { u32::from(size.coded_height() - size.height()) / 2 } else { 0 };
    [
        (0xe00, size.width().into()),
        (0xe04, u32::from(size.coded_height()) | 1 << 13),
        (0xe08, limit),
        (0xe0c, named_rate),
        (0xe10, rate.pictures() / 2),
        (0xe14, rate.pictures()),
        (0xe18, 0),
        (0xe1c, 0),
        (0xe20, (limit / 8 + 1).min(0xfff)),
        (0xe24, limit * 3 / 2 & 0xffff),
        (0xe30, 100),
        (0xe34, level(format).into()),
        (0xe38, cropped),
        (0xe3c, 0),
        (0xe40, 0),
        (0xe44, crop_below),
        (0xe48, 1 << 10),
        (0xe94, 0x348),
        (0xea0, 1 << 8),
    ]
}

/// H.264 level times ten.
pub const fn level(format: Format) -> u8 {
    match (format.size(), format.rate()) {
        (Size::Full, Rate::Sixty) => 42,
        (Size::Full, Rate::Thirty) => 41,
        (Size::Full, Rate::TwentyFour) => 40,
        (Size::Hd, Rate::Sixty | Rate::Thirty) => 32,
        (Size::Hd, Rate::TwentyFour) => 31,
        (Size::Vga, _) => 30,
    }
}

/// Stock's value for [`BLOCKS`], from its table at `0xd9b22c`.
const fn blocks(format: Format) -> u32 {
    let (blocks_a_second, parts) = match level(format) {
        30 => (40_500, 2),
        31 => (108_000, 4),
        32 => (216_000, 4),
        40 => (245_760, 4),
        41 => (245_760, 2),
        _ => (522_240, 2),
    };
    blocks_a_second / format.rate().pictures() / parts
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source(pub [BusAddress; 3]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamFault {
    /// The first picture came without them.
    NoParameterSets,
    Malformed,
}

pub struct Coder<P> {
    port: P,
    format: Format,
    banks: Banks,
    sets: Option<ParameterSets>,
    last: Option<Source>,
}

pub struct Coding<P> {
    coder: Coder<P>,
    bank: Bank,
    offset: u32,
    crossed: bool,
}

pub struct Finishing<P>(P);

pub enum CodingStep<P> {
    Busy(Coding<P>),
    /// `done` is a bank to release when the picture has been copied.
    Done { coder: Coder<P>, picture: Result<Coded, StreamFault>, done: Option<Bank> },
}

pub enum FinishStep<P> {
    Busy(Finishing<P>),
    Done(P),
}

impl<P: Port> Coder<P> {
    /// `limit` is stock's rate value for the format.
    pub fn start(mut port: P, format: Format, limit: u16, banks: Banks) -> Self {
        reset(&mut port);
        for (offset, value) in setup(format, limit) {
            let crop = matches!(offset, 0xe38..=0xe44);
            if !crop || format.size().coded_height() > format.size().height() {
                port.write(Register(0xfff6_0000 + offset), value);
            }
        }
        set_banks(&mut port, &banks);
        port.write(Register(0xfff6_0444), 0);
        port.write(Register(0xfff6_0440), 0);
        port.write(BANKS, BANKS_ON);
        port.write(NOTICES, 0xffd6);
        Self { port, format, banks, sets: None, last: None }
    }

    pub fn code(mut self, source: Source) -> Coding<P> {
        self.set_picture(source);
        self.last = Some(source);
        let (bank, offset) = position(&mut self.port);
        command(&mut self.port, CODE);
        Coding { coder: self, bank, offset, crossed: false }
    }

    fn set_picture(&mut self, source: Source) {
        let kept = self.port.read(BLOCKS) & !0xfffe;
        self.port.write(BLOCKS, kept | blocks(self.format) << 1);
        for (index, address) in source.0.into_iter().enumerate() {
            self.port.write(Register(PICTURES + 4 * index as u32), address.0);
        }
    }

    pub fn release(&mut self, bank: Bank) {
        release(&mut self.port, bank);
    }

    pub const fn parameter_sets(&self) -> Option<&ParameterSets> {
        self.sets.as_ref()
    }

    pub fn finish(mut self) -> Finishing<P> {
        self.port.write(COMMAND, FINISH);
        // Stock's order: the clip does not get this picture, and an engine that has finished is not started again.
        if let Some(source) = self.last {
            self.set_picture(source);
            if self.port.read(NOTICES) & FINISHED == 0 {
                command(&mut self.port, CODE);
            }
        }
        Finishing(self.port)
    }

    fn picture(&mut self, bank: Bank, offset: u32, bytes: u32) -> Result<Coded, StreamFault> {
        const WINDOW: usize = 128;
        let whole = self.split(bank, offset, bytes);
        let mut window = [0; WINDOW];
        let shown = WINDOW.min(bytes as usize);
        let first = shown.min(whole.first.bytes as usize);
        self.port.fetch(whole.first.at, &mut window[..first]);
        if let Some(second) = whole.second.filter(|_| first < shown) {
            self.port.fetch(second.at, &mut window[first..shown]);
        }
        let skipped = self.take_sets(&window[..shown])?;
        if self.sets.is_none() {
            return Err(StreamFault::NoParameterSets);
        }
        let size = self.banks.get(bank).bytes;
        let start = offset + skipped;
        Ok(if start < size { self.split(bank, start, bytes - skipped) } else { self.split(bank.other(), start - size, bytes - skipped) })
    }

    fn split(&self, bank: Bank, offset: u32, bytes: u32) -> Coded {
        let from = self.banks.get(bank);
        let first = bytes.min(from.bytes - offset);
        let second = (first < bytes).then(|| Part { at: self.banks.get(bank.other()).at, bytes: bytes - first });
        Coded { first: Part { at: BusAddress(from.at.0 + offset), bytes: first }, second }
    }

    /// Bytes before the picture itself.
    fn take_sets(&mut self, stream: &[u8]) -> Result<u32, StreamFault> {
        const START: [u8; 4] = [0, 0, 0, 1];
        const SEQUENCE: u8 = 7;
        const PICTURE: u8 = 8;
        let mut at = 0;
        let (mut sequence, mut picture) = (None, None);
        loop {
            let unit = stream[at..].strip_prefix(&START).ok_or(StreamFault::Malformed)?;
            let kind = unit.first().ok_or(StreamFault::Malformed)? & 0x1f;
            if matches!(kind, 1 | 5) {
                break;
            }
            let length = unit.windows(START.len()).position(|four| four == START).ok_or(StreamFault::Malformed)?;
            match kind {
                SEQUENCE => sequence = Some(unit[..length].try_into().map_err(|_| StreamFault::Malformed)?),
                PICTURE => picture = Some(unit[..length].try_into().map_err(|_| StreamFault::Malformed)?),
                _ => return Err(StreamFault::Malformed),
            }
            at += START.len() + length;
        }
        if let (None, Some(sequence), Some(picture)) = (self.sets, sequence, picture) {
            self.sets = Some(ParameterSets { sequence, picture });
            for (index, letter) in b"GEMNI".iter().enumerate() {
                self.port.write(Register(0xfff6_0bd0 + 4 * index as u32), (*letter).into());
            }
        }
        Ok(at as u32)
    }
}

impl<P: Port> Coding<P> {
    pub fn interrupt(mut self) -> CodingStep<P> {
        match take_notice(&mut self.coder.port) {
            Some(Notice::BankDone(bank)) => {
                // A late one names the bank before, which has been given back.
                self.crossed |= bank == self.bank;
                CodingStep::Busy(self)
            }
            Some(Notice::Coded) => {
                let bits = self.coder.port.read(BITS_LOW) & 0xffff | self.coder.port.read(BITS_HIGH) << 16;
                let picture = self.coder.picture(self.bank, self.offset, bits.div_ceil(8));
                // The bank's own notice can come later than this one.
                let crossed = self.crossed || position(&mut self.coder.port).0 != self.bank;
                CodingStep::Done { coder: self.coder, picture, done: crossed.then_some(self.bank) }
            }
            _ => CodingStep::Busy(self),
        }
    }

    /// After [`PICTURE_LIMIT`].
    pub fn abandon(mut self) -> P {
        self.coder.port.write(COMMAND, RESET);
        self.coder.port
    }
}

impl<P: Port> Finishing<P> {
    pub fn interrupt(mut self) -> FinishStep<P> {
        match take_notice(&mut self.0) {
            Some(Notice::Finished) => FinishStep::Done(self.0),
            _ => FinishStep::Busy(self),
        }
    }

    pub fn abandon(mut self) -> P {
        self.0.write(COMMAND, RESET);
        self.0
    }
}

pub struct Decoder<P>(P);

pub struct Decoding<P>(P);

pub enum DecodingStep<P> {
    Busy(Decoding<P>),
    /// The bank has been read and wants the next part of the stream. The picture is still open.
    Refill { decoding: Decoding<P>, bank: Bank },
    Done { decoder: Decoder<P>, picture: BusAddress },
}

impl<P: Port> Decoder<P> {
    /// The engine fills the three `pictures` in turn. The first parts of the stream are in the banks.
    pub fn start(mut port: P, pictures: [BusAddress; 3], banks: Banks) -> Self {
        const SLOTS: u32 = 3;
        reset(&mut port);
        for (index, address) in pictures.into_iter().chain([BusAddress(0)]).enumerate() {
            port.write(Register(PICTURES + 4 * index as u32), address.0);
        }
        port.write(Register(0xfff6_0f14), 0xf7f9);
        port.write(Register(0xfff6_0f18), 0xd8ff);
        port.write(Register(0xfff6_0f1c), SLOTS);
        set_banks(&mut port, &banks);
        port.write(BANKS, BANKS_ON);
        port.write(NOTICES, 0xff6e);
        Self(port)
    }

    pub fn decode(mut self) -> Decoding<P> {
        position(&mut self.0);
        command(&mut self.0, DECODE);
        Decoding(self.0)
    }

    pub fn refilled(&mut self, bank: Bank) {
        release(&mut self.0, bank);
    }

    /// Stock does not wait for the answer.
    pub fn finish(mut self) -> P {
        self.0.write(COMMAND, STOP_DECODING);
        self.0
    }
}

impl<P: Port> Decoding<P> {
    pub fn interrupt(mut self) -> DecodingStep<P> {
        match take_notice(&mut self.0) {
            Some(Notice::BankDone(bank)) => DecodingStep::Refill { decoding: self, bank },
            Some(Notice::Decoded) => {
                let slot = self.0.read(DECODED) & 0xf;
                let picture = BusAddress(self.0.read(Register(PICTURES + 4 * slot)));
                DecodingStep::Done { decoder: Decoder(self.0), picture }
            }
            _ => DecodingStep::Busy(self),
        }
    }

    pub fn refilled(&mut self, bank: Bank) {
        release(&mut self.0, bank);
    }

    /// After [`PICTURE_LIMIT`].
    pub fn abandon(mut self) -> P {
        self.0.write(COMMAND, RESET);
        self.0
    }
}
