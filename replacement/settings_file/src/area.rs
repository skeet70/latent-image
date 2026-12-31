//! Our area on a card: sectors 64 to 127, behind a GUID table's 1 to 33 and before the first partition.
//! `recovery/CardArea.hs` lays it out.

use crate::record::{crc32, BodyIdentity, CardNumber, Record, Side, RECORD_BYTES};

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

pub const AREA: core::ops::Range<u32> = 64..128;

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
    let volume = sector[54..56] == *b"FA" || sector[82..84] == *b"FA";
    let (entries, _) = sector[TABLE_AT..SECTOR_BYTES - 2].as_chunks::<TABLE_ENTRY_BYTES>();
    let free = |entry: &[u8; TABLE_ENTRY_BYTES]| {
        entry[0] & 0x7f == 0
            && ACCEPTED.contains(&entry[4])
            && u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) >= AREA.end
            && entry[12..] != [0; 4]
    };
    sector[SECTOR_BYTES - 2..] == [0x55, 0xaa]
        && !volume
        && entries.iter().enumerate().all(|(at, entry)| (at != 0 && entry[4] == UNUSED && entry[8..12] == [0; 4]) || free(entry))
}

const MARKER_MAGIC: [u8; 8] = *b"XM1AREA1";
const MARKER_CARD_AT: usize = 8;
const MARKER_MAP_AT: usize = 16;

const MARKER_MAP: [Unit; 4] = [Unit::SettingsA, Unit::SettingsB, Unit::JournalA, Unit::JournalB];

/// Follows the map in a marker whose slots are not all laid out yet, before the body that lays them out.
const UNFINISHED_AT: usize = MARKER_MAP_AT + 4 * MARKER_MAP.len();
const UNFINISHED: u32 = 1;

/// The front of `sectors` becomes the marker; the rest is left as it is.
pub fn encode_marker(card: CardNumber, unfinished_by: Option<&BodyIdentity>, sector: &mut SectorPage) {
    sector.fill(0);
    sector[..MARKER_CARD_AT].copy_from_slice(&MARKER_MAGIC);
    sector[MARKER_CARD_AT..MARKER_MAP_AT].copy_from_slice(&card.0);
    for (at, unit) in MARKER_MAP.iter().enumerate() {
        sector[MARKER_MAP_AT + 4 * at..][..4].copy_from_slice(&unit.first().0.to_le_bytes());
    }
    if let Some(body) = unfinished_by {
        sector[UNFINISHED_AT..][..4].copy_from_slice(&UNFINISHED.to_le_bytes());
        sector[UNFINISHED_AT + 4..][..16].copy_from_slice(&body.0);
    }
    Place { card, unit: Unit::Marker }.tag(0, sector);
}

/// The card number of a marker that `body` has not finished.
pub fn read_unfinished(sector: &SectorPage, body: &BodyIdentity) -> Option<CardNumber> {
    let card = CardNumber(*sector[MARKER_CARD_AT..].first_chunk()?);
    let mut expected = [0; SECTOR_BYTES];
    encode_marker(card, Some(body), &mut expected);
    (*sector == expected).then_some(card)
}

/// A card reports a block it has erased as zeros or as ones.
pub fn is_erased(sector: &SectorPage) -> bool {
    matches!(sector[0], 0 | 0xff) && sector.iter().all(|&byte| byte == sector[0])
}

/// The card number of a whole marker with this map.
pub fn read_marker(sector: &SectorPage) -> Option<CardNumber> {
    let card = CardNumber(*sector[MARKER_CARD_AT..].first_chunk()?);
    let (words, _) = sector[MARKER_MAP_AT..PAYLOAD_BYTES].as_chunks::<4>();
    let word = |at: usize| MARKER_MAP.get(at).map_or(0, |unit| unit.first().0);
    (sector[..MARKER_CARD_AT] == MARKER_MAGIC
        && words.iter().enumerate().all(|(at, bytes)| u32::from_le_bytes(*bytes) == word(at))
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
    fn crc(&self, position: usize, sector: &SectorPage) -> [u8; 4] {
        let number = (self.unit.first().0 + position as u32).to_le_bytes();
        crc32(&[&self.card.0, &number, &[self.unit as u8, position as u8], &sector[..CRC_AT]]).to_le_bytes()
    }

    fn tagged(&self, position: usize, sector: &SectorPage) -> bool {
        sector[PAYLOAD_BYTES..CRC_AT] == self.card.0[..4] && sector[CRC_AT..] == self.crc(position, sector)
    }

    /// Whether each sector is ours, as in `wrote`, or erased.
    pub fn began(&self, page: &SlotPage) -> bool {
        sectors(page).iter().enumerate().all(|(position, sector)| is_erased(sector) || self.tagged(position, sector))
    }

    /// Whether every sector was written by us for this place on this card, by one write or several.
    pub fn wrote(&self, page: &SlotPage) -> bool {
        sectors(page).iter().enumerate().all(|(position, sector)| self.tagged(position, sector))
    }

    pub fn encode(&self, record: &Record, page: &mut SlotPage) {
        for (position, (sector, payload)) in page.as_chunks_mut::<SECTOR_BYTES>().0.iter_mut().zip(record.chunks_exact(PAYLOAD_BYTES)).enumerate() {
            sector[..PAYLOAD_BYTES].copy_from_slice(payload);
            self.tag(position, sector);
        }
    }

    /// `encode` for a record that stands at the page's front.
    pub fn encode_in_place(&self, page: &mut SlotPage) {
        for at in (PAYLOAD_BYTES..RECORD_BYTES).rev() {
            move_byte(page, at, on_card(at));
        }
        for (position, sector) in page.as_chunks_mut().0.iter_mut().enumerate() {
            self.tag(position, sector);
        }
    }

    fn tag(&self, position: usize, sector: &mut SectorPage) {
        sector[PAYLOAD_BYTES..CRC_AT].copy_from_slice(&self.card.0[..4]);
        let crc = self.crc(position, sector);
        sector[CRC_AT..].copy_from_slice(&crc);
    }

    /// Whether `page` is `record` as `encode` writes it.
    pub fn holds(&self, page: &SlotPage, record: &Record) -> bool {
        self.wrote(page) && sectors(page).iter().map(|sector| &sector[..PAYLOAD_BYTES]).eq(record.chunks_exact(PAYLOAD_BYTES))
    }
}

fn sectors(page: &SlotPage) -> &[SectorPage] {
    page.as_chunks().0
}

/// Where the record's byte `at` stands in the slot.
fn on_card(at: usize) -> usize {
    at + at / PAYLOAD_BYTES * TAG_BYTES
}

/// The black box keeps the loops from becoming a call to `memmove`, which the bank does not hold.
fn move_byte(page: &mut SlotPage, from: usize, to: usize) {
    let byte = core::hint::black_box(page.get(from).copied());
    if let (Some(byte), Some(to)) = (byte, page.get_mut(to)) {
        *to = byte;
    }
}

/// Moves the sectors' payloads together at the page's front.
pub fn decode(page: &mut SlotPage) -> &Record {
    for at in PAYLOAD_BYTES..RECORD_BYTES {
        move_byte(page, on_card(at), at);
    }
    let Some(record) = page.first_chunk() else { unreachable!() };
    record
}
