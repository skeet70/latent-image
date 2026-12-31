//! One slot's record: header, sections and CRC. Sections and overlay entries are both `number, length, bytes` with rising numbers.

use xm1_settings_table::{white_balance, PropertyId, StoredCode, Table};

pub const RECORD_BYTES: usize = 4032;
pub type Record = [u8; RECORD_BYTES];

/// The CRC and the version keep their places in every format version.
const CRC_AT: usize = RECORD_BYTES - 4;
const MAGIC: [u8; 8] = *b"XM1SET01";
const VERSION: u16 = 1;
const HEADER_BYTES: usize = 64;
const PART_HEADER_BYTES: usize = 4;

mod at {
    pub const VERSION: usize = 8;
    pub const HEADER_LENGTH: usize = 10;
    pub const USED: usize = 12;
    pub const GENERATION: usize = 16;
    pub const BUILD: usize = 20;
    pub const CARD: usize = 24;
    pub const BODY: usize = 32;
    pub const RESERVED: usize = 48;
}

mod section {
    pub const OVERLAY: u16 = 1;
    pub const BANK: u16 = 2;
    pub const COUNTER: u16 = 3;
    pub const GAINS: u16 = 4;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    A,
    B,
}

impl Side {
    pub(crate) fn other(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BodyIdentity(pub [u8; 16]);

/// Drawn at random by the tool that prepares a card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CardNumber(pub [u8; 8]);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Generation(pub u32);

impl Generation {
    pub fn next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuildId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Note {
    pub id: PropertyId,
    pub code: StoredCode,
}

/// A DCF folder and file number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Counter {
    pub folder: u16,
    pub file: u16,
}

pub const BANK_ENTRIES: usize = 7;
pub const NAME_BYTES: usize = 26;
pub const PAYLOAD_BYTES: usize = 40;
const ENTRY_BYTES: usize = NAME_BYTES + PAYLOAD_BYTES;
const BANK_HEADER_BYTES: usize = 4;
const BANK_BYTES: usize = BANK_HEADER_BYTES + BANK_ENTRIES * ENTRY_BYTES;

/// One of the seven entries, from 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EntryIndex(u8);

impl EntryIndex {
    pub fn new(index: usize) -> Option<Self> {
        (index < BANK_ENTRIES).then_some(Self(index as u8))
    }

    pub fn index(self) -> usize {
        usize::from(self.0)
    }
}

/// An entry's name and stock's 40-byte custom payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BankEntry {
    pub name: [u8; NAME_BYTES],
    pub payload: [u8; PAYLOAD_BYTES],
}

#[derive(Clone, Copy)]
pub enum EntryChange {
    Kept,
    Cleared,
    Saved(BankEntry),
}

/// The bank as a slot holds it: default, current, a mask of filled entries, zero, then the entries.
#[derive(Clone, Copy)]
pub struct Bank<'a>(&'a [u8; BANK_BYTES]);

const NO_BANK: Bank<'static> = Bank(&[0; BANK_BYTES]);

impl<'a> Bank<'a> {
    fn parse(bytes: &'a [u8]) -> Option<Self> {
        let bank = Self(bytes.try_into().ok()?);
        let choices = bytes[..2].iter().all(|&number| number == 0 || bank.chosen(number).is_some());
        let unfilled = (0..BANK_ENTRIES).all(|index| bank.filled(index) || is_zero(bank.entry_bytes(index)));
        (choices && unfilled && bytes[2] >> BANK_ENTRIES == 0 && bytes[3] == 0).then_some(bank)
    }

    pub fn default(&self) -> Option<EntryIndex> {
        self.chosen(self.0[0])
    }

    pub fn current(&self) -> Option<EntryIndex> {
        self.chosen(self.0[1])
    }

    pub fn entry(&self, at: EntryIndex) -> Option<BankEntry> {
        let (name, payload) = self.entry_bytes(at.index()).split_at(NAME_BYTES);
        self.filled(at.index()).then_some(BankEntry { name: name.try_into().ok()?, payload: payload.try_into().ok()? })
    }

    fn chosen(&self, number: u8) -> Option<EntryIndex> {
        EntryIndex::new(usize::from(number.checked_sub(1)?)).filter(|entry| self.filled(entry.index()))
    }

    fn filled(&self, index: usize) -> bool {
        self.0[2] >> index & 1 == 1
    }

    fn entry_bytes(&self, index: usize) -> &'a [u8] {
        &self.0[BANK_HEADER_BYTES + index * ENTRY_BYTES..][..ENTRY_BYTES]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Allowed,
    Forbidden,
    /// No setting of 0.1, or one that starts anew each time.
    NotKept,
}

