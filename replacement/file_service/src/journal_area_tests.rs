use std::collections::BTreeMap;

use crate::completion::RawStatus;
use crate::journal_area::{copy, Port, Written};
use crate::raw_card::timed;
use crate::media_io::Sectors;
use xm1_settings_file::area::{Place, SlotPage, Unit};
use xm1_settings_file::record::{crc32, CardNumber};
use xm1_trace_wire::journal::{self, area, CAPACITY, CRC_OFFSET, RECORDS_OFFSET, RING_HEADER_BYTES, WRAP_CAPACITY, WRAP_OFFSET};
use xm1_trace_wire::journal_area_progress::{failure, Step, COPIES, FAILURE, TOO_SLOW};
use xm1_trace_wire::RECORD_BYTES;

const CARD: CardNumber = CardNumber(*b"01234567");
const FILE: [u32; 2] = [5000, 5008];
const BUILD: u32 = 77;

fn put(page: &mut [u8], at: u32, word: u32) {
    page[at as usize..at as usize + 4].copy_from_slice(&word.to_le_bytes());
}

fn sealed(page: &mut SlotPage, crc_at: u32) {
    let crc = crc32(&[&page[..crc_at as usize]]);
    put(page, crc_at, crc);
}

/// A record of the file whose other bytes are all different from their neighbours'.
fn record(generation: u32, build: u32) -> SlotPage {
    let mut page: SlotPage = core::array::from_fn(|at| (at as u8).wrapping_mul(31).wrapping_add(generation as u8));
    page[..16].copy_from_slice(&journal::TAG);
    let ring = RECORDS_OFFSET - RING_HEADER_BYTES;
    for (at, word) in [(16, generation), (20, build), (ring, RECORD_BYTES), (ring + 4, CAPACITY), (ring + 8, 3),
        (WRAP_OFFSET, RECORD_BYTES), (WRAP_OFFSET + 4, WRAP_CAPACITY), (WRAP_OFFSET + 8, 0), (WRAP_OFFSET + 12, 0)] {
        put(&mut page, at, word);
    }
    sealed(&mut page, CRC_OFFSET);
    page
}

struct Fake {
    sectors: BTreeMap<u32, [u8; 512]>,
    page: SlotPage,
    words: BTreeMap<u32, u32>,
    transfers: usize,
    writes: Vec<u32>,
    /// The transfer that fails, counted from 1, and its status.
    fails: Option<(usize, u32)>,
    torn_write: bool,
}

impl Fake {
    fn blank() -> Self {
        let mut table = [0; 512];
        table[0x1be + 4] = 0x0c;
        table[0x1be + 8..0x1be + 12].copy_from_slice(&2048u32.to_le_bytes());
        table[0x1be + 12..0x1be + 16].copy_from_slice(&100_000u32.to_le_bytes());
        table[510..].copy_from_slice(&[0x55, 0xaa]);
        Self { sectors: [(0, table)].into(), page: [0; 4096], words: BTreeMap::new(), transfers: 0, writes: Vec::new(), fails: None, torn_write: false }
    }

    fn prepared() -> Self {
        let mut card = Self::blank();
        let mut page = [0; 4096];
        page[..8].copy_from_slice(b"XM1AREA1");
        page[8..16].copy_from_slice(&CARD.0);
        for (at, first) in (16..).step_by(4).zip([64, 112, 72, 120]) { put(&mut page, at, first); }
        Place { card: CARD, unit: Unit::Marker }.encode_in_place(&mut page);
        card.sectors.insert(88, page[..512].try_into().unwrap());
        for unit in [Unit::JournalA, Unit::JournalB] {
            let mut page = [0; 4096];
            Place { card: CARD, unit }.encode_in_place(&mut page);
            card.put_slot(unit.first().0, &page);
        }
        card
    }

    fn put_slot(&mut self, first: u32, page: &SlotPage) {
        for (at, sector) in page.chunks_exact(512).enumerate() {
            self.sectors.insert(first + at as u32, sector.try_into().unwrap());
        }
    }

