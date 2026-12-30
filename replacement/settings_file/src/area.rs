//! Our area on a card: sectors 64 to 127, behind a GUID table's 1 to 33 and before the first partition.
//! `recovery/CardArea.hs` lays it out.

use crate::record::{crc32, u32_at, CardNumber, Record, Side, RECORD_BYTES};

pub const SECTOR_BYTES: usize = 512;
pub const SLOT_SECTORS: usize = 8;
pub type SectorPage = [u8; SECTOR_BYTES];
pub type SlotPage = [u8; SLOT_SECTORS * SECTOR_BYTES];

const TAG_BYTES: usize = 8;
const CRC_AT: usize = SECTOR_BYTES - 4;
const PAYLOAD_BYTES: usize = SECTOR_BYTES - TAG_BYTES;

const _: () = assert!(SLOT_SECTORS * PAYLOAD_BYTES == RECORD_BYTES);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Sector(pub u32);

const AREA_END: u32 = 128;

/// The area's units. The numbers are part of each sector's tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Unit {
    SettingsA = 0,
    SettingsB = 1,
    JournalA = 2,
    JournalB = 3,
    Marker = 4,
}

impl Unit {
    pub const fn first(self) -> Sector {
        Sector(match self {
            Self::SettingsA => 64,
            Self::JournalA => 72,
            Self::Marker => 88,
            Self::SettingsB => 112,
            Self::JournalB => 120,
        })
    }
}

impl From<Side> for Unit {
    fn from(side: Side) -> Self {
        match side {
            Side::A => Self::SettingsA,
            Side::B => Self::SettingsB,
        }
    }
}

const TABLE_AT: usize = 0x1be;
const TABLE_ENTRY_BYTES: usize = 16;
const UNUSED: u8 = 0;
/// FAT16, FAT32, and exFAT's type.
const ACCEPTED: [u8; 6] = [0x04, 0x06, 0x07, 0x0b, 0x0c, 0x0e];

/// Whether sector 0 is a partition table whose partitions all start behind the area. The boot ROM starts from the first
/// entry, so that one must be in use.
pub fn leaves_the_area_free(sector: &SectorPage) -> bool {
    // The boot ROM takes a sector 0 with these letters for a volume without a table.
    let volume = [54, 82].iter().any(|&at| sector[at..at + 2] == *b"FA");
    let mut entries = sector[TABLE_AT..SECTOR_BYTES - 2].chunks_exact(TABLE_ENTRY_BYTES);
    let free = |entry: &[u8]| {
        entry[0] & 0x7f == 0 && ACCEPTED.contains(&entry[4]) && u32_at(entry, 8) >= AREA_END && u32_at(entry, 12) != 0
    };
    sector[SECTOR_BYTES - 2..] == [0x55, 0xaa]
        && !volume
        && entries.next().is_some_and(free)
        && entries.all(|entry| entry[4] == UNUSED || free(entry))
}

const MARKER_MAGIC: [u8; 8] = *b"XM1AREA1";
const MARKER_CARD_AT: usize = 8;
const MARKER_MAP_AT: usize = 16;

/// The card number of a whole marker with this map.
pub fn read_marker(sector: &SectorPage) -> Option<CardNumber> {
    let card = CardNumber(*sector[MARKER_CARD_AT..].first_chunk()?);
    let mut words = sector[MARKER_MAP_AT..PAYLOAD_BYTES].chunks_exact(4).map(|word| u32_at(word, 0));
    let map = [Unit::SettingsA, Unit::SettingsB, Unit::JournalA, Unit::JournalB].map(|unit| unit.first().0);
    (sector[..MARKER_CARD_AT] == MARKER_MAGIC
        && map.into_iter().all(|first| words.next() == Some(first))
        && words.all(|word| word == 0)
        && Place { card, unit: Unit::Marker }.tagged(0, sector))
    .then_some(card)
}

/// A unit of one card. Each of its sectors ends with a tag: the low half of the card number, then a CRC over the card
/// number, the sector's number on the card, the unit, the position in it and the sector up to the CRC.
#[derive(Clone, Copy)]
pub struct Place {
    pub card: CardNumber,
    pub unit: Unit,
}

impl Place {
    fn crc(&self, position: usize, sector: &[u8]) -> [u8; 4] {
        let number = (self.unit.first().0 + position as u32).to_le_bytes();
        crc32(&[&self.card.0, &number, &[self.unit as u8, position as u8], &sector[..CRC_AT]]).to_le_bytes()
    }

    fn tagged(&self, position: usize, sector: &[u8]) -> bool {
        sector[PAYLOAD_BYTES..CRC_AT] == self.card.0[..4] && sector[CRC_AT..] == self.crc(position, sector)
    }

    /// Whether every sector was written by us for this place on this card, by one write or several.
    pub fn wrote(&self, page: &SlotPage) -> bool {
        page.chunks_exact(SECTOR_BYTES).enumerate().all(|(position, sector)| self.tagged(position, sector))
    }

    pub fn encode(&self, record: &Record, page: &mut SlotPage) {
        for (position, (sector, payload)) in page.chunks_exact_mut(SECTOR_BYTES).zip(record.chunks_exact(PAYLOAD_BYTES)).enumerate() {
            sector[..PAYLOAD_BYTES].copy_from_slice(payload);
            sector[PAYLOAD_BYTES..CRC_AT].copy_from_slice(&self.card.0[..4]);
            let crc = self.crc(position, sector);
            sector[CRC_AT..].copy_from_slice(&crc);
        }
    }

    /// Whether `page` is `record` as `encode` writes it.
    pub fn holds(&self, page: &SlotPage, record: &Record) -> bool {
        self.wrote(page) && page.chunks_exact(SECTOR_BYTES).map(|sector| &sector[..PAYLOAD_BYTES]).eq(record.chunks_exact(PAYLOAD_BYTES))
    }
}

/// Moves the sectors' payloads together at the page's front.
pub fn decode(page: &mut SlotPage) -> &Record {
    for position in 1..SLOT_SECTORS {
        let from = position * SECTOR_BYTES;
        page.copy_within(from..from + PAYLOAD_BYTES, position * PAYLOAD_BYTES);
    }
    let Some(record) = page.first_chunk() else { unreachable!() };
    record
}