/// The measured white balance: three gains, twice, as stock keeps them for custom white balance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gains(pub [u16; 6]);

impl Gains {
    fn parse(bytes: &[u8]) -> Option<Self> {
        let bytes: &[u8; 12] = bytes.try_into().ok()?;
        let gains = Self(core::array::from_fn(|at| u16::from_le_bytes([bytes[2 * at], bytes[2 * at + 1]])));
        gains.are_measured().then_some(gains)
    }

    pub fn are_measured(&self) -> bool {
        !self.0.contains(&0)
    }
}

/// The choice that needs `Gains`. The table does not allow it.
pub const MEASURED: Note = Note { id: white_balance::ID, code: white_balance::CUSTOM };

pub(crate) fn judge<const N: usize>(table: &Table<N>, note: Note) -> Verdict {
    if note == MEASURED {
        return Verdict::Allowed;
    }
    match table.get(note.id) {
        Some(setting) if !setting.kept => Verdict::NotKept,
        Some(setting) if setting.allows(note.code) => Verdict::Allowed,
        Some(_) => Verdict::Forbidden,
        None => Verdict::NotKept,
    }
}

/// What becomes of a setting in the next slot. Without a code it leaves the overlay and follows stock again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Change {
    pub id: PropertyId,
    pub code: Option<StoredCode>,
}

/// Why a page is not a usable slot. All but `Broken` have a good CRC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Broken,
    NotASlot,
    Newer,
    OtherBody,
    Malformed,
}

/// The sections do not fit into a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooLong;

#[derive(Clone, Copy)]
pub struct Slot<'a> {
    generation: Generation,
    sections: &'a [u8],
}

impl<'a> Slot<'a> {
    pub fn parse(page: &'a Record, body: &BodyIdentity) -> Result<Self, Fault> {
        if u32_at(page, CRC_AT) != crc32(&[&page[..CRC_AT]]) {
            return Err(Fault::Broken);
        }
        if page[..MAGIC.len()] != MAGIC {
            return Err(Fault::NotASlot);
        }
        let version = u16_at(page, at::VERSION);
        if version > VERSION {
            return Err(Fault::Newer);
        }
        let generation = Generation(u32_at(page, at::GENERATION));
        let owner = &page[at::BODY..at::RESERVED];
        let unclaimed = generation == Generation(0) && is_zero(owner);
        if !unclaimed && *owner != body.0 {
            return Err(Fault::OtherBody);
        }
        let used = u32_at(page, at::USED) as usize;
        if version != VERSION
            || usize::from(u16_at(page, at::HEADER_LENGTH)) != HEADER_BYTES
            || !(HEADER_BYTES..=CRC_AT).contains(&used)
            || !is_zero(&page[at::RESERVED..HEADER_BYTES])
            || !is_zero(&page[used..CRC_AT])
        {
            return Err(Fault::Malformed);
        }
        let slot = Self { generation, sections: &page[HEADER_BYTES..used] };
        if slot.well_formed() { Ok(slot) } else { Err(Fault::Malformed) }
    }

    pub fn generation(&self) -> Generation {
        self.generation
    }

    /// The overlay's values the table allows, in rising number order.
    pub fn settings<const N: usize>(&self, table: &'a Table<N>) -> impl Iterator<Item = Note> + 'a {
        let measured = self.gains().is_some();
        self.overlay().filter_map(note).filter(move |&note| judge(table, note) == Verdict::Allowed && (note != MEASURED || measured))
    }

    pub fn bank(&self) -> Bank<'a> {
        self.section(section::BANK).and_then(Bank::parse).unwrap_or(NO_BANK)
    }

    pub fn counter(&self) -> Option<Counter> {
        self.section(section::COUNTER).and_then(parse_counter)
    }

    pub fn gains(&self) -> Option<Gains> {
        self.section(section::GAINS).and_then(Gains::parse)
    }

    fn overlay(&self) -> Parts<'a> {
        Parts(self.section(section::OVERLAY).unwrap_or(&[]))
    }

    fn section(&self, number: u16) -> Option<&'a [u8]> {
        Parts(self.sections).find(|part| part.number == number).map(|part| part.bytes)
    }

    fn well_formed(&self) -> bool {
        rising(self.sections)
            && Parts(self.sections).all(|part| match part.number {
                0 => false,
                section::OVERLAY => rising(part.bytes),
                section::BANK => Bank::parse(part.bytes).is_some(),
                section::COUNTER => parse_counter(part.bytes).is_some(),
                _ => true,
            })
    }
}

/// A whole record's CRC, which tells it from every other one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordCrc(u32);