    fn slot(&self, first: u32) -> SlotPage {
        core::array::from_fn(|at| self.sectors.get(&(first + at as u32 / 512)).map_or(0, |sector| sector[at % 512]))
    }

    /// The writer's part: the file's slot, then the copy.
    fn generation(&mut self, generation: u32) -> bool {
        let source = FILE[generation as usize % 2];
        self.put_slot(source, &record(generation, BUILD));
        copy(self, &Written { generation, build: BUILD, source })
    }

    fn transfer(&mut self) -> Result<(), RawStatus> {
        self.transfers += 1;
        match self.fails {
            Some((at, status)) if at == self.transfers => Err(RawStatus(status)),
            _ => Ok(()),
        }
    }
}

impl Port for Fake {
    fn page(&mut self) -> &mut SlotPage { &mut self.page }

    fn read(&mut self, first: u32, Sectors(count): Sectors) -> Result<(), RawStatus> {
        self.transfer()?;
        let bytes = self.slot(first);
        self.page[..count as usize * 512].copy_from_slice(&bytes[..count as usize * 512]);
        Ok(())
    }

    fn write(&mut self, first: u32) -> Result<(), RawStatus> {
        let transfer = self.transfer();
        if transfer.is_err() && self.torn_write {
            self.sectors.insert(first, self.page[..512].try_into().unwrap());
        }
        transfer?;
        self.writes.push(first);
        let page = self.page;
        self.put_slot(first, &page);
        Ok(())
    }

    fn word(&self, at: u32) -> u32 { self.words.get(&at).copied().unwrap_or(0) }
    fn set_word(&mut self, at: u32, value: u32) { self.words.insert(at, value); }
}

#[test]
fn each_generation_goes_to_its_slot_as_the_files_record_without_the_gap() {
    let mut card = Fake::prepared();
    let mut before = card.sectors.clone();
    for generation in 2..=5 {
        assert!(card.generation(generation));
    }
    assert_eq!(card.writes, [120, 72, 120, 72]);
    assert_eq!((card.word(COPIES), card.word(FAILURE)), (0b11_1100, 0));
    for (generation, unit) in [(5, Unit::JournalA), (4, Unit::JournalB)] {
        let page = card.slot(unit.first().0);
        assert!(Place { card: CARD, unit }.wrote(&page));
        let copied: Vec<u8> = page.chunks_exact(512).flat_map(|sector| &sector[..504]).copied().collect();
        let mut wanted = record(generation, BUILD).to_vec();
        wanted.drain(area::GAP_OFFSET as usize..(area::GAP_OFFSET + area::GAP_BYTES) as usize);
        wanted[..16].copy_from_slice(&area::TAG);
        assert_eq!(copied[..area::CRC_OFFSET as usize], wanted[..area::CRC_OFFSET as usize]);
        assert_eq!(copied[area::CRC_OFFSET as usize..], crc32(&[&copied[..area::CRC_OFFSET as usize]]).to_le_bytes());
    }
    for unit in [Unit::JournalA, Unit::JournalB] {
        (0..8).for_each(|at| { before.remove(&(unit.first().0 + at)); });
    }
    before.retain(|sector, _| !(FILE[0]..FILE[0] + 16).contains(sector));
    assert!(before.iter().all(|(sector, bytes)| card.sectors[sector] == *bytes));
}

