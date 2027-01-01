//! The retained engine's SD0 host and declared blank SDHC card
//! (`emulator/sd_card.py`, `SDCardController`). Card identity, capacity and
//! transfer latency are declared, unmeasured inputs; MMC, UHS/tuning and
//! erase refuse. The `0xfff5002c` clock word keeps the law of the plan's
//! former `sd_clocks` node, FujiMod's `sdhci::Clocks`: stable after
//! `clock_ticks`, bits 3-5 refused.
//!
//! The interrupt line is a level, high while a status bit is set with both
//! its status and signal enables. The retained host pulses it once per
//! status event.
//!
//! Not ported: the retained host's check of the interrupt controller's
//! line-78 programming.
//!
//! [`SdHost::inject`] fails chosen CMD18 reads. A failed read moves no data. [`SdHost::fail_writes`] fails CMD25 writes to a
//! range of sectors.

use crate::run::NodeName;
use fujimod_emulator_devices::exr2::gpio::Pads;
use fujimod_emulator_devices::graph::Mapping;
use fujimod_emulator_devices::parts::pins::{InputPins, Pin};
use fujimod_emulator_devices::parts::sd_card::{self, Card, SECTOR};
use fujimod_emulator_devices::{Cx, Device};
use fujimod_emulator_exr2_plan::{Adapter, Resources};
use fujimod_emulator_ip::sdhci::Clocks;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::num::{NonZeroU32, NonZeroU64};
use std::path::Path;

pub const IMPLEMENTATION: &str = "xm1-retained-sd-host";
const BASE: u64 = 0xfff5_0000;
/// The three catalog windows: registers, status/enables, vendor words.
const WINDOWS: [(u64, u64); 3] = [(BASE, 0x30), (BASE + 0x30, 0x10), (BASE + 0x100, 8)];
const CLOCK: u64 = 0x2c;
const DRAM_ALIAS: u64 = 0x4000_0000;
const DRAM_APERTURE_BYTES: u64 = 0x2000_0000;
/// Register bases bound by the run document's provenance.
pub const REGISTERS: [u32; 29] = {
    const OFFSETS: [u32; 29] = [
        0, 4, 6, 8, 0xa, 0xc, 0xe, 0x10, 0x12, 0x14, 0x16, 0x18, 0x1a, 0x1c, 0x1e, 0x20, 0x24, 0x28, 0x2c, 0x2e,
        0x30, 0x32, 0x34, 0x36, 0x38, 0x3a, 0x3e, 0x100, 0x104,
    ];
    let mut registers = [0; 29];
    let mut index = 0;
    while index < OFFSETS.len() {
        registers[index] = BASE as u32 + OFFSETS[index];
        index += 1;
    }
    registers
};
const HISTORY: usize = 1024;

fn halfword(offset: u64) -> bool {
    matches!(offset, 4 | 6 | 8 | 10 | 12 | 14 | 0x28 | 0x2e | 0x30 | 0x32 | 0x34 | 0x36 | 0x38 | 0x3a | 0x3e | 0x100 | 0x104)
        || (16..32).contains(&offset) && offset % 2 == 0
}

fn word(offset: u64) -> bool {
    matches!(offset, 0 | 8 | 12 | 0x10 | 0x20 | 0x24)
}

fn command_word(command: u8) -> Option<u32> {
    Some(match command {
        0 => 0,
        2 => 0x0209_0000,
        3 => 0x031a_0000,
        6 => 0x063a_0011,
        7 => 0x071b_0000,
        8 => 0x081a_0000,
        9 => 0x0909_0000,
        12 => 0x0cdb_0000,
        13 => 0x0d1a_0000,
        16 => 0x101a_0000,
        17 => 0x113a_0011,
        18 => 0x123a_0037,
        25 => 0x193a_0027,
        55 => 0x371a_0000,
        _ => return None,
    })
}

fn application_word(command: u8) -> Option<u32> {
    Some(match command {
        6 => 0x061a_0000,
        13 => 0x0d3a_0011,
        41 => 0x2902_0000,
        42 => 0x2a1a_0000,
        51 => 0x333a_0011,
        _ => return None,
    })
}

/// The interrupt the host raises on its owner core.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Irq {
    core: usize,
    line: u32,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    irq: Irq,
    /// Card detect, low when a card is present.
    detect: Pin,
    /// Write protect, high when the card is protected.
    protect: Pin,
    ram_bytes: u64,
    transfer_ticks: u64,
    clock_ticks: u64,
    sectors: u32,
    max_dirty_sectors: usize,
    rca: u16,
}

/// Where a retained card's sectors came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaImage {
    pub path: String,
    pub sha256: String,
    pub sectors: u64,
    pub nonzero_sectors: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct SectorAddress(pub u32);

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(try_from = "u32")]
pub struct SectorCount(u32);

const MAX_MEDIA_READ_SECTORS: u32 = 512;

impl TryFrom<u32> for SectorCount {
    type Error = String;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        if (1..=MAX_MEDIA_READ_SECTORS).contains(&value) {
            Ok(Self(value))
        } else {
            Err(format!("media read count must be 1..{MAX_MEDIA_READ_SECTORS} sectors"))
        }
    }
}