impl RecordCrc {
    pub(crate) fn of(record: &Record) -> Self {
        Self(u32_at(record, CRC_AT))
    }
}

/// A record of generation 0 that belongs to no body yet.
pub fn empty_record(card: CardNumber, page: &mut Record) {
    page.fill(0);
    page[..MAGIC.len()].copy_from_slice(&MAGIC);
    put(page, at::VERSION, &VERSION.to_le_bytes());
    put(page, at::HEADER_LENGTH, &(HEADER_BYTES as u16).to_le_bytes());
    put(page, at::USED, &(HEADER_BYTES as u32).to_le_bytes());
    put(page, at::CARD, &card.0);
    let crc = crc32(&[&page[..CRC_AT]]);
    put(page, CRC_AT, &crc.to_le_bytes());
}

/// A journal slot before its first generation, `xm1_trace_wire::journal::SEED_TAG`: 1 in slot A, 0 in slot B.
pub fn journal_seed(side: Side, page: &mut Record) {
    page.fill(0);
    page[..16].copy_from_slice(b"XM1JNL01BOOTJ001");
    page[16] = u8::from(side == Side::A);
    let crc = crc32(&[&page[..CRC_AT]]);
    put(page, CRC_AT, &crc.to_le_bytes());
}

pub fn card_of(record: &Record) -> CardNumber {
    let mut card = [0; 8];
    card.copy_from_slice(&record[at::CARD..at::BODY]);
    CardNumber(card)
}

/// Whether `other`, the record beside `held`, may be replaced: a cut one, or one of our format and body that is not
/// newer than `held`, or the one with the CRC `tried`.
pub fn may_follow(held: &Record, other: &Record, tried: Option<RecordCrc>) -> bool {
    if u32_at(other, CRC_AT) != crc32(&[&other[..CRC_AT]]) || tried == Some(RecordCrc::of(other)) {
        return true;
    }
    let owner = &other[at::BODY..at::RESERVED];
    other[..MAGIC.len()] == MAGIC
        && u16_at(other, at::VERSION) <= VERSION
        && (is_zero(owner) || *owner == held[at::BODY..at::RESERVED])
        && u32_at(other, at::GENERATION) <= u32_at(held, at::GENERATION)
}

/// What the next slot changes in its base.
pub struct Changes<'a> {
    /// Rising by id.
    pub settings: &'a [Change],
    /// Leaves the base's overlay out.
    pub without_base: bool,
    pub entries: &'a [EntryChange; BANK_ENTRIES],
    pub default: Option<Option<EntryIndex>>,
    pub current: Option<EntryIndex>,
    pub counter: Option<Counter>,
    pub gains: Option<Gains>,
}

pub struct Header {
    pub generation: Generation,
    pub build: BuildId,
    pub card: CardNumber,
    pub body: BodyIdentity,
}

/// Fills `page` with `base` under `changes`. Entries without a change and sections this format does not know are carried over.
pub fn build(page: &mut Record, header: &Header, base: &Slot, changes: &Changes) -> Result<(), TooLong> {
    page.fill(0);
    page[..MAGIC.len()].copy_from_slice(&MAGIC);
    put(page, at::VERSION, &VERSION.to_le_bytes());
    put(page, at::HEADER_LENGTH, &(HEADER_BYTES as u16).to_le_bytes());
    put(page, at::GENERATION, &header.generation.0.to_le_bytes());
    put(page, at::BUILD, &header.build.0.to_le_bytes());
    put(page, at::CARD, &header.card.0);
    put(page, at::BODY, &header.body.0);

    let kept = if changes.without_base { Parts(&[]) } else { base.overlay() };
    let mut writer = Writer { page, at: HEADER_BYTES };
    writer.section(section::OVERLAY, |writer| merge(writer, kept, changes.settings))?;
    writer.section(section::BANK, |writer| write_bank(writer, base.bank(), changes))?;
    if let Some(counter) = changes.counter.max(base.counter()) {
        writer.section(section::COUNTER, |writer| {
            writer.write(&counter.folder.to_le_bytes())?;
            writer.write(&counter.file.to_le_bytes())
        })?;
    }
    if let Some(gains) = changes.gains.or(base.gains()) {
        writer.section(section::GAINS, |writer| gains.0.iter().try_for_each(|gain| writer.write(&gain.to_le_bytes())))?;
    }
    Parts(base.sections).filter(|part| part.number > section::GAINS).try_for_each(|part| writer.part(part))?;
    let used = writer.at as u32;
    put(page, at::USED, &used.to_le_bytes());
    let crc = crc32(&[&page[..CRC_AT]]);
    put(page, CRC_AT, &crc.to_le_bytes());
    Ok(())
}