#[test]
fn a_card_that_is_not_ours_is_not_written_and_the_mount_stays() {
    type Spoil = fn(&mut Fake);
    let cards: [(Spoil, Step); 5] = [
        (|card| card.sectors.get_mut(&0).unwrap()[0x1be + 8..0x1be + 12].copy_from_slice(&64u32.to_le_bytes()), Step::Table),
        (|card| { card.sectors.remove(&88); }, Step::Marker),
        (|card| { card.sectors.insert(123, [0; 512]); }, Step::Target),
        (|card| { card.sectors.insert(120, *b"picture!".repeat(64).first_chunk().unwrap()); }, Step::Target),
        (|card| card.put_slot(120, &{ let mut page = [0; 4096]; Place { card: CARD, unit: Unit::JournalA }.encode_in_place(&mut page); page }), Step::Target),
    ];
    for (spoil, step) in cards {
        let mut card = Fake::prepared();
        spoil(&mut card);
        assert!(card.generation(2));
        assert_eq!((card.word(COPIES), card.word(FAILURE)), (0, failure(2, step, None)));
        let transfers = card.transfers;
        assert!(card.generation(3) && card.generation(4));
        assert_eq!((card.transfers, card.writes.len(), card.word(FAILURE)), (transfers, 0, failure(2, step, None)));
    }
}

#[test]
fn a_source_of_another_generation_or_build_is_not_copied() {
    for (generation, build) in [(3, BUILD), (2, BUILD + 1)] {
        let mut card = Fake::prepared();
        card.put_slot(FILE[0], &record(generation, build));
        assert!(copy(&mut card, &Written { generation: 2, build: BUILD, source: FILE[0] }));
        assert_eq!((card.writes.len(), card.word(FAILURE)), (0, failure(2, Step::Source, None)));
    }
    let mut card = Fake::prepared();
    let mut torn = record(2, BUILD);
    torn[4000] ^= 1;
    card.put_slot(FILE[0], &torn);
    assert!(copy(&mut card, &Written { generation: 2, build: BUILD, source: FILE[0] }));
    assert!(card.writes.is_empty());
}

#[test]
fn a_transfer_of_more_than_two_seconds_is_a_failed_one() {
    assert_eq!([(0, 0), (0, 200), (0, 201), (0x18, 1), (0x18, 8000)].map(|(raw, ticks)| timed(raw, ticks)), [0, 0, 0x4000, 0x18, 0x4018]);
}

#[test]
fn a_failed_transfer_asks_for_the_mount_and_ends_the_copies() {
    let steps = [Step::Table, Step::Marker, Step::Target, Step::Source, Step::Write];
    for (at, step) in steps.into_iter().enumerate() {
        for status in [5, 0, 0xffff_ffff, TOO_SLOW] {
            let mut card = Fake::prepared();
            assert!(card.generation(2));
            let first = card.slot(120);
            card.fails = Some((card.transfers + at + 1, status));
            assert!(!card.generation(3));
            assert_eq!((card.word(COPIES), card.word(FAILURE)), (0b100, failure(3, step, Some(status))));
            let transfers = card.transfers;
            assert!(card.generation(4) && card.generation(5));
            assert_eq!((card.transfers, card.slot(120)), (transfers, first));
        }
    }
}

#[test]
fn generation_five_partial_write_stops_later_area_copies_without_erasing_the_failed_slot() {
    let mut card = Fake::prepared();
    for generation in 2..=4 {
        assert!(card.generation(generation));
    }
    let before_a = card.slot(Unit::JournalA.first().0);
    let before_b = card.slot(Unit::JournalB.first().0);
    card.fails = Some((card.transfers + 5, 0x18));
    card.torn_write = true;
    assert!(!card.generation(5));
    assert_eq!((card.word(COPIES), card.word(FAILURE)), (0b1_1100, failure(5, Step::Write, Some(0x18))));
    let torn = card.slot(Unit::JournalA.first().0);
    assert_ne!(torn[..512], before_a[..512]);
    assert_eq!(torn[512..], before_a[512..]);
    let transfers = card.transfers;
    assert!(copy(&mut card, &Written { generation: 6, build: BUILD, source: FILE[0] }));
    assert_eq!(card.transfers, transfers);
    assert_eq!(card.slot(Unit::JournalA.first().0), torn);
    assert_eq!(card.slot(Unit::JournalB.first().0), before_b);
}