impl SectorCount {
    pub fn get(self) -> u32 {
        self.0
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct MediaRead {
    pub first: SectorAddress,
    pub count: SectorCount,
    pub bytes: Vec<u8>,
}

#[derive(Clone)]
pub struct RetainedCard {
    pub card: Card,
    pub image: MediaImage,
}

#[derive(Clone, Debug)]
pub struct Contacts {
    pub gpio: NodeName,
    pub detect: Pin,
    pub protect: Pin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum CardState {
    Idle,
    Ready,
    Identification,
    Standby,
    Transfer,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
enum Response {
    Short(u32),
    Long([u8; 16]),
}

impl Response {
    fn bytes(&self) -> [u8; 16] {
        match self {
            Response::Short(value) => {
                let mut bytes = [0; 16];
                bytes[..4].copy_from_slice(&value.to_le_bytes());
                bytes
            }
            Response::Long(bytes) => *bytes,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
enum Data {
    None,
    Metadata(Vec<u8>),
    Sectors { first: u32, count: u32, write: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum PioState {
    CommandPending,
    BufferReady,
    SectorPending,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Pio {
    state: PioState,
    /// Words fed for a write sector, or the words of a read sector not yet taken.
    buffer: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Completion {
    Transfer,
    PioWriteSector,
    PioReadSector,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub(crate) struct DmaAddress(pub(crate) u32);

impl DmaAddress {
    fn bus(self) -> u64 {
        u64::from(self.0)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Request {
    word: u32,
    command: u8,
    application: bool,
    argument: u32,
    response: Response,
    next_state: CardState,
    next_app: bool,
    block_length: u32,
    bus_width: u8,
    data: Data,
    pio: Option<Pio>,
    clock: u16,
    quantity: u32,
    cursor: u32,
    dma_start: DmaAddress,
    boundary_wait: bool,
    due: Option<(u64, Completion)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Finished {
    command: u8,
    application: bool,
    argument: u32,
    word: u32,
    quantity: u32,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
struct AcceptedWrites(u64);

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
struct AcceptedBytes(u64);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Counters {
    started: u64,
    completed: u64,
    /// Commands that ended in an error status.
    #[serde(default)]
    failed: u64,
    /// Status events that found an enabled signal.
    irqs: u64,
    dma_boundaries: u64,
    accepted_writes: AcceptedWrites,
    accepted_write_bytes: AcceptedBytes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReadFailure {
    /// The data CRC error interrupt.
    DataCrc,
    /// No interrupt; the host is idle again at once.
    Silent,
    /// The card leaves its socket: this command and every later one end in a command timeout.
    Pulled,
}

/// Fails the `read`-th CMD18 the guest issues, counted from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadFault {
    pub read: u64,
    pub failure: ReadFailure,
}

impl std::str::FromStr for ReadFault {
    type Err = String;

    /// `READ:data-crc`, `READ:silent` or `READ:pulled`.
    fn from_str(text: &str) -> Result<Self, String> {
        let refuse = || format!("SD read fault {text} is not READ:(data-crc|silent|pulled) with READ from 1");
        let (read, failure) = text.split_once(':').ok_or_else(refuse)?;
        let read = read.parse().ok().filter(|read| *read != 0).ok_or_else(refuse)?;
        let failure = match failure {
            "data-crc" => ReadFailure::DataCrc,
            "silent" => ReadFailure::Silent,
            "pulled" => ReadFailure::Pulled,
            _ => return Err(refuse()),
        };
        Ok(Self { read, failure })
    }
}

/// Ends the next `times` writes that touch `count` sectors from `first` in the data CRC error interrupt, or in no interrupt
/// at all. Each stores its sectors before `first` and no other.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WriteFault {
    pub first: u32,
    pub count: NonZeroU32,
    pub times: NonZeroU32,
    #[serde(default)]
    pub silent: bool,
}

impl WriteFault {
    /// The sectors stored of a write of `sectors` from `first`, if it touches the range.
    fn stored(&self, first: u32, sectors: u32) -> Option<u32> {
        (first < self.first.saturating_add(self.count.get()) && self.first < first.saturating_add(sectors)).then(|| self.first.saturating_sub(first))
    }

    fn spent_once(self) -> Option<Self> {
        NonZeroU32::new(self.times.get() - 1).map(|times| Self { times, ..self })
    }
}

impl std::str::FromStr for WriteFault {
    type Err = String;

    /// `FIRST:COUNT:TIMES[:silent]`.
    fn from_str(text: &str) -> Result<Self, String> {
        let refuse = || format!("SD write fault {text} is not FIRST:COUNT:TIMES[:silent] with COUNT and TIMES from 1");
        let (range, silent) = text.strip_suffix(":silent").map_or((text, false), |range| (range, true));
        let [first, count, times] = range.split(':').collect::<Vec<_>>().try_into().map_err(|_| refuse())?;
        Ok(Self {
            first: first.parse().map_err(|_| refuse())?,
            count: count.parse().map_err(|_| refuse())?,
            times: times.parse().map_err(|_| refuse())?,
            silent,
        })
    }
}

/// A command that ends in an error interrupt.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Failing {
    due: u64,
    errors: u16,
}

const ERROR_SUMMARY: u16 = 1 << 15;
const COMMAND_TIMEOUT: u16 = 1;
const DATA_CRC: u16 = 1 << 5;

/// Halfword register storage indexed by offset / 2, through `+0x106`.
#[derive(Clone, Serialize, Deserialize)]
struct Registers(#[serde(with = "fujimod_emulator_devices::checkpoint::array")] [u16; 132]);

impl Registers {
    fn get(&self, offset: u64) -> u16 {
        self.0[(offset / 2) as usize]
    }

    fn set(&mut self, offset: u64, value: u16) {
        self.0[(offset / 2) as usize] = value;
    }

    fn word(&self, offset: u64) -> u32 {
        u32::from(self.get(offset)) | u32::from(self.get(offset + 2)) << 16
    }

    fn put_word(&mut self, offset: u64, value: u32) {
        self.set(offset, value as u16);
        self.set(offset + 2, (value >> 16) as u16);
    }

    fn or(&mut self, offset: u64, bits: u16) {
        self.set(offset, self.get(offset) | bits);
    }
}

/// When a declared pull takes the card out: once this many write or read commands have ended, or in place of the first write or
/// read command that touches a range of first sector and count.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CardPull { AfterWrites(u32), AtWriteIn(u32, u32), AfterReads(u32), AtReadIn(u32, u32) }

pub struct SdHost {
    options: Options,
    contacts: Box<dyn InputPins>,
    gpio: NodeName,
    card: Card,
    image: Option<MediaImage>,
    regs: Registers,
    /// The guest-written `+0x2c` control, without the stable bit.
    clock: u16,
    clocks: Clocks,
    state: CardState,
    block_length: u32,
    bus_width: u8,
    application_pending: bool,
    request: Option<Request>,
    response: [u8; 16],
    counters: Counters,
    history: Vec<Finished>,
    /// The level last driven on the interrupt line.
    line_high: bool,
    faults: Vec<ReadFault>,
    /// CMD18 commands accepted.
    reads: u64,
    pulled: bool,
    /// Put back and not yet selected: the card leaves commands for a selected card unanswered. No checkpoint holds it.
    returned: bool,
    failing: Option<Failing>,
    pull: Option<CardPull>,
    write_fault: Option<WriteFault>,
    write_ticks: Option<NonZeroU64>,
    /// A declared fault ended the last PIO write. Until the next command the host drops what is written to the data port.
    write_failed: bool,
}

impl SdHost {
    fn new(options: Options, contacts: Box<dyn InputPins>, gpio: NodeName) -> Result<Self, String> {
        if options.transfer_ticks == 0 || options.rca == 0 || options.ram_bytes == 0 || options.max_dirty_sectors > MAX_CARD_SECTORS_HELD {
            return Err(format!("SD host requires a positive latency, RCA and DRAM extent and at most {MAX_CARD_SECTORS_HELD} dirty sectors"));
        }
        options.detect.validate()?;
        options.protect.validate()?;
        if options.detect == options.protect {
            return Err("SD detect and protect must use distinct pads".into());
        }
        let card = Card::new(sd_card::Options { sectors: options.sectors, max_dirty_sectors: options.max_dirty_sectors })?;
        let clocks = Clocks::new(&[(BASE + CLOCK, options.clock_ticks)])?;
        Ok(Self {
            options,
            contacts,
            gpio,
            card,
            image: None,
            regs: Registers([0; 132]),
            clock: 0,
            clocks,
            state: CardState::Idle,
            block_length: 512,
            bus_width: 1,
            application_pending: false,
            request: None,
            response: [0; 16],
            counters: Counters::default(),
            history: Vec::new(),
            line_high: false,
            faults: Vec::new(),
            reads: 0,
            pulled: false,
            returned: false,
            failing: None,
            pull: None,
            write_fault: None,
            write_ticks: None,
            write_failed: false,
        })
    }

    /// Takes the card out at `pull`. No checkpoint holds the declaration.
    pub fn pull(&mut self, pull: CardPull) -> Result<(), String> {
        if self.pulled || !self.present()? || matches!(pull, CardPull::AfterWrites(0) | CardPull::AfterReads(0)) {
            return Err("a card pull needs a card and a command".into());
        }
        self.pull = Some(pull);
        Ok(())
    }

    pub fn pull_pending(&self) -> bool { self.pull.is_some() }

    /// The pulled card again, as after power-on; the detect pad is the board's to move.
    pub fn push_back(&mut self) -> Result<(), String> {
        if !self.pulled || self.request.is_some() {
            return Err("only a pulled card can be put back".into());
        }
        self.pulled = false;
        self.returned = true;
        self.state = CardState::Idle;
        self.block_length = 512;
        self.bus_width = 1;
        self.application_pending = false;
        Ok(())
    }

    pub fn inject(&mut self, faults: Vec<ReadFault>) {
        self.faults = faults;
    }

    /// Replaces an earlier declaration. No checkpoint holds it.
    pub fn fail_writes(&mut self, fault: WriteFault) {
        self.write_fault = Some(fault);
    }

    /// Each later write command takes this long in place of the options' time. No checkpoint holds it.
    pub fn slow_writes(&mut self, ticks: Option<NonZeroU64>) {
        self.write_ticks = ticks;
    }

    pub fn write_fault_pending(&self) -> bool { self.write_fault.is_some() }

    /// An injected fault took the card out; the detect pad is the board's to move.
    pub fn pulled(&self) -> bool {
        self.pulled
    }

    /// Replaces the medium of an unexecuted host with a retained card.
    pub fn insert(&mut self, retained: RetainedCard) -> Result<(), String> {
        if self.request.is_some() || retained.card.sectors() != self.options.sectors {
            return Err("retained SD medium differs from the declared card or the host is busy".into());
        }
        self.card = retained.card;
        self.image = Some(retained.image);
        Ok(())
    }

    pub fn contacts(&self) -> Contacts {
        Contacts { gpio: self.gpio.clone(), detect: self.options.detect, protect: self.options.protect }
    }

    pub fn card(&self) -> &Card {
        &self.card
    }

    pub fn read_sectors(&self, first: SectorAddress, count: SectorCount) -> Result<MediaRead, String> {
        if !self.present()? {
            return Err("media read requires an inserted card".into());
        }
        if u64::from(first.0) + u64::from(count.get()) > u64::from(self.card.sectors()) {
            return Err("media read end exceeds the current card capacity".into());
        }
        let mut bytes = vec![0; count.get() as usize * SECTOR];
        self.card.read_bytes(u64::from(first.0) * SECTOR as u64, &mut bytes)?;
        Ok(MediaRead { first, count, bytes })
    }

    pub fn present(&self) -> Result<bool, String> {
        Ok(!self.contacts.level(self.options.detect)?)
    }

    fn protected(&self) -> Result<bool, String> {
        self.contacts.level(self.options.protect)
    }

    // The DMA bus owns permission and alias resolution, including the reset ROM overlay at zero.
    fn validate_dma(&self, address: DmaAddress, length: u32) -> Result<(), String> {
        let bus = address.bus();
        let offset = if (DRAM_ALIAS..DRAM_ALIAS + DRAM_APERTURE_BYTES).contains(&bus) { bus - DRAM_ALIAS } else { bus };
        if bus & 3 != 0 || !(1..=0x200_0000).contains(&length)
            || offset + u64::from(length) > self.options.ram_bytes.min(DRAM_APERTURE_BYTES) {
            return Err("SD DMA address/quantity exceeds aligned modeled DRAM".into());
        }
        Ok(())
    }

    fn r1(&self, application: bool) -> u32 {
        let state = self.state as u32;
        state << 9 | if self.state == CardState::Transfer { 0x100 } else { 0 } | if application { 0x20 } else { 0 }
    }

    fn csd(&self) -> [u8; 16] {
        let value = 1u128 << 126
            | 0x0e << 112
            | 0x32 << 96
            | 0x515 << 84
            | 9 << 80
            | u128::from(self.card.sectors() / 1024 - 1) << 48
            | 1 << 46
            | 0x7f << 39
            | 9 << 22
            | 1;
        (value >> 8).to_le_bytes()
    }

    fn asserted(&self) -> bool {
        let normal = self.regs.get(0x30) & self.regs.get(0x34) & self.regs.get(0x38);
        let error = self.regs.get(0x32) & self.regs.get(0x36) & self.regs.get(0x3a);
        normal != 0 || error != 0
    }

    /// After a status event.
    fn signal(&mut self, cx: &mut Cx<'_>) -> Result<(), String> {
        if self.asserted() {
            self.counters.irqs += 1;
        }
        self.drive(cx)
    }

    fn drive(&mut self, cx: &mut Cx<'_>) -> Result<(), String> {
        let high = self.asserted();
        if high != self.line_high {
            cx.set_core_irq(self.options.irq.core, self.options.irq.line, high)?;
            self.line_high = high;
        }
        Ok(())
    }

    fn plan(&self, word: u32, argument: u32) -> Result<Request, String> {
        let command = (word >> 24 & 0x3f) as u8;
        let application = self.application_pending && command != 55;
        let expected = if application { application_word(command) } else { command_word(command) };
        let pio = !application && matches!((command, word), (17, 0x113a_0010) | (18, 0x123a_0036) | (25, 0x193a_0026));
        if expected != Some(word) && !pio {
            let kind = if application { "ACMD" } else { "CMD" };
            return Err(format!("Unsupported SD {kind}{command} word {word:#x}"));
        }
        let rca = u32::from(self.options.rca) << 16;
        let mut response = Response::Short(self.r1(false));
        let mut next_state = self.state;
        let mut next_app = false;
        let mut block_length = self.block_length;
        let mut bus_width = self.bus_width;
        let mut data = Data::None;
        let refuse = |reason: &str| Err::<Request, String>(reason.to_owned());
        match command {
            0 => {
                if argument != 0 {
                    return refuse("SD CMD0 requires argument0");
                }
                response = Response::Short(0);
                next_state = CardState::Idle;
                block_length = 512;
                bus_width = 1;
            }
            8 => {
                if self.state != CardState::Idle || argument != 0x1aa {
                    return refuse("SDHC CMD8 requires idle/voltage-pattern1AA");
                }
                response = Response::Short(0x1aa);
            }
            55 => {
                if ![0, rca].contains(&argument)
                    || !matches!(self.state, CardState::Idle | CardState::Standby | CardState::Transfer)
                {
                    return refuse("SD CMD55 has unsupported RCA/card state");
                }
                response = Response::Short(self.r1(true));
                next_app = true;
            }
            41 if application => {
                if self.state != CardState::Idle || !matches!(argument, 0x4010_0000 | 0x4110_0000) {
                    return refuse("SDHC ACMD41 requires recovered HCS/OCR request");
                }
                response = Response::Short(0xc010_0000);
                next_state = CardState::Ready;
            }
            2 => {
                if self.state != CardState::Ready || argument != 0 {
                    return refuse("SD CMD2 requires ready/argument0");
                }
                let cid = u128::from_be_bytes(*b"\xfeMCVIRT0\x10\x12\x34\x56\x78\x01\xaa\xff");
                response = Response::Long((cid >> 8).to_le_bytes());
                next_state = CardState::Identification;
            }
            3 => {
                if self.state != CardState::Identification || argument != 0 {
                    return refuse("SD CMD3 requires identification/argument0");
                }
                response = Response::Short(rca | 3 << 9);
                next_state = CardState::Standby;
            }
            9 => {
                if self.state != CardState::Standby || argument != rca {
                    return refuse("SD CMD9 requires standby/assigned RCA");
                }
                response = Response::Long(self.csd());
            }
            7 => {
                if !matches!(self.state, CardState::Standby | CardState::Transfer) || ![0, rca].contains(&argument) {
                    return refuse("SD CMD7 requires assigned RCA or deselection");
                }
                next_state = if argument != 0 { CardState::Transfer } else { CardState::Standby };
                response = Response::Short(if argument != 0 { 0x900 } else { 0x600 });
            }
            _ if self.state != CardState::Transfer => return refuse("SD selected-card command before CMD7"),
            16 => {
                if ![8, 64, 512].contains(&argument) {
                    return refuse("SD recovered block lengths are8/64/512");
                }
                block_length = argument;
            }
            42 if application => {
                if argument != 0 {
                    return refuse("SD ACMD42 only disconnects card-detect pull-up");
                }
            }
            6 if application => {
                if argument != 2 {
                    return refuse("SD ACMD6 only selects recovered four-bit mode");
                }
                bus_width = 4;
            }
            13 if application => {
                if argument != 0 || self.block_length != 64 || self.bus_width != 4 {
                    return refuse("SD ACMD13 requires four-bit/64-byte status request");
                }
                let mut status = vec![0; 64];
                status[0] = 0x80;
                status[10] = 0x70;
                data = Data::Metadata(status);
            }
            51 if application => {
                if argument != 0 || self.block_length != 8 {
                    return refuse("SD ACMD51 requires eight-byte SCR request");
                }
                data = Data::Metadata(vec![2, 5, 0, 0, 0, 0, 0, 0]);
            }
            6 => {
                if argument != 1 || self.block_length != 64 {
                    return refuse("SD CMD6 only supports default-speed capability check");
                }
                let mut switch = vec![0; 64];
                switch[13] = 1;
                data = Data::Metadata(switch);
            }
            17 | 18 | 25 => {
                if self.block_length != 512 {
                    return refuse("SD sector transaction before restored512-byte block length");
                }
                if command == 25 && self.protected()? {
                    return refuse("SD sector write requires an unprotected declared card");
                }
                let count = match (command, self.regs.get(6)) {
                    (17, 1) => 1,
                    (17, _) => return refuse("SD CMD17 requires one block"),
                    (_, 0) => 65536,
                    (_, count) => u32::from(count),
                };
                self.card.range(argument, count)?;
                data = Data::Sectors { first: argument, count, write: command == 25 };
            }
            12 => {
                if argument != 0 {
                    return refuse("SD CMD12 requires argument0");
                }
            }
            13 => {
                if argument != rca {
                    return refuse("SD CMD13 requires assigned RCA");
                }
            }
            _ => return refuse("SD command class not implemented"),
        }
        Ok(Request {
            word,
            command,
            application,
            argument,
            response,
            next_state,
            next_app,
            block_length,
            bus_width,
            data,
            pio: pio.then(|| Pio { state: PioState::CommandPending, buffer: Vec::new() }),
            clock: 0,
            quantity: 0,
            cursor: 0,
            dma_start: DmaAddress(0),
            boundary_wait: false,
            due: None,
        })
    }

    fn schedule(&self, cx: &mut Cx<'_>, request: &mut Request, completion: Completion) -> Result<(), String> {
        self.schedule_in(cx, request, completion, self.options.transfer_ticks)
    }

    fn schedule_in(&self, cx: &mut Cx<'_>, request: &mut Request, completion: Completion, ticks: u64) -> Result<(), String> {
        let at = cx.now().checked_add(ticks).ok_or("SD deadline overflow")?;
        request.due = Some((at, completion));
        cx.schedule(at, 0);
        Ok(())
    }

    fn fail_after_latency(&mut self, cx: &mut Cx<'_>, errors: u16) -> Result<(), String> {
        let due = cx.now().checked_add(self.options.transfer_ticks).ok_or("SD deadline overflow")?;
        self.failing = Some(Failing { due, errors });
        cx.schedule(due, 0);
        Ok(())
    }

    fn accept(&mut self, word: u32) {
        self.write_failed = false;
        self.regs.set(12, word as u16);
        self.regs.set(14, (word >> 16) as u16);
        self.counters.started += 1;
    }

    fn start(&mut self, cx: &mut Cx<'_>, word: u32) -> Result<(), String> {
        if !self.pulled && !self.present()? || self.request.is_some() || self.failing.is_some() {
            return Err("SD command while absent or prior transaction pending".into());
        }
        if self.clock & 5 != 5 || self.regs.get(0x28) & 0x100 == 0 {
            return Err("SD command before stock clock and host-power setup".into());
        }
        if self.pulled {
            self.accept(word);
            return self.fail_after_latency(cx, COMMAND_TIMEOUT);
        }
        let argument = self.regs.word(8);
        self.returned &= self.state != CardState::Transfer;
        if self.returned && matches!(word >> 24 & 0x3f, 12 | 13 | 17 | 18 | 25) {
            self.accept(word);
            return self.fail_after_latency(cx, COMMAND_TIMEOUT);
        }
        let mut request = self.plan(word, argument)?;
        let data = !matches!(request.data, Data::None);
        if data && self.regs.get(0x34) & 2 == 0
            || self.regs.get(0x30) != 0
            || self.regs.get(0x32) != 0
        {
            return Err("SD command requires cleared status and enabled completion status".into());
        }
        let quantity = match &request.data {
            Data::None => 0,
            Data::Metadata(bytes) => bytes.len() as u32,
            Data::Sectors { count, .. } => count * SECTOR as u32,
        };
        let address = DmaAddress(self.regs.word(0));
        if data {
            let sectors = matches!(request.data, Data::Sectors { .. });
            if u32::from(self.regs.get(4) & 0xfff) != if sectors { SECTOR as u32 } else { quantity } {
                return Err("SD block-size differs from the command payload".into());
            }
            if self.regs.get(0x28) & 0x18 != 0 {
                return Err("SD DMA mode is not the recovered SDMA path".into());
            }
            if request.pio.is_some() {
                let status = if request.command == 25 { 0x13 } else { 0x23 };
                if self.regs.get(0x34) & status != status {
                    return Err("SD PIO requires command/data/directional buffer-ready status".into());
                }
                if let Data::Sectors { first, count, write: true } = request.data {
                    self.card
                        .reserve_write(first, count)
                        .map_err(|_| self.full())?;
                }
            } else {
                self.validate_dma(address, quantity)?;
                let boundary = 4096u32 << (self.regs.get(4) >> 12 & 7);
                if quantity > boundary - address.0 % boundary && self.regs.get(0x34) & 8 == 0 {
                    return Err("SDMA boundary crossing requires enabled DMA status".into());
                }
            }
            if let (Data::Sectors { first, write: true, .. }, None) = (&request.data, &request.pio) {
                let alignment = if address.bus() & DRAM_ALIAS != 0 { 7 } else { 31 };
                if address.0 & alignment != 0 {
                    return Err("SD sector-write address is outside stock SDMA alignment".into());
                }
                let source = cx.ram_bytes(address.bus(), quantity as usize)?;
                self.preflight_write(*first, &source)?;
            }
        }
        if let (Some(CardPull::AtWriteIn(low, count)), Data::Sectors { first, count: sectors, write: true })
            | (Some(CardPull::AtReadIn(low, count)), Data::Sectors { first, count: sectors, write: false }) = (self.pull, &request.data)
            && *first < low.saturating_add(count) && low < first.saturating_add(*sectors) {
            self.pull = None;
            self.pulled = true;
            self.accept(word);
            return self.fail_after_latency(cx, COMMAND_TIMEOUT);
        }
        if let (Some(fault), Data::Sectors { first, count, write: true }, None) = (self.write_fault, &request.data, &request.pio)
            && let Some(stored) = fault.stored(*first, *count) {
            if stored != 0 {
                let bytes = cx.ram_bytes(address.bus(), stored as usize * SECTOR)?;
                self.card.write_bytes(u64::from(*first) * SECTOR as u64, &bytes)?;
            }
            self.write_fault = fault.spent_once();
            self.accept(word);
            return if fault.silent { Ok(()) } else { self.fail_after_latency(cx, DATA_CRC) };
        }
        if request.command == 18 {
            self.reads += 1;
            if let Some(fault) = self.faults.iter().find(|fault| fault.read == self.reads).copied() {
                self.accept(word);
                return match fault.failure {
                    ReadFailure::DataCrc => self.fail_after_latency(cx, DATA_CRC),
                    ReadFailure::Silent => Ok(()),
                    ReadFailure::Pulled => {
                        self.pulled = true;
                        self.fail_after_latency(cx, COMMAND_TIMEOUT)
                    }
                };
            }
        }
        request.clock = self.clock;
        request.quantity = quantity;
        request.dma_start = address;
        let ticks = match request.data {
            Data::Sectors { write: true, .. } => self.write_ticks.map_or(self.options.transfer_ticks, NonZeroU64::get),
            _ => self.options.transfer_ticks,
        };
        self.schedule_in(cx, &mut request, Completion::Transfer, ticks)?;
        self.request = Some(request);
        self.accept(word);
        Ok(())
    }

    fn full(&self) -> String {
        format!("the card's writes exceed max_dirty_sectors, {} nonzero sectors with the image's own; the run document can raise it to {MAX_CARD_SECTORS_HELD}",
            self.options.max_dirty_sectors)
    }

    /// Refuses a whole SDMA write whose sectors would exceed the dirty-sector bound.
    fn preflight_write(&self, first: u32, source: &[u8]) -> Result<(), String> {
        let count = (source.len() / SECTOR) as u32;
        let inside = self.card.nonzero_sectors().filter(|(lba, _)| (first..first + count).contains(lba)).count();
        let written = source.chunks(SECTOR).filter(|block| block.iter().any(|b| *b != 0)).count();
        if self.card.dirty_sectors() - inside + written > self.options.max_dirty_sectors {
            return Err(self.full());
        }
        Ok(())
    }

    fn check(&self, request: &Request) -> Result<(), String> {
        if !self.present()? {
            return Err("SD card/profile changed during an active transaction".into());
        }
        if self.clock != request.clock {
            return Err("SD clock changed during an active transaction".into());
        }
        if request.command == 25 && self.protected()? {
            return Err("SD write became protected during an active transaction".into());
        }
        Ok(())
    }

    fn complete(&mut self, cx: &mut Cx<'_>) -> Result<(), String> {
        if let Some(failing) = self.failing.take_if(|failing| failing.due <= cx.now()) {
            self.regs.or(0x32, failing.errors);
            self.regs.or(0x30, ERROR_SUMMARY);
            self.counters.failed += 1;
            return self.signal(cx);
        }
        let Some(mut request) = self.request.take() else {
            return Ok(());
        };
        let Some((_, completion)) = request.due.filter(|(at, _)| *at <= cx.now()) else {
            self.request = Some(request);
            return Ok(());
        };
        request.due = None;
        let checked = self.check(&request);
        if let Err(error) = checked {
            self.request = Some(request);
            return Err(error);
        }
        match completion {
            Completion::Transfer => self.transfer(cx, request),
            Completion::PioWriteSector => self.pio_write_sector(cx, request),
            Completion::PioReadSector => self.pio_read_sector(cx, request),
        }
    }

    fn sectors_first(request: &Request) -> u32 {
        match request.data {
            Data::Sectors { first, .. } => first,
            _ => request.argument,
        }
    }

    fn transfer(&mut self, cx: &mut Cx<'_>, mut request: Request) -> Result<(), String> {
        if let Some(pio) = request.pio.as_mut() {
            self.response = request.response.bytes();
            pio.state = PioState::BufferReady;
            if matches!(request.data, Data::Sectors { write: false, .. }) {
                let mut sector = vec![0; SECTOR];
                self.card.read_bytes(u64::from(request.argument) * SECTOR as u64, &mut sector)?;
                pio.buffer = sector;
            }
            self.regs.or(0x30, if request.command == 25 { 0x11 } else { 0x21 });
            self.request = Some(request);
            return self.signal(cx);
        }
        let (quantity, cursor) = (request.quantity, request.cursor);
        let mut end = quantity;
        if quantity != 0 {
            let boundary = 4096u32 << (self.regs.get(4) >> 12 & 7);
            let address = DmaAddress(request.dma_start.0 + cursor);
            end = quantity.min(cursor + boundary - address.0 % boundary);
            let length = end - cursor;
            let mut bytes = vec![0; length as usize];
            let offset = u64::from(Self::sectors_first(&request)) * SECTOR as u64 + u64::from(cursor);
            match &request.data {
                Data::Sectors { write: true, .. } => {
                    cx.ram_read(address.bus(), &mut bytes)?;
                    let writes = self.counters.accepted_writes.0.checked_add(1)
                        .ok_or("SD accepted-write count overflow")?;
                    let accepted = self.counters.accepted_write_bytes.0.checked_add(bytes.len() as u64)
                        .ok_or("SD accepted-byte count overflow")?;
                    self.card.write_bytes(offset, &bytes)?;
                    self.counters.accepted_writes = AcceptedWrites(writes);
                    self.counters.accepted_write_bytes = AcceptedBytes(accepted);
                }
                Data::Sectors { write: false, .. } => {
                    self.card.read_bytes(offset, &mut bytes)?;
                    cx.ram_write(address.bus(), &bytes)?;
                }
                Data::Metadata(payload) => {
                    bytes.copy_from_slice(&payload[cursor as usize..end as usize]);
                    cx.ram_write(address.bus(), &bytes)?;
                }
                Data::None => unreachable!("a quantity implies data"),
            }
            request.cursor = end;
            self.regs.put_word(0, request.dma_start.0 + end);
            if matches!(request.command, 18 | 25) {
                self.regs.set(6, (quantity - end).div_ceil(SECTOR as u32) as u16);
            }
        }
        self.response = request.response.bytes();
        if end < quantity {
            self.regs.or(0x30, 9);
            request.boundary_wait = true;
            self.counters.dma_boundaries += 1;
            self.request = Some(request);
            return self.signal(cx);
        }
        let busy_response = request.word >> 16 & 3 == 3;
        self.finish(cx, request, if quantity != 0 || busy_response { 3 } else { 1 })
    }

    fn finish(&mut self, cx: &mut Cx<'_>, request: Request, status: u16) -> Result<(), String> {
        self.state = request.next_state;
        self.application_pending = request.next_app;
        self.block_length = request.block_length;
        self.bus_width = request.bus_width;
        if matches!(request.command, 18 | 25) {
            self.regs.set(6, 0);
        }
        if let (Some(CardPull::AfterWrites(left)), Data::Sectors { write: true, .. })
            | (Some(CardPull::AfterReads(left)), Data::Sectors { write: false, .. }) = (&mut self.pull, &request.data) {
            *left -= 1;
            if *left == 0 {
                self.pull = None;
                self.pulled = true;
            }
        }
        self.regs.or(0x30, status);
        self.counters.completed += 1;
        if self.history.len() == HISTORY {
            self.history.remove(0);
        }
        self.history.push(Finished {
            command: request.command,
            application: request.application,
            argument: request.argument,
            word: request.word,
            quantity: request.quantity,
        });
        self.signal(cx)
    }

    fn pio_write_sector(&mut self, cx: &mut Cx<'_>, mut request: Request) -> Result<(), String> {
        let first = u64::from(request.argument + request.cursor / SECTOR as u32);
        let pio = request.pio.as_mut().ok_or("SD PIO sector without a PIO request")?;
        let accepted = self.counters.accepted_write_bytes.0.checked_add(pio.buffer.len() as u64)
            .ok_or("SD accepted-byte count overflow")?;
        let writes = self.counters.accepted_writes.0.checked_add(1)
            .ok_or("SD accepted-write count overflow")?;
        if let Some(fault) = self.write_fault.filter(|fault| fault.stored(first as u32, 1).is_some()) {
            self.write_fault = fault.spent_once();
            self.write_failed = true;
            return if fault.silent { Ok(()) } else { self.fail_after_latency(cx, DATA_CRC) };
        }
        self.card.write_bytes(first * SECTOR as u64, &pio.buffer)?;
        self.counters.accepted_writes = AcceptedWrites(writes);
        self.counters.accepted_write_bytes = AcceptedBytes(accepted);
        pio.buffer.clear();
        request.cursor += SECTOR as u32;
        self.regs.set(6, ((request.quantity - request.cursor) / SECTOR as u32) as u16);
        if request.cursor == request.quantity {
            return self.finish(cx, request, 2);
        }
        pio.state = PioState::BufferReady;
        self.regs.or(0x30, 0x10);
        self.request = Some(request);
        self.signal(cx)
    }

    fn pio_read_sector(&mut self, cx: &mut Cx<'_>, mut request: Request) -> Result<(), String> {
        self.regs.set(6, ((request.quantity - request.cursor) / SECTOR as u32) as u16);
        if request.cursor == request.quantity {
            return self.finish(cx, request, 2);
        }
        let mut sector = vec![0; SECTOR];
        let first = u64::from(request.argument + request.cursor / SECTOR as u32);
        self.card.read_bytes(first * SECTOR as u64, &mut sector)?;
        let pio = request.pio.as_mut().ok_or("SD PIO sector without a PIO request")?;
        pio.buffer = sector;
        pio.state = PioState::BufferReady;
        self.regs.or(0x30, 0x20);
        self.request = Some(request);
        self.signal(cx)
    }

    fn ready_pio(&self, cx: &Cx<'_>, commands: &[u8], status: u16) -> Result<(), String> {
        let ready_request = self.request.as_ref().is_some_and(|request| {
            commands.contains(&request.command) && request.pio.as_ref().is_some_and(|pio| pio.state == PioState::BufferReady)
        });
        if !ready_request || cx.cpu != self.options.irq.core || self.regs.get(0x30) & status != 0 {
            return Err("SD PIO access requires its ready owner and real buffer-status ACK".into());
        }
        Ok(())
    }

    fn pio_word(&mut self, cx: &mut Cx<'_>, value: u32) -> Result<(), String> {
        if self.write_failed {
            return Ok(());
        }
        self.ready_pio(cx, &[25], 0x10)?;
        let mut request = self.request.take().ok_or("SD PIO without request")?;
        let result = (|| {
            self.check(&request)?;
            let pio = request.pio.as_mut().ok_or("SD PIO without a PIO request")?;
            if pio.buffer.len() >= SECTOR || request.cursor >= request.quantity {
                return Err("SD PIO word exceeds its finite sector count".to_owned());
            }
            pio.buffer.extend_from_slice(&value.to_le_bytes());
            if pio.buffer.len() == SECTOR {
                pio.state = PioState::SectorPending;
                self.schedule(cx, &mut request, Completion::PioWriteSector)?;
            }
            Ok(())
        })();
        self.request = Some(request);
        result
    }

    fn pio_read_word(&mut self, cx: &mut Cx<'_>) -> Result<u32, String> {
        self.ready_pio(cx, &[17, 18], 0x20)?;
        let mut request = self.request.take().ok_or("SD PIO without request")?;
        let result = (|| {
            self.check(&request)?;
            let pio = request.pio.as_mut().ok_or("SD PIO without a PIO request")?;
            if pio.buffer.len() < 4 || request.cursor >= request.quantity {
                return Err("SD PIO read exceeds its finite sector count".to_owned());
            }
            let value = u32::from_le_bytes([pio.buffer[0], pio.buffer[1], pio.buffer[2], pio.buffer[3]]);
            pio.buffer.drain(..4);
            request.cursor += 4;
            if pio.buffer.is_empty() {
                pio.state = PioState::SectorPending;
                self.schedule(cx, &mut request, Completion::PioReadSector)?;
            }
            Ok(value)
        })();
        self.request = Some(request);
        result
    }

    fn present_state(&self) -> Result<u32, String> {
        let (inhibit, ready) = match &self.request {
            None => (0, 0),
            Some(request) => {
                let inhibit = 1 | if request.quantity != 0 || matches!(request.command, 7 | 12) { 2 } else { 0 };
                let ready = match &request.pio {
                    Some(pio) if pio.state == PioState::BufferReady => 1 << if request.command == 25 { 10 } else { 11 },
                    _ => 0,
                };
                (inhibit, ready)
            }
        };
        Ok(1 << 17 | if self.present()? && !self.pulled { 1 << 16 } else { 0 } | inhibit | ready)
    }

    fn load(&mut self, cx: &mut Cx<'_>, offset: u64, size: u8) -> Result<u32, String> {
        if size == 1 {
            return Ok(u32::from(self.regs.get(offset & !1) >> ((offset & 1) * 8) & 0xff));
        }
        Ok(match offset {
            0x24 => self.present_state()?,
            0x10 if size == 4 => {
                let [a, b, c, d, ..] = self.response;
                u32::from_le_bytes([a, b, c, d])
            }
            16..32 => u32::from(u16::from_le_bytes([self.response[(offset - 16) as usize], self.response[(offset - 15) as usize]])),
            0x20 => self.pio_read_word(cx)?,
            0 | 8 | 12 if size == 4 => self.regs.word(offset),
            _ => u32::from(self.regs.get(offset)),
        })
    }

    fn store(&mut self, cx: &mut Cx<'_>, offset: u64, size: u8, value: u32) -> Result<(), String> {
        let (offset, size, value) = if size == 1 {
            let shift = (offset & 1) * 8;
            let offset = offset & !1;
            let other_lane = u32::from(self.regs.get(offset)) & !(0xff << shift);
            (offset, 2, other_lane | (value << shift))
        } else {
            (offset, size, value)
        };
        if offset == 0x24 || (16..32).contains(&offset) {
            return Err("SD present-state/response registers are read-only".into());
        }
        if offset == 0x20 {
            return self.pio_word(cx, value);
        }
        if matches!(offset, 0x30 | 0x32) {
            self.regs.set(offset, self.regs.get(offset) & !(value as u16));
            return Ok(());
        }
        if offset == 0x2e {
            if value & !0x70f != 0 {
                return Err("SD timeout/reset contains unsupported bits".into());
            }
            if value & 0x700 != 0 {
                self.request = None;
                self.failing = None;
                self.regs.set(0x30, 0);
                self.regs.set(0x32, 0);
            }
            self.regs.set(0x2e, (value & 0xf) as u16);
            return Ok(());
        }
        if offset == 12 && size == 2 {
            if self.request.is_some() {
                return Err("SD transfer mode changed during a command".into());
            }
            self.regs.set(12, value as u16);
            return Ok(());
        }
        if offset == 12 || offset == 14 {
            let word = if size == 4 { value } else { u32::from(self.regs.get(12)) | value << 16 };
            return self.start(cx, word);
        }
        if let (0, Some(request)) = (offset, self.request.as_ref()) {
            if !request.boundary_wait || value != self.regs.word(0) || self.regs.get(0x30) & 8 != 0 {
                return Err("SDMA resume requires acknowledged boundary/current DMA address".into());
            }
            let mut request = self.request.take().ok_or("SDMA resume without request")?;
            let result = self.check(&request).and_then(|()| {
                request.boundary_wait = false;
                self.schedule(cx, &mut request, Completion::Transfer)
            });
            self.request = Some(request);
            return result;
        }
        if self.request.is_some() {
            return Err("SD command configuration changed while transaction pending".into());
        }
        if offset == 0x28 && value & !0xfff != 0 {
            return Err("SD host control contains unsupported bits".into());
        }
        if offset == 4 && value & 0x8000 != 0 {
            return Err("SD block-size contains an unsupported reserved bit".into());
        }
        if offset == 0x3e && value != 0 || offset == 0x100 && value & !7 != 0 || offset == 0x104 && value != 0 {
            return Err("SD UHS/tuning/unknown vendor mode is not supported".into());
        }
        if size == 4 {
            self.regs.put_word(offset, value);
        } else {
            self.regs.set(offset, value as u16);
        }
        Ok(())
    }

    fn admitted(offset: u64, size: u8) -> bool {
        matches!((size, offset), (1, 0x28 | 0x29 | 0x2e | 0x2f))
            || size == 2 && halfword(offset)
            || size == 4 && word(offset)
    }
}

impl Device for SdHost {
    fujimod_emulator_devices::checkpoint_fields!(
        card: Card,
        image: Option<MediaImage>,
        regs: Registers,
        clock: u16,
        clocks: Clocks,
        state: CardState,
        block_length: u32,
        bus_width: u8,
        application_pending: bool,
        request: Option<Request>,
        response: [u8; 16],
        counters: Counters,
        history: Vec<Finished>,
        line_high: bool,
        faults: Vec<ReadFault>,
        reads: u64,
        pulled: bool,
        failing: Option<Failing>,
    );

    fn fingerprint(&self) -> Result<serde_json::Value, String> {
        Ok(serde_json::json!({
            "card": self.card.fingerprint(), "image": self.image, "registers": self.regs.0.as_slice(),
            "clock": self.clock, "clocks": self.clocks.save(), "state": self.state, "block_length": self.block_length, "bus_width": self.bus_width,
            "application_pending": self.application_pending, "request": self.request, "response": self.response,
            "counters": self.counters, "history": self.history, "line_high": self.line_high,
            "faults": self.faults, "reads": self.reads, "pulled": self.pulled, "failing": self.failing,
        }))
    }

    fn name(&self) -> &'static str {
        IMPLEMENTATION
    }

    fn read(&mut self, cx: &mut Cx<'_>, address: u64, size: u8) -> u64 {
        let offset = address.wrapping_sub(BASE);
        if offset == CLOCK && size == 2 {
            return self.clocks.read(cx, address, size);
        }
        if !Self::admitted(offset, size) {
            cx.unsupported(format!("Unknown SD0 register/access {address:#x}/{size}"));
            return 0;
        }
        self.advance(cx);
        if cx.refusal().is_some() {
            return 0;
        }
        match self.load(cx, offset, size) {
            Ok(value) => u64::from(value),
            Err(error) => {
                cx.fail(error);
                0
            }
        }
    }

    fn write(&mut self, cx: &mut Cx<'_>, address: u64, size: u8, value: u64) {
        let offset = address.wrapping_sub(BASE);
        if offset == CLOCK && size == 2 {
            if self.request.is_some() {
                cx.fail("SD clock changed during an active transaction");
                return;
            }
            self.clocks.write(cx, address, size, value);
            if cx.refusal().is_none() {
                self.clock = value as u16 & !2;
            }
            return;
        }
        if !Self::admitted(offset, size) || value >> (8 * u32::from(size)) != 0 {
            cx.unsupported(format!("Unknown SD0 register/access {address:#x}/{size}"));
            return;
        }
        self.advance(cx);
        if cx.refusal().is_some() {
            return;
        }
        if let Err(error) = self.store(cx, offset, size, value as u32).and_then(|()| self.drive(cx)) {
            cx.fail(error);
        }
    }

    fn event(&mut self, cx: &mut Cx<'_>, _token: u64) {
        self.advance(cx);
    }

    fn advance(&mut self, cx: &mut Cx<'_>) {
        self.clocks.advance(cx);
        if let Err(error) = self.complete(cx) {
            cx.fail(error);
        }
    }

    fn next_deadline(&self, now: u64) -> Option<u64> {
        let transfer = self.request.as_ref().and_then(|request| request.due).map(|(at, _)| at.max(now));
        let failing = self.failing.map(|failing| failing.due.max(now));
        transfer.into_iter().chain(failing).chain(self.clocks.next_deadline(now)).min()
    }

    fn pollable(&self, address: u64, size: u8) -> bool {
        let offset = address.wrapping_sub(BASE);
        offset != 0x20 && (Self::admitted(offset, size) || offset == CLOCK && size == 2)
    }

    fn save(&self) -> serde_json::Value {
        serde_json::json!({
            "present": self.present().ok(), "write_protected": self.protected().ok(), "state": self.state,
            "sectors": self.card.sectors(), "dirty_sectors": self.card.dirty_sectors(), "image": self.image,
            "block_length": self.block_length, "bus_width": self.bus_width, "pending": self.request.is_some(),
            "started": self.counters.started, "completed": self.counters.completed, "failed": self.counters.failed, "irqs": self.counters.irqs,
            "dma_boundaries": self.counters.dma_boundaries, "reads": self.reads, "pulled": self.pulled,
            "accepted_writes": self.counters.accepted_writes.0,
            "accepted_write_bytes": self.counters.accepted_write_bytes.0, "history": self.history,
        })
    }
}

/// How `load_image` bounds an image, after the retained `load_raw_image`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backing {
    /// At most the declared capacity; its nonzero sectors count against the dirty-sector bound.
    Sparse,
    /// At most 128 MiB held whole, with the dirty-sector bound left for guest writes
    /// (`immutable_backing=True`).
    Complete,
}

/// The largest `max_dirty_sectors`, 1 GiB of nonzero sectors.
const MAX_CARD_SECTORS_HELD: usize = 1 << 21;

const COMPLETE_BACKING_BYTES: u64 = 128 << 20;

/// Loads a regular whole-sector image as the card's content. Refuses an image
/// that changes while it is read.
pub fn load_image(path: &Path, sectors: u32, max_dirty_sectors: usize, backing: Backing) -> Result<RetainedCard, String> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .map_err(fail)?;
    let before = file.metadata().map_err(fail)?;
    let size = before.len();
    let limit = match backing {
        Backing::Sparse => u64::from(sectors) * SECTOR as u64,
        Backing::Complete => (u64::from(sectors) * SECTOR as u64).min(COMPLETE_BACKING_BYTES),
    };
    if !before.file_type().is_file() || size == 0 || size > limit || size % SECTOR as u64 != 0 {
        return Err(format!("{}: SD image requires a bounded regular whole-sector file", path.display()));
    }
    let bound = match backing {
        Backing::Sparse => max_dirty_sectors,
        Backing::Complete => max_dirty_sectors + (size / SECTOR as u64) as usize,
    };
    let mut card = Card::new(sd_card::Options { sectors, max_dirty_sectors: bound })?;
    let mut digest = Sha256::new();
    let mut chunk = vec![0; SECTOR * 2048];
    let (mut consumed, mut nonzero) = (0u64, 0u64);
    while consumed < size {
        let length = chunk.len().min((size - consumed) as usize);
        file.read_exact(&mut chunk[..length]).map_err(|_| format!("{}: SD image was truncated during import", path.display()))?;
        digest.update(&chunk[..length]);
        for (index, block) in chunk[..length].chunks_exact(SECTOR).enumerate() {
            if block.iter().any(|b| *b != 0) {
                card.write_bytes(consumed + (index * SECTOR) as u64, block)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                nonzero += 1;
            }
        }
        consumed += length as u64;
    }
    let extra = file.read(&mut chunk[..1]).map_err(fail)?;
    let after = file.metadata().map_err(fail)?;
    if extra != 0
        || (before.len(), before.mtime(), before.mtime_nsec(), before.ctime(), before.ctime_nsec())
            != (after.len(), after.mtime(), after.mtime_nsec(), after.ctime(), after.ctime_nsec())
    {
        return Err(format!("{}: SD image changed during import", path.display()));
    }
    Ok(RetainedCard {
        card,
        image: MediaImage {
            path: path.display().to_string(),
            sha256: format!("{:x}", digest.finalize()),
            sectors: size / SECTOR as u64,
            nonzero_sectors: nonzero,
        },
    })
}

/// The declared capacity and dirty-sector bound of a document's SD host adapter.
pub fn card_geometry(spec: &Adapter) -> Result<(u32, usize), String> {
    let options: Options = serde_json::from_value(spec.options.clone()).map_err(|e| format!("SD host options: {e}"))?;
    Ok((options.sectors, options.max_dirty_sectors))
}

pub fn construct(name: &str, spec: &Adapter, windows: &[Mapping], resources: &Resources) -> Result<Box<dyn Device>, String> {
    let declared: Vec<(u64, u64)> = windows.iter().map(|window| (window.base, window.size)).collect();
    if declared != WINDOWS {
        return Err(format!("{name} requires the FFF50000, FFF50030 and FFF50100 SD0 windows"));
    }
    let options: Options = serde_json::from_value(spec.options.clone()).map_err(|e| format!("{name}: {e}"))?;
    let gpio = spec.references.get("gpio").ok_or_else(|| format!("{name} requires a gpio reference"))?;
    let pads: Pads = resources.pads(gpio)?;
    Ok(Box::new(SdHost::new(options, Box::new(pads), NodeName(gpio.clone()))?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fujimod_emulator_devices::{Host, Record};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// The detect and protect pad levels.
    #[derive(Clone, Default)]
    struct Levels(Arc<[AtomicBool; 2]>);

    impl Levels {
        fn index(pin: Pin) -> Result<usize, String> {
            [DETECT, PROTECT].iter().position(|wired| *wired == pin).ok_or_else(|| "unwired test pad".to_owned())
        }

        fn set(&self, pin: Pin, high: bool) {
            self.0[Self::index(pin).unwrap()].store(high, Ordering::Relaxed);
        }
    }

    impl InputPins for Levels {
        fn level(&self, pin: Pin) -> Result<bool, String> {
            Ok(self.0[Self::index(pin)?].load(Ordering::Relaxed))
        }
    }

    struct Board {
        now: u64,
        ram: Vec<u8>,
        /// Interrupt level changes as (core, line, high).
        lines: Vec<(usize, u32, bool)>,
    }

    impl Host for Board {
        fn now(&self) -> u64 {
            self.now
        }
        fn schedule(&mut self, _: usize, _: u64, _: u64) {}
        fn set_irq(&mut self, _: u32, _: bool) {
            panic!("the SD host raises its owner core's line");
        }
        fn raise_irq(&mut self, _: usize, _: u32) -> Result<(), String> {
            panic!("the SD host drives a level");
        }
        fn set_core_irq(&mut self, cpu: usize, line: u32, high: bool) -> Result<(), String> {
            self.lines.push((cpu, line, high));
            Ok(())
        }
        fn ram_read(&self, address: u64, out: &mut [u8]) -> Result<(), String> {
            let offset = address as usize & !(DRAM_ALIAS as usize);
            out.copy_from_slice(&self.ram[offset..offset + out.len()]);
            Ok(())
        }
        fn ram_write(&mut self, address: u64, bytes: &[u8]) -> Result<(), String> {
            let offset = address as usize & !(DRAM_ALIAS as usize);
            self.ram[offset..offset + bytes.len()].copy_from_slice(bytes);
            Ok(())
        }
        fn record(&mut self, _: Record) {}
    }

    const DETECT: Pin = Pin { port: 12, pin: 7 };
    const PROTECT: Pin = Pin { port: 12, pin: 6 };
    const RCA: u32 = 0x1234_0000;

    struct Rig {
        host: SdHost,
        board: Board,
        levels: Levels,
    }

    impl Rig {
        fn new() -> Self {
            let levels = Levels::default();
            let options = Options {
                irq: Irq { core: 0, line: 78 },
                detect: DETECT,
                protect: PROTECT,
                ram_bytes: 0x10_0000,
                transfer_ticks: 100,
                clock_ticks: 2,
                sectors: 0x80_0000,
                max_dirty_sectors: 65536,
                rca: 0x1234,
            };
            let host = SdHost::new(options, Box::new(levels.clone()), NodeName("serial_gpio".into())).unwrap();
            Rig { host, board: Board { now: 0, ram: vec![0; 0x10_0000], lines: Vec::new() }, levels }
        }

        fn write(&mut self, offset: u64, size: u8, value: u64) -> Result<(), String> {
            let mut cx = Cx::new(&mut self.board, 0, 0, 0);
            self.host.write(&mut cx, BASE + offset, size, value);
            cx.take_refusal().map_or(Ok(()), Err)
        }

        fn read(&mut self, offset: u64, size: u8) -> u64 {
            let mut cx = Cx::new(&mut self.board, 0, 0, 0);
            let value = self.host.read(&mut cx, BASE + offset, size);
            assert_eq!(cx.take_refusal(), None, "read {offset:#x}");
            value
        }

        fn elapse(&mut self) {
            self.board.now += 100;
            let mut cx = Cx::new(&mut self.board, usize::MAX, 0, 0);
            self.host.event(&mut cx, 0);
            assert_eq!(cx.take_refusal(), None);
        }

        fn powered() -> Self {
            let mut rig = Self::new();
            rig.write(CLOCK, 2, 5).unwrap();
            rig.write(0x28, 2, 0x100).unwrap();
            rig.write(0x34, 2, 0x1fff).unwrap();
            rig.write(0x38, 2, 0x1fff).unwrap();
            rig
        }

        /// Issues `word` with `argument`, completes it and acknowledges its status.
        fn command(&mut self, word: u32, argument: u32) -> u16 {
            self.write(8, 2, u64::from(argument & 0xffff)).unwrap();
            self.write(10, 2, u64::from(argument >> 16)).unwrap();
            self.write(12, 4, u64::from(word)).unwrap();
            self.elapse();
            let status = self.read(0x30, 2) as u16;
            self.write(0x30, 2, 0xffff).unwrap();
            status
        }

        fn selected() -> Self {
            let mut rig = Self::powered();
            for (word, argument) in [
                (0, 0),
                (0x081a_0000, 0x1aa),
                (0x371a_0000, 0),
                (0x2902_0000, 0x4110_0000),
                (0x0209_0000, 0),
                (0x031a_0000, 0),
                (0x0909_0000, RCA),
                (0x071b_0000, RCA),
            ] {
                rig.command(word, argument);
            }
            rig
        }

        fn response(&mut self) -> u32 {
            self.read(16, 2) as u32 | (self.read(18, 2) as u32) << 16
        }
    }

    #[test]
    fn rom_power_and_reset_bytes_preserve_adjacent_lanes() {
        let mut rig = Rig::new();
        rig.write(CLOCK, 2, 5).unwrap();
        rig.write(0x28, 1, 2).unwrap();
        assert!(rig.write(12, 4, 0).is_err());
        rig.write(0x29, 1, 15).unwrap();
        assert_eq!(rig.read(0x28, 1), 2);
        assert_eq!(rig.read(0x29, 1), 15);
        rig.write(0x2e, 1, 10).unwrap();
        rig.write(8, 2, 0x1aa).unwrap();
        rig.write(12, 4, 0x081a_0000).unwrap();
        assert!(rig.write(0x2f, 1, 8).is_err());
        assert_eq!(rig.read(0x24, 4) & 1, 1);

        rig.write(0x2f, 1, 1).unwrap();
        assert_eq!(rig.read(0x2f, 1), 0);
        assert_eq!(rig.read(0x2e, 1), 10);
        assert_eq!(rig.read(0x24, 4), 3 << 16);
        rig.elapse();
        assert_eq!(rig.read(0x30, 2), 0);
        assert_eq!(rig.command(0x081a_0000, 0x1aa), 1);
        assert_eq!(rig.response(), 0x1aa);
    }

    #[test]
    fn absent_card_refuses_commands_and_reports_no_presence() {
        let mut rig = Rig::powered();
        rig.levels.set(DETECT, true);
        assert_eq!(rig.read(0x24, 4), 1 << 17);
        assert!(rig.write(12, 4, 0).is_err());
    }

    #[test]
    fn enumeration_answers_the_declared_card_and_busy_commands_complete_the_transfer() {
        let mut rig = Rig::powered();
        assert_eq!(rig.read(0x24, 4), 3 << 16);
        assert_eq!(rig.command(0x081a_0000, 0x1aa), 1);
        assert_eq!(rig.response(), 0x1aa);
        rig.command(0x371a_0000, 0);
        rig.command(0x2902_0000, 0x4110_0000);
        assert_eq!(rig.response(), 0xc010_0000);
        rig.command(0x0209_0000, 0);
        rig.command(0x031a_0000, 0);
        assert_eq!(rig.response(), RCA | 0x600);
        rig.command(0x0909_0000, RCA);
        assert_eq!(rig.command(0x071b_0000, RCA), 3);
        assert_eq!(rig.response(), 0x900);
        assert_eq!(rig.command(0x0cdb_0000, 0), 3);
        assert_eq!(rig.command(0x0d1a_0000, RCA), 1);
        assert_eq!(rig.response(), 4 << 9 | 0x100);
        assert!(rig.board.lines.iter().all(|&(core, line, _)| (core, line) == (0, 78)));
        assert_eq!(rig.board.lines.last(), Some(&(0, 78, false)));
    }

    #[test]
    fn the_line_follows_enabled_status_until_acknowledged() {
        let mut rig = Rig::powered();
        rig.write(8, 2, 0x1aa).unwrap();
        rig.write(12, 4, 0x081a_0000).unwrap();
        rig.elapse();
        assert_eq!(rig.board.lines, [(0, 78, true)]);
        rig.write(0x38, 2, 0).unwrap();
        rig.write(0x38, 2, 0x1fff).unwrap();
        rig.write(0x30, 2, 1).unwrap();
        assert_eq!(rig.board.lines, [(0, 78, true), (0, 78, false), (0, 78, true), (0, 78, false)]);
    }

    #[test]
    fn unknown_command_words_and_byte_accesses_refuse() {
        let mut rig = Rig::selected();
        rig.write(12, 2, 0x12).unwrap();
        assert!(rig.write(14, 2, 0x113a).is_err());
        assert!(rig.write(0x09, 1, 0).is_err());
    }

    #[test]
    fn rom_word_accesses_enumerate_without_signaling_irqs() {
        let mut rig = Rig::powered();
        rig.write(0x38, 2, 0).unwrap();
        for (word, argument, status) in [
            (0, 0, 1),
            (0x081a, 0x1aa, 1),
            (0x371a, 0, 1),
            (0x2902, 0x4010_0000, 1),
            (0x0209, 0, 1),
            (0x031a, 0, 1),
            (0x071b, u64::from(RCA), 3),
            (0x101a, 512, 1),
            (0x371a, u64::from(RCA), 1),
            (0x061a, 2, 1),
        ] {
            rig.write(8, 4, argument).unwrap();
            rig.write(12, 2, 0).unwrap();
            rig.write(14, 2, word).unwrap();
            rig.elapse();
            assert_eq!(rig.read(0x30, 2), status);
            match word {
                0x2902 => assert_eq!(rig.read(0x10, 4), 0xc010_0000),
                0x031a => assert_eq!(rig.read(0x10, 4) & 0xffff_0000, u64::from(RCA)),
                _ => (),
            }
            rig.write(0x30, 2, status).unwrap();
        }
        assert!(rig.board.lines.is_empty());
        assert!(rig.write(0x10, 4, 0).is_err());
    }

    #[test]
    fn rom_single_sector_pio_and_sdma_read_with_status_and_no_irq_signal() {
        let mut rig = Rig::selected();
        let sector: [u8; SECTOR] = std::array::from_fn(|i| (i.wrapping_mul(17) ^ (i >> 5)) as u8);
        let lba = 0x0012_0042;
        rig.host.card.write_bytes(lba * SECTOR as u64, &sector).unwrap();
        rig.write(0x38, 2, 0).unwrap();
        rig.board.lines.clear();
        rig.write(4, 2, 512).unwrap();
        rig.write(8, 4, lba).unwrap();
        rig.write(12, 2, 0x10).unwrap();
        rig.write(6, 2, 2).unwrap();
        assert!(rig.write(14, 2, 0x113a).is_err());
        rig.write(6, 2, 1).unwrap();
        rig.write(0x34, 2, 3).unwrap();
        assert!(rig.write(14, 2, 0x113a).is_err());
        rig.write(0x34, 2, 0x1fff).unwrap();
        rig.write(14, 2, 0x113a).unwrap();
        rig.elapse();
        assert_eq!(rig.read(0x30, 2), 0x21);
        rig.write(0x30, 2, 1).unwrap();
        rig.write(0x30, 2, 0x20).unwrap();
        for word in sector.chunks_exact(4) {
            assert_eq!(rig.read(0x20, 4).to_le_bytes()[..4], *word);
        }
        rig.elapse();
        assert_eq!(rig.read(0x30, 2), 2);
        rig.write(0x30, 2, 2).unwrap();
        rig.write(0, 4, 0x4000_0e00).unwrap();
        rig.write(6, 2, 1).unwrap();
        rig.write(12, 2, 0x11).unwrap();
        rig.write(14, 2, 0x113a).unwrap();
        rig.elapse();
        assert_eq!(rig.read(0x30, 2), 3);
        assert_eq!(rig.board.ram[0xe00..0x1000], sector);
        assert!(rig.board.lines.is_empty());
    }

    const READ_SECTORS: u32 = 0x123a_0037;

    impl Rig {
        /// Sets up a one-sector SDMA read of sector 5 to 0x4000_1000 and issues it.
        fn read_sector(&mut self) -> u16 {
            self.write(4, 2, 512).unwrap();
            self.write(6, 2, 1).unwrap();
            self.write(0, 4, DRAM_ALIAS + 0x1000).unwrap();
            self.command(READ_SECTORS, 5)
        }
    }

    #[test]
    fn a_failed_read_moves_no_data_and_the_next_one_succeeds() {
        for (failure, status, errors) in [(ReadFailure::DataCrc, 0x8000, 0x20), (ReadFailure::Silent, 0, 0)] {
            let mut rig = Rig::selected();
            rig.host.card.write_bytes(5 * SECTOR as u64, &[7; SECTOR]).unwrap();
            rig.write(0x36, 2, 0xffff).unwrap();
            rig.write(0x3a, 2, 0x17ff).unwrap();
            rig.host.inject(vec![ReadFault { read: 2, failure }]);
            assert_eq!(rig.read_sector(), 3);
            rig.board.ram.fill(0);
            rig.board.lines.clear();
            assert_eq!(rig.read_sector(), status);
            assert_eq!(rig.read(0x32, 2), errors);
            assert_eq!(rig.board.lines.first(), (errors != 0).then_some(&(0, 78, true)));
            assert!(rig.board.ram.iter().all(|byte| *byte == 0));
            rig.write(0x32, 2, 0xffff).unwrap();
            assert_eq!(rig.command(0x0cdb_0000, 0), 3);
            assert_eq!(rig.read_sector(), 3);
            assert_eq!(rig.board.ram[0x1000..0x1200], [7; SECTOR]);
        }
    }

    #[test]
    fn a_pulled_card_answers_no_later_command() {
        let mut rig = Rig::selected();
        rig.host.inject(vec!["1:pulled".parse().unwrap()]);
        assert_eq!(rig.read_sector(), 0x8000);
        rig.levels.set(DETECT, true);
        for word in [0x0cdb_0000, 0x0d1a_0000, 0] {
            assert_eq!(rig.read(0x32, 2), 1);
            rig.write(0x32, 2, 0xffff).unwrap();
            assert_eq!(rig.command(word, 0), 0x8000);
        }
        assert_eq!(rig.read(0x24, 4) & 1 << 16, 0);
    }

    #[test]
    fn a_declared_pull_loses_the_card_after_a_read_or_in_place_of_one() {
        for (pull, first) in [(CardPull::AfterReads(1), 3), (CardPull::AtReadIn(4, 2), 0x8000)] {
            let mut rig = Rig::selected();
            rig.host.pull(pull).unwrap();
            assert_eq!(rig.read_sector(), first);
            assert!(rig.host.pulled() && !rig.host.pull_pending());
            rig.write(0x32, 2, 0xffff).unwrap();
            assert_eq!(rig.read_sector(), 0x8000);
            rig.host.push_back().unwrap();
            rig.write(0x32, 2, 0xffff).unwrap();
            assert_eq!(rig.read_sector(), 0x8000);
            assert_eq!(rig.read(0x32, 2), 1);
        }
    }

    #[test]
    fn a_read_fault_needs_an_ordinal_and_a_known_failure() {
        for text in ["", "3", "0:silent", "x:silent", "3:crc"] {
            assert!(text.parse::<ReadFault>().is_err(), "{text}");
        }
    }

    #[test]
    fn rom_sdma_refuses_out_of_capacity_and_crossing_the_dram_extent() {
        let mut rig = Rig::selected();
        rig.write(4, 2, 512).unwrap();
        rig.write(6, 2, 1).unwrap();
        rig.write(8, 4, 0x80_0000).unwrap();
        rig.write(0, 4, DRAM_ALIAS + 0xf_fe00).unwrap();
        assert!(rig.write(12, 4, 0x113a_0011).is_err());
        rig.write(8, 4, 1).unwrap();
        rig.write(0, 4, DRAM_ALIAS + 0xf_ff00).unwrap();
        assert!(rig.write(12, 4, 0x113a_0011).is_err());
        rig.write(0, 4, DRAM_ALIAS + 0xf_fe00).unwrap();
        rig.write(12, 4, 0x113a_0011).unwrap();
        rig.elapse();
        assert_eq!(rig.read(0x30, 2), 3);
    }

    #[test]
    fn reset_bus_allows_high_dram_dma_without_making_low_rom_writable() {
        use crate::run::{self, RunDocument, ValidatedUpdate};
        fujimod_emulator_exr2_board::register_board_builder();
        fujimod_emulator_models::register();
        let document = RunDocument::parse(include_bytes!("../data/xm1-150.json")).unwrap();
        let update = ValidatedUpdate(vec![0xff; document.update_flash_offset + 2048]);
        let rom = [0xa5; 0x4000];
        let mut session = run::open(&document, &update, &rom).unwrap();
        let sd = session.node(&document.sd.0).unwrap();
        session.board.device_input::<SdHost, _>(sd, |_, cx| cx.ram_write(DRAM_ALIAS, &[1, 2, 3, 4])).unwrap();
        assert!(session.board.device_input::<SdHost, _>(sd, |_, cx| cx.ram_write(0, &[0; 4])).is_err());
        let mut word = [0; 4];
        session.board.read_physical(DRAM_ALIAS, &mut word).unwrap();
        assert_eq!(word, [1, 2, 3, 4]);
        session.board.read_physical(0, &mut word).unwrap();
        assert_eq!(word, [0xa5; 4]);
    }

    #[test]
    fn sdma_sector_read_copies_card_bytes_across_an_acknowledged_boundary() {
        let mut rig = Rig::selected();
        let content: Vec<u8> = (0..1024u32).map(|i| (i * 7) as u8).collect();
        rig.host.card.write_bytes(512 * 40, &content).unwrap();
        rig.write(0, 4, 0x4000_0e00).unwrap();
        rig.write(4, 2, 512).unwrap();
        rig.write(6, 2, 2).unwrap();
        rig.write(8, 2, 40).unwrap();
        rig.write(10, 2, 0).unwrap();
        rig.write(12, 4, 0x123a_0037).unwrap();
        rig.elapse();
        assert_eq!(rig.read(0x30, 2), 9);
        assert_eq!(rig.read(0, 4), 0x4000_1000);
        assert!(rig.write(0, 4, 0x4000_1000).is_err());
        rig.write(0x30, 2, 9).unwrap();
        rig.write(0, 4, 0x4000_1000).unwrap();
        rig.elapse();
        assert_eq!(rig.read(0x30, 2), 3);
        assert_eq!(rig.read(6, 2), 0);
        assert_eq!(&rig.board.ram[0xe00..0x1200], &content[..]);
    }

    #[test]
    fn pio_write_commits_whole_sectors_and_refuses_a_protected_card() {
        let mut rig = Rig::selected();
        rig.write(4, 2, 512).unwrap();
        rig.write(6, 2, 1).unwrap();
        rig.write(8, 2, 9).unwrap();
        rig.write(10, 2, 0).unwrap();
        rig.write(12, 4, 0x193a_0026).unwrap();
        rig.elapse();
        assert_eq!(rig.read(0x30, 2), 0x11);
        assert_eq!(rig.read(0x24, 4) & 0x403, 0x403);
        assert!(rig.write(0x20, 4, 1).is_err());
        rig.write(0x30, 2, 0x11).unwrap();
        for index in 0..128u64 {
            rig.write(0x20, 4, index).unwrap();
        }
        let mut sector = [0; 512];
        rig.host.card.read_bytes(9 * 512, &mut sector).unwrap();
        assert_eq!(sector, [0; 512]);
        rig.elapse();
        assert_eq!(rig.read(0x30, 2), 2);
        rig.host.card.read_bytes(9 * 512, &mut sector).unwrap();
        assert_eq!(&sector[4..8], &1u32.to_le_bytes());
        rig.write(0x30, 2, 0xffff).unwrap();
        rig.levels.set(PROTECT, true);
        rig.write(12, 2, 0x26).unwrap();
        assert!(rig.write(14, 2, 0x193a).is_err());
    }

    fn counters(rig: &Rig) -> (u64, u64, u64) {
        let state = fujimod_emulator_devices::Device::save(&rig.host);
        (
            state["accepted_writes"].as_u64().expect("accepted write count"),
            state["accepted_write_bytes"].as_u64().expect("accepted write bytes"),
            state["dirty_sectors"].as_u64().expect("dirty sectors"),
        )
    }

    fn pio_write(rig: &mut Rig, lba: u32, seed: u32) {
        rig.write(4, 2, 512).unwrap();
        rig.write(6, 2, 1).unwrap();
        rig.write(8, 2, u64::from(lba & 0xffff)).unwrap();
        rig.write(10, 2, u64::from(lba >> 16)).unwrap();
        rig.write(12, 4, 0x193a_0026).unwrap();
        rig.elapse();
        rig.write(0x30, 2, 0x11).unwrap();
        for index in 0..128u64 {
            rig.write(0x20, 4, u64::from(seed) | index).unwrap();
        }
        rig.elapse();
        rig.write(0x30, 2, 0xffff).unwrap();
    }

    fn sdma_write(rig: &mut Rig, lba: u32, seed: u8) {
        for (index, byte) in rig.board.ram[0xe00..0x1000].iter_mut().enumerate() {
            *byte = seed.wrapping_add((index % 251) as u8) | 1;
        }
        rig.write(0, 4, 0x4000_0e00).unwrap();
        rig.write(4, 2, 512).unwrap();
        rig.write(6, 2, 1).unwrap();
        rig.write(8, 2, u64::from(lba & 0xffff)).unwrap();
        rig.write(10, 2, u64::from(lba >> 16)).unwrap();
        rig.write(12, 4, 0x193a_0027).unwrap();
        rig.elapse();
        rig.write(0x30, 2, 0xffff).unwrap();
    }

    #[test]
    fn a_declared_pull_loses_the_card_after_a_write_or_in_place_of_one() {
        for (pull, kept) in [(CardPull::AfterWrites(2), 2), (CardPull::AtWriteIn(11, 4), 1)] {
            let mut rig = Rig::selected();
            rig.host.pull(pull).unwrap();
            for (lba, seed) in [(9, 0x11), (12, 0x22), (13, 0x33)] { sdma_write(&mut rig, lba, seed); }
            assert!(rig.host.pulled() && !rig.host.pull_pending());
            assert_eq!(counters(&rig).0, kept);
            let held = |lba| rig.host.card().sector(lba).unwrap().iter().any(|byte| *byte != 0);
            assert_eq!([held(9), held(12), held(13)], [true, kept == 2, false]);
            rig.host.push_back().unwrap();
            assert!(rig.host.push_back().is_err());
        }
    }

    /// Writes four sectors of `seed` from `lba` and gives the interrupt status.
    fn write_four(rig: &mut Rig, lba: u32, seed: u8) -> u16 {
        rig.board.ram[0x1000..0x1800].fill(seed);
        rig.write(0, 4, DRAM_ALIAS + 0x1000).unwrap();
        rig.write(4, 2, 512).unwrap();
        rig.write(6, 2, 4).unwrap();
        rig.command(0x193a_0027, lba)
    }

    fn held(rig: &Rig, lba: u32) -> [u8; 4] {
        std::array::from_fn(|index| rig.host.card().sector(lba + index as u32).unwrap()[0])
    }

    #[test]
    fn a_failed_write_reports_a_crc_error_and_the_next_try_is_stored() {
        let mut rig = Rig::selected();
        rig.write(0x36, 2, 0xffff).unwrap();
        rig.host.fail_writes("8:4:1".parse().unwrap());
        assert_eq!(write_four(&mut rig, 20, 1), 3);
        assert_eq!(write_four(&mut rig, 8, 2) & 0x8002, 0x8000);
        assert_eq!(rig.read(0x32, 2), 0x20);
        assert_eq!((held(&rig, 20), held(&rig, 8)), ([1; 4], [0; 4]));
        rig.write(0x32, 2, 0xffff).unwrap();
        assert_eq!(rig.command(0x0cdb_0000, 0), 3);
        assert_eq!(write_four(&mut rig, 8, 3), 3);
        assert_eq!(held(&rig, 8), [3; 4]);
        assert!(!rig.host.write_fault_pending());
    }

    #[test]
    fn a_slow_card_takes_its_time_for_writes_until_it_is_ended() {
        let mut rig = Rig::selected();
        rig.write(0x36, 2, 0xffff).unwrap();
        rig.host.slow_writes(NonZeroU64::new(250));
        assert_eq!(write_four(&mut rig, 8, 1) & 2, 0);
        rig.elapse();
        assert_eq!(rig.read(0x30, 2) & 2, 0);
        rig.elapse();
        assert_eq!(rig.read(0x30, 2) & 2, 2);
        assert_eq!(held(&rig, 8), [1; 4]);
        rig.write(0x30, 2, 0xffff).unwrap();
        rig.host.slow_writes(None);
        assert_eq!(write_four(&mut rig, 8, 2) & 2, 2);
    }

    #[test]
    fn a_silent_write_fault_raises_nothing_and_the_card_takes_the_next_write() {
        let mut rig = Rig::selected();
        rig.write(0x36, 2, 0xffff).unwrap();
        rig.host.fail_writes("8:4:1:silent".parse().unwrap());
        assert_eq!(write_four(&mut rig, 8, 2) & 0x8003, 0);
        assert_eq!(rig.read(0x32, 2), 0);
        assert_eq!(held(&rig, 8), [0; 4]);
        assert_eq!(rig.command(0x0cdb_0000, 0), 3);
        assert_eq!(write_four(&mut rig, 8, 3), 3);
        assert_eq!(held(&rig, 8), [3; 4]);
        rig.host.fail_writes("10:1:1:silent".parse().unwrap());
        write_by_pio(&mut rig, 8, 4, 3);
        assert_eq!((rig.read(0x30, 2) & 0x8002, rig.read(0x32, 2)), (0, 0));
        assert_eq!(held(&rig, 8), [4, 4, 3, 3]);
    }

    #[test]
    fn a_write_that_fails_in_the_middle_leaves_the_old_sectors_behind_the_fault() {
        let mut rig = Rig::selected();
        rig.write(0x36, 2, 0xffff).unwrap();
        assert_eq!(write_four(&mut rig, 8, 1), 3);
        rig.host.fail_writes("10:1:2".parse().unwrap());
        for seed in [2, 3] {
            assert_eq!(write_four(&mut rig, 8, seed) & 0x8002, 0x8000);
            assert_eq!(held(&rig, 8), [seed, seed, 1, 1]);
            rig.write(0x32, 2, 0xffff).unwrap();
        }
        assert_eq!(write_four(&mut rig, 8, 4), 3);
        assert_eq!(held(&rig, 8), [4; 4]);
    }

    /// Fills `sectors` of a four-sector PIO write from `lba` with `seed`.
    fn write_by_pio(rig: &mut Rig, lba: u32, seed: u8, sectors: usize) {
        rig.write(0x30, 2, 0xffff).unwrap();
        rig.write(4, 2, 512).unwrap();
        rig.write(6, 2, 4).unwrap();
        rig.command(0x193a_0026, lba);
        for _ in 0..sectors {
            rig.write(0x30, 2, 0xffff).unwrap();
            for _ in 0..128 { rig.write(0x20, 4, u64::from(u32::from_ne_bytes([seed; 4]))).unwrap(); }
            rig.elapse();
        }
    }

    #[test]
    fn a_pio_write_fails_at_the_sector_of_the_fault() {
        let mut rig = Rig::selected();
        rig.write(0x36, 2, 0xffff).unwrap();
        write_by_pio(&mut rig, 8, 1, 4);
        rig.host.fail_writes("10:1:1".parse().unwrap());
        write_by_pio(&mut rig, 8, 2, 3);
        rig.elapse();
        assert_eq!(rig.read(0x30, 2) & 0x8002, 0x8000);
        assert_eq!(rig.read(0x32, 2), 0x20);
        assert_eq!(held(&rig, 8), [2, 2, 1, 1]);
        rig.write(0x32, 2, 0xffff).unwrap();
        rig.write(0x20, 4, 0x0202_0202).unwrap();
        write_by_pio(&mut rig, 8, 3, 4);
        assert_eq!(held(&rig, 8), [3; 4]);
    }

    #[test]
    fn a_write_fault_needs_a_range_and_a_number_of_times() {
        for text in ["", "8", "8:1", "8:0:1", "8:1:0", "x:1:1", "8:1:1:1", "8:1:silent", "8:1:1:loud"] {
            assert!(text.parse::<WriteFault>().is_err(), "{text}");
        }
    }

    #[test]
    fn pio_rewrite_and_restore_of_one_sector_counts_each_accepted_write() {
        let mut rig = Rig::selected();
        assert_eq!(counters(&rig), (0, 0, 0));
        pio_write(&mut rig, 9, 0x1111_1111);
        assert_eq!(counters(&rig), (1, 512, 1));
        pio_write(&mut rig, 9, 0x2222_2222);
        assert_eq!(counters(&rig), (2, 1024, 1));
        pio_write(&mut rig, 9, 0x1111_1111);
        assert_eq!(counters(&rig), (3, 1536, 1));
        let before = counters(&rig);
        rig.write(4, 2, 512).unwrap();
        rig.write(6, 2, 1).unwrap();
        rig.write(8, 2, 0xffff).unwrap();
        rig.write(10, 2, 0xffff).unwrap();
        assert!(rig.write(12, 4, 0x193a_0026).is_err());
        assert_eq!(counters(&rig), before);
    }

    #[test]
    fn sdma_rewrite_and_restore_of_one_sector_counts_each_accepted_write() {
        let mut rig = Rig::selected();
        assert_eq!(counters(&rig), (0, 0, 0));
        sdma_write(&mut rig, 40, 0x10);
        assert_eq!(counters(&rig), (1, 512, 1));
        sdma_write(&mut rig, 40, 0x20);
        assert_eq!(counters(&rig), (2, 1024, 1));
        sdma_write(&mut rig, 40, 0x10);
        assert_eq!(counters(&rig), (3, 1536, 1));
        let before = counters(&rig);
        rig.write(0, 4, 0x4000_0e00).unwrap();
        rig.write(4, 2, 512).unwrap();
        rig.write(6, 2, 1).unwrap();
        rig.write(8, 2, 0xffff).unwrap();
        rig.write(10, 2, 0xffff).unwrap();
        assert!(rig.write(12, 4, 0x193a_0027).is_err());
        assert_eq!(counters(&rig), before);
    }

    #[test]
    fn reset_cancels_a_pending_command() {
        let mut rig = Rig::selected();
        rig.write(8, 2, 0).unwrap();
        rig.write(10, 2, 0x1234).unwrap();
        rig.write(12, 4, 0x0d1a_0000).unwrap();
        assert_eq!(rig.read(0x24, 4) & 3, 1);
        rig.write(0x2e, 2, 0x200).unwrap();
        rig.elapse();
        assert_eq!(rig.read(0x30, 2), 0);
        assert_eq!(rig.read(0x24, 4) & 3, 0);
    }

    #[test]
    fn clock_reports_stable_after_its_settling_ticks() {
        let mut rig = Rig::new();
        rig.write(CLOCK, 2, 0x8001).unwrap();
        assert_eq!(rig.read(CLOCK, 2), 0x8001);
        rig.elapse();
        assert_eq!(rig.read(CLOCK, 2), 0x8003);
        rig.write(CLOCK, 2, 0).unwrap();
        assert_eq!(rig.read(CLOCK, 2), 0);
        assert!(rig.write(CLOCK, 2, 0x8).is_err());
    }

    #[test]
    fn listed_registers_cover_every_readable_register_base() {
        let mut rig = Rig::powered();
        let mut readable = Vec::new();
        for &(base, size) in &WINDOWS {
            for address in base..base + size {
                let admitted = [1, 2, 4].into_iter().any(|width| {
                    let mut cx = Cx::new(&mut rig.board, 0, 0, 0);
                    rig.host.read(&mut cx, address, width);
                    !cx.is_unmodeled()
                });
                if admitted {
                    readable.push(address as u32 & !1);
                }
            }
        }
        readable.dedup();
        assert_eq!(readable, REGISTERS);
    }

    #[test]
    fn complete_backing_holds_an_image_beyond_the_dirty_bound_and_keeps_it_for_writes() {
        let path = std::env::temp_dir().join(format!("sd-host-backing-{}.img", std::process::id()));
        let image: Vec<u8> = (0..8 * SECTOR).map(|i| (i / SECTOR + 1) as u8).collect();
        std::fs::write(&path, &image).unwrap();
        assert!(load_image(&path, 0x40_0000, 4, Backing::Sparse).is_err());
        let mut loaded = load_image(&path, 0x40_0000, 4, Backing::Complete).unwrap();
        assert_eq!(loaded.image.nonzero_sectors, 8);
        let mut sector = [0; SECTOR];
        loaded.card.read_bytes(7 * SECTOR as u64, &mut sector).unwrap();
        assert_eq!(sector, [8; SECTOR]);
        for lba in 100..104u64 {
            loaded.card.write_bytes(lba * SECTOR as u64, &[1; SECTOR]).unwrap();
        }
        assert!(loaded.card.write_bytes(104 * SECTOR as u64, &[1; SECTOR]).is_err());
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(COMPLETE_BACKING_BYTES + SECTOR as u64).unwrap();
        assert!(load_image(&path, 0x40_0000, 4, Backing::Complete).is_err());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_write_past_the_cards_limit_stops_and_names_the_limit() {
        let mut rig = Rig::selected();
        rig.host.options.max_dirty_sectors = 1;
        rig.board.ram[0x1000] = 1;
        rig.board.ram[0x1200] = 1;
        rig.write(0, 4, 0x4000_1000).unwrap();
        rig.write(4, 2, 512).unwrap();
        rig.write(6, 2, 2).unwrap();
        rig.write(8, 4, 9).unwrap();
        let error = rig.write(12, 4, 0x193a_0027).unwrap_err();
        assert!(error.contains("max_dirty_sectors, 1 "), "{error}");
        assert_eq!(rig.host.card.dirty_sectors(), 0);
    }

    #[test]
    fn media_read_count_is_nonempty_and_bounded() {
        assert!(SectorCount::try_from(0).is_err());
        assert!(SectorCount::try_from(513).is_err());
        assert_eq!(SectorCount::try_from(1).unwrap().get(), 1);
        assert_eq!(SectorCount::try_from(512).unwrap().get(), 512);
    }

    #[test]
    fn media_read_returns_inserted_card_bytes_and_its_unwritten_zero() {
        let path = std::env::temp_dir().join(format!("sd-host-media-read-{}.img", std::process::id()));
        let image: Vec<u8> = (0..2 * SECTOR).map(|i| (i / SECTOR + 1) as u8).collect();
        std::fs::write(&path, &image).unwrap();
        let mut rig = Rig::new();
        rig.host.insert(load_image(&path, 0x80_0000, 4, Backing::Sparse).unwrap()).unwrap();
        let read = rig.host.read_sectors(SectorAddress(0), SectorCount::try_from(3).unwrap()).unwrap();
        assert_eq!(read.count.get(), 3);
        assert_eq!(&read.bytes[..2 * SECTOR], &image[..]);
        assert!(read.bytes[2 * SECTOR..].iter().all(|byte| *byte == 0));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn media_read_refuses_without_an_inserted_card() {
        let mut rig = Rig::new();
        rig.levels.set(DETECT, true);
        assert!(rig.host.read_sectors(SectorAddress(0), SectorCount::try_from(1).unwrap()).is_err());
    }

    #[test]
    fn media_read_end_is_checked_against_the_inserted_card() {
        let rig = Rig::new();
        let capacity = rig.host.card().sectors();
        assert!(rig.host.read_sectors(SectorAddress(capacity), SectorCount::try_from(1).unwrap()).is_err());
        assert!(rig.host.read_sectors(SectorAddress(capacity - 1), SectorCount::try_from(2).unwrap()).is_err());
        let read = rig.host.read_sectors(SectorAddress(capacity - 2), SectorCount::try_from(2).unwrap()).unwrap();
        assert_eq!(read.first, SectorAddress(capacity - 2));
        assert_eq!(read.count.get(), 2);
        assert_eq!(read.bytes.len(), 2 * SECTOR);
        assert!(read.bytes.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn media_read_observes_a_guest_written_sector_without_touching_state_or_counters() {
        let mut rig = Rig::selected();
        pio_write(&mut rig, 9, 0x1111_1111);
        let before = counters(&rig);
        let state = fujimod_emulator_devices::Device::save(&rig.host);
        let read = rig.host.read_sectors(SectorAddress(9), SectorCount::try_from(2).unwrap()).unwrap();
        assert_eq!(&read.bytes[..4], &0x1111_1111u32.to_le_bytes());
        assert!(read.bytes[SECTOR..].iter().all(|byte| *byte == 0));
        assert_eq!(counters(&rig), before);
        assert_eq!(fujimod_emulator_devices::Device::save(&rig.host), state);
    }
}