#[derive(Clone, Copy)]
struct Part<'a> {
    number: u16,
    bytes: &'a [u8],
}

/// Ends at the first part that does not fit; `rising` tells that from the end.
#[derive(Clone, Copy)]
struct Parts<'a>(&'a [u8]);

impl<'a> Iterator for Parts<'a> {
    type Item = Part<'a>;

    fn next(&mut self) -> Option<Part<'a>> {
        let (head, rest) = self.0.split_at_checked(PART_HEADER_BYTES)?;
        let (bytes, rest) = rest.split_at_checked(usize::from(u16_at(head, 2)))?;
        self.0 = rest;
        Some(Part { number: u16_at(head, 0), bytes })
    }
}

fn rising(bytes: &[u8]) -> bool {
    let mut parts = Parts(bytes);
    let mut last = None;
    while let Some(part) = parts.next() {
        if last.is_some_and(|last| part.number <= last) {
            return false;
        }
        last = Some(part.number);
    }
    parts.0.is_empty()
}

fn note(part: Part) -> Option<Note> {
    let code = <[u8; 2]>::try_from(part.bytes).ok()?;
    Some(Note { id: PropertyId(part.number), code: StoredCode(u16::from_le_bytes(code)) })
}

fn merge(writer: &mut Writer, base: Parts, changes: &[Change]) -> Result<(), TooLong> {
    let mut base = base.peekable();
    for change in changes {
        while let Some(part) = base.next_if(|part| part.number < change.id.0) {
            writer.part(part)?;
        }
        base.next_if(|part| part.number == change.id.0);
        if let Some(code) = change.code {
            writer.part(Part { number: change.id.0, bytes: &code.0.to_le_bytes() })?;
        }
    }
    base.try_for_each(|part| writer.part(part))
}

struct Writer<'p> {
    page: &'p mut Record,
    at: usize,
}

impl Writer<'_> {
    fn write(&mut self, bytes: &[u8]) -> Result<(), TooLong> {
        let end = self.at + bytes.len();
        if end > CRC_AT {
            return Err(TooLong);
        }
        self.page[self.at..end].copy_from_slice(bytes);
        self.at = end;
        Ok(())
    }

    fn part(&mut self, part: Part) -> Result<(), TooLong> {
        self.write(&part.number.to_le_bytes())?;
        self.write(&(part.bytes.len() as u16).to_le_bytes())?;
        self.write(part.bytes)
    }

    fn section(&mut self, number: u16, body: impl FnOnce(&mut Self) -> Result<(), TooLong>) -> Result<(), TooLong> {
        let start = self.at;
        self.part(Part { number, bytes: &[] })?;
        body(self)?;
        let length = (self.at - start - PART_HEADER_BYTES) as u16;
        put(self.page, start + 2, &length.to_le_bytes());
        Ok(())
    }
}

fn write_bank(writer: &mut Writer, base: Bank, changes: &Changes) -> Result<(), TooLong> {
    let head = writer.at;
    writer.write(&[0; BANK_HEADER_BYTES])?;
    let mut filled = 0u8;
    for (index, change) in changes.entries.iter().enumerate() {
        filled |= match change {
            EntryChange::Kept => writer.write(base.entry_bytes(index)).map(|()| u8::from(base.filled(index)))?,
            EntryChange::Cleared => writer.write(&[0; ENTRY_BYTES]).map(|()| 0)?,
            EntryChange::Saved(entry) => writer.write(&entry.name).and_then(|()| writer.write(&entry.payload)).map(|()| 1)?,
        } << index;
    }
    let number = |choice: Option<EntryIndex>| choice.filter(|entry| filled >> entry.0 & 1 == 1).map_or(0, |entry| entry.0 + 1);
    let default = number(changes.default.unwrap_or(base.default()));
    let current = number(changes.current.or(base.current()));
    put(writer.page, head, &[default, current, filled, 0]);
    Ok(())
}

fn parse_counter(bytes: &[u8]) -> Option<Counter> {
    (bytes.len() == 4).then(|| Counter { folder: u16_at(bytes, 0), file: u16_at(bytes, 2) })
}

fn put(page: &mut Record, at: usize, bytes: &[u8]) {
    page[at..at + bytes.len()].copy_from_slice(bytes);
}

fn is_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|&byte| byte == 0)
}

pub(crate) fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

pub(crate) fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

pub fn crc32(parts: &[&[u8]]) -> u32 {
    !parts.iter().copied().flatten().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |word, _| (word >> 1) ^ ((word & 1).wrapping_neg() & 0xedb8_8320))
    })
}
