use std::cell::RefCell;
use std::collections::BTreeMap;

use crate::area::{decode, Place, Sector, SectorPage, SlotPage, Unit};
use crate::notes::{NotInTable, Notes, Tick, Urgency};
use xm1_settings_table::{Codes, PropertyId, Setting, StoredCode, Table};

use crate::raw::{Card, Raw, Transfer};
use crate::record::*;
use crate::store::{Busy, MediumError, NotKept, Reading, Store};

const BODY: BodyIdentity = BodyIdentity([7; 16]);
const CARD: CardNumber = CardNumber([0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef]);
const START: Tick = Tick(u32::MAX - 100);
const FILM: PropertyId = PropertyId(0xfe);
const SIZE: PropertyId = PropertyId(0xf6);
const FREE: Busy = Busy { pictures_open: false, armed: false, half_pressed: false, usb_session: false };

const fn row(id: PropertyId, kept: bool) -> Setting {
    Setting { id, codes: Codes::Range(StoredCode(0), StoredCode(99)), default: None, in_custom_record: false, kept, commit: None, companions: &[] }
}

const TIMER: PropertyId = PropertyId(0x13a);
static TABLE: Table<8> = Table::new([
    row(PropertyId(0xf), true),
    row(PropertyId(0x1d), true),
    row(SIZE, true),
    row(FILM, true),
    row(PropertyId(0x104), true),
    row(PropertyId(0x129), true),
    row(TIMER, false),
    row(PropertyId(0x141), true),
]);

fn note(id: PropertyId, code: u16) -> Note {
    Note { id, code: StoredCode(code) }
}

fn later(ticks: u32) -> Tick {
    Tick(START.0.wrapping_add(ticks))
}

fn entry(byte: u8) -> BankEntry {
    BankEntry { name: [byte; 26], payload: [byte; 40] }
}

fn index(at: usize) -> EntryIndex {
    EntryIndex::new(at).unwrap()
}

fn reseal(page: &mut Record) {
    let crc = crc32(&[&page[..RECORD_BYTES - 4]]);
    page[RECORD_BYTES - 4..].copy_from_slice(&crc.to_le_bytes());
}

/// What `//recovery:prepare-sd-boot-card` puts into both slots.
fn empty(card: CardNumber) -> Record {
    let mut record = [0; RECORD_BYTES];
    record[..16].copy_from_slice(b"XM1SET01\x01\0\x40\0\x40\0\0\0");
    record[24..32].copy_from_slice(&card.0);
    reseal(&mut record);
    record
}

/// A card's two slots, a camera's store on it and the session's notes.
struct Camera {
    slots: [Record; 2],
    store: Store,
    notes: Notes<8>,
}

impl Camera {
    fn on(slots: [Record; 2]) -> Self {
        let mut store = Store::new(BODY, BuildId(1));
        let [a, b] = store.candidates();
        *a = slots[0];
        *b = slots[1];
        let _ = store.read(Ok([Reading::Ours; 2]));
        Self { slots, store, notes: Notes::new() }
    }

    fn with_empty_card() -> Self {
        Self::on([empty(CARD); 2])
    }

    fn write(&mut self, now: Tick, busy: Busy, power_off: bool, stored: impl FnOnce(&Record, &mut Record) -> bool) -> bool {
        let Some(replace) = self.store.begin(&mut self.notes, busy, now, power_off) else { return false };
        let good = stored(replace.record, &mut self.slots[replace.side as usize]);
        self.store.finished(&mut self.notes, if good { Ok(()) } else { Err(MediumError::Failed) }, now);
        true
    }

    fn tick(&mut self, now: Tick) -> bool {
        self.write(now, FREE, false, |page, slot| {
            *slot = *page;
            true
        })
    }

    fn not_kept(&self) -> Option<NotKept> {
        self.store.not_kept(&self.notes, START)
    }

    fn off_and_on(&self) -> Self {
        Self::on(self.slots)
    }

    fn settings(&self) -> Vec<(u16, u16)> {
        self.store.slot().map(|slot| slot.settings(&TABLE).map(|note| (note.id.0, note.code.0)).collect()).unwrap_or_default()
    }
}

#[test]
fn a_confirmed_setting_survives_power_off_two_seconds_later() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Settled, START).unwrap();
    assert!(!camera.tick(later(199)));
    assert!(camera.tick(later(200)));
    assert!(!camera.tick(later(5000)));
    assert_eq!(camera.off_and_on().settings(), [(FILM.0, 5)]);
}

#[test]
fn each_change_moves_the_write_and_a_dial_waits_ten_seconds() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Settled, START).unwrap();
    camera.notes.setting(&TABLE, note(FILM, 6), Urgency::Settled, later(150)).unwrap();
    assert!(!camera.tick(later(349)));
    assert!(camera.tick(later(350)));
    camera.notes.setting(&TABLE, note(SIZE, 1), Urgency::Deferred, later(400)).unwrap();
    assert!(!camera.tick(later(1399)));
    assert!(camera.tick(later(1400)));
    assert_eq!(camera.off_and_on().settings(), [(SIZE.0, 1), (FILM.0, 6)]);
}

#[test]
fn power_off_writes_what_is_noted_and_nothing_else() {
    let mut camera = Camera::with_empty_card();
    assert!(!camera.write(START, FREE, true, |_, _| true));
    camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Deferred, START).unwrap();
    assert!(camera.write(START, FREE, true, |_, _| true));
}

#[test]
fn nothing_is_written_while_pictures_an_armed_word_a_half_press_or_a_computer_hold() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Now, START).unwrap();
    let holds = [
        Busy { pictures_open: true, ..FREE },
        Busy { armed: true, ..FREE },
        Busy { half_pressed: true, ..FREE },
        Busy { usb_session: true, ..FREE },
    ];
    for busy in holds {
        assert!(!camera.write(START, busy, true, |_, _| true));
    }
    assert!(camera.tick(START));
}

#[test]
fn a_cut_after_any_sector_keeps_the_previous_settings() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Now, START).unwrap();
    camera.tick(START);
    for sectors in 0..8 {
        let mut cut = Camera { slots: camera.slots, ..camera.off_and_on() };
        cut.notes.setting(&TABLE, note(FILM, 6), Urgency::Now, START).unwrap();
        cut.write(START, FREE, false, |page, slot| {
            slot[..sectors * 504].copy_from_slice(&page[..sectors * 504]);
            true
        });
        let mut next = cut.off_and_on();
        assert_eq!(next.settings(), [(FILM.0, 5)], "after {sectors} sectors");
        next.notes.setting(&TABLE, note(FILM, 7), Urgency::Now, START).unwrap();
        assert!(next.tick(START));
        assert_eq!(next.off_and_on().settings(), [(FILM.0, 7)], "after {sectors} sectors");
    }
}

#[test]
fn every_order_of_a_cut_write_leaves_the_old_or_the_new_settings() {
    let mut camera = Camera::with_empty_card();
    for code in [5, 7] {
        camera.notes.setting(&TABLE, note(FILM, code), Urgency::Now, START).unwrap();
        camera.tick(START);
    }
    for unwritten in [None, Some(0), Some(0xff)] {
        for written in 0u32..256 {
            let mut cut = camera.off_and_on();
            cut.notes.setting(&TABLE, note(FILM, 6), Urgency::Now, START).unwrap();
            cut.write(START, FREE, false, |record, slot| {
                for (at, (part, new)) in slot.chunks_exact_mut(504).zip(record.chunks_exact(504)).enumerate() {
                    if written >> at & 1 == 1 {
                        part.copy_from_slice(new);
                    } else if let Some(byte) = unwritten {
                        part.fill(byte);
                    }
                }
                true
            });
            let seen = cut.off_and_on().settings();
            assert!(seen == [(FILM.0, 7)] || seen == [(FILM.0, 6)], "{unwritten:?} {written:02x} {seen:?}");
        }
    }
}

#[test]
fn a_failed_write_is_tried_once_more_and_then_not_again() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Now, START).unwrap();
    assert!(camera.write(START, FREE, false, |_, _| false));
    assert_eq!(camera.not_kept(), Some(NotKept::Failing));
    assert!(!camera.tick(later(999)));
    assert!(camera.write(later(1000), FREE, false, |_, _| false));
    assert_eq!(camera.not_kept(), Some(NotKept::Failing));
    camera.notes.setting(&TABLE, note(FILM, 6), Urgency::Now, later(2000)).unwrap();
    assert!(!camera.tick(later(9000)));
}

#[test]
fn a_change_during_the_write_is_written_afterwards() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Now, START).unwrap();
    let replace = camera.store.begin(&mut camera.notes, FREE, START, false).unwrap();
    camera.slots[replace.side as usize] = *replace.record;
    camera.notes.setting(&TABLE, note(FILM, 6), Urgency::Settled, START).unwrap();
    camera.store.finished(&mut camera.notes, Ok(()), START);
    assert_eq!(camera.off_and_on().settings(), [(FILM.0, 5)]);
    assert!(camera.tick(later(200)));
    assert_eq!(camera.off_and_on().settings(), [(FILM.0, 6)]);
}

#[test]
fn a_cancel_takes_back_a_value_that_was_already_written() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Now, START).unwrap();
    camera.tick(START);
    camera.notes.bank_restored(&TABLE, |_| StoredCode(2), later(50));
    assert!(camera.tick(later(250)));
    assert_eq!(camera.off_and_on().settings(), [(FILM.0, 2)]);
    camera.notes.bank_restored(&TABLE, |_| StoredCode(2), later(300));
    assert!(!camera.tick(later(9000)));
}

#[test]
fn a_newer_builds_entries_are_not_applied_but_survive_a_write() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Now, START).unwrap();
    camera.tick(START);
    let slot = &mut camera.slots[1];
    // The film entry becomes a forbidden value, an unknown number with three bytes follows it, and an unknown section ends the slot.
    let used = u32::from_le_bytes(slot[12..16].try_into().unwrap()) as usize;
    slot[72] = 200;
    slot.copy_within(74..used, 81);
    slot[74..81].copy_from_slice(&[0x01, 0x03, 3, 0, 9, 8, 7]);
    slot[66] += 7;
    slot[used + 7..used + 13].copy_from_slice(&[9, 0, 2, 0, 0xaa, 0xbb]);
    slot[12..16].copy_from_slice(&(used as u32 + 13).to_le_bytes());
    reseal(slot);

    let mut older = camera.off_and_on();
    assert_eq!(older.not_kept(), None);
    assert_eq!(older.settings(), []);
    assert_eq!(older.notes.setting(&TABLE, note(PropertyId(0x301), 1), Urgency::Now, START), Err(NotInTable));
    older.notes.setting(&TABLE, note(SIZE, 1), Urgency::Now, START).unwrap();
    assert!(older.tick(START));
    assert_eq!(older.settings(), [(SIZE.0, 1)]);
    let written = &older.slots[0];
    for kept in [&[0xfe, 0, 2, 0, 200, 0][..], &[0x01, 0x03, 3, 0, 9, 8, 7], &[9, 0, 2, 0, 0xaa, 0xbb]] {
        assert!(written.windows(kept.len()).any(|bytes| bytes == kept), "{kept:x?}");
    }
}

#[test]
fn back_to_the_cameras_own_settings_empties_the_overlay_and_keeps_the_bank() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Now, START).unwrap();
    camera.notes.save_entry(index(2), entry(9), START);
    camera.tick(START);
    camera.notes.drop_settings(START);
    camera.notes.setting(&TABLE, note(SIZE, 1), Urgency::Now, START).unwrap();
    camera.tick(START);
    let next = camera.off_and_on();
    assert_eq!(next.settings(), [(SIZE.0, 1)]);
    assert_eq!(next.store.slot().unwrap().bank().entry(index(2)), Some(entry(9)));
}

#[test]
fn a_cleared_entry_is_neither_default_nor_current() {
    let mut camera = Camera::with_empty_card();
    camera.notes.save_entry(index(0), entry(1), START);
    camera.notes.save_entry(index(6), entry(6), START);
    camera.notes.choose_default(Some(index(6)), START);
    camera.notes.use_entry(index(0), START);
    camera.tick(START);
    let next = camera.off_and_on();
    let bank = next.store.slot().unwrap().bank();
    assert_eq!((bank.default(), bank.current()), (Some(index(6)), Some(index(0))));
    camera.notes.clear_entry(index(6), START);
    camera.tick(START);
    let next = camera.off_and_on();
    let bank = next.store.slot().unwrap().bank();
    assert_eq!((bank.default(), bank.current(), bank.entry(index(6))), (None, Some(index(0)), None));
}

#[test]
fn the_counter_never_goes_back_and_a_series_puts_its_write_off_for_twenty_pictures() {
    let mut camera = Camera::with_empty_card();
    for file in 1..=19 {
        camera.notes.pictures_taken(Counter { folder: 101, file }, 1, later(100 * u32::from(file)));
        assert!(!camera.tick(later(100 * u32::from(file) + 99)));
    }
    camera.notes.pictures_taken(Counter { folder: 101, file: 20 }, 1, later(2000));
    assert!(camera.tick(later(2100)));
    camera.notes.pictures_taken(Counter { folder: 100, file: 999 }, 1, later(6000));
    assert!(camera.write(later(6000), FREE, true, |_, _| true));
    assert_eq!(camera.store.slot().unwrap().counter(), Some(Counter { folder: 101, file: 20 }));
}

#[test]
fn a_slot_that_is_not_ours_to_write_closes_the_file() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Now, START).unwrap();
    camera.tick(START);
    let cases: [(NotKept, fn(&mut Record)); 5] = [
        (NotKept::NewerFormat, |slot| slot[8] = 2),
        (NotKept::OtherBody, |slot| slot[32] ^= 1),
        (NotKept::Broken, |slot| slot.fill(0)),
        (NotKept::Broken, |slot| slot[48] = 1),
        (NotKept::Broken, |slot| slot[RECORD_BYTES - 5] = 1),
    ];
    for (reason, change) in cases {
        for side in 0..2 {
            let mut slots = camera.slots;
            change(&mut slots[side]);
            reseal(&mut slots[side]);
            let mut other = Camera::on(slots);
            assert_eq!(other.not_kept(), Some(reason), "slot {side}");
            other.notes.setting(&TABLE, note(FILM, 6), Urgency::Now, START).unwrap();
            assert!(!other.tick(START));
        }
    }
}

#[test]
fn a_doubled_number_makes_the_slot_unusable() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(&TABLE, note(SIZE, 1), Urgency::Now, START).unwrap();
    camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Now, START).unwrap();
    camera.tick(START);
    camera.slots[1][74] = SIZE.0 as u8;
    reseal(&mut camera.slots[1]);
    assert_eq!(camera.off_and_on().not_kept(), Some(NotKept::Broken));
}

#[test]
fn a_value_outside_the_table_takes_the_earlier_one_out() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Now, START).unwrap();
    camera.tick(START);
    camera.notes.setting(&TABLE, note(FILM, 6), Urgency::Now, START).unwrap();
    assert_eq!(camera.notes.setting(&TABLE, note(FILM, 100), Urgency::Now, START), Err(NotInTable));
    assert!(camera.tick(START));
    assert_eq!(camera.off_and_on().settings(), []);
}

#[test]
fn a_value_outside_the_table_is_not_noted_and_the_others_are_kept() {
    let mut camera = Camera::with_empty_card();
    assert_eq!(camera.notes.setting(&TABLE, note(FILM, 100), Urgency::Now, START), Err(NotInTable));
    for not_kept in [PropertyId(0x300), TIMER] {
        assert_eq!(camera.notes.setting(&TABLE, note(not_kept, 1), Urgency::Now, START), Err(NotInTable));
    }
    camera.notes.setting(&TABLE, note(SIZE, 1), Urgency::Now, START).unwrap();
    assert!(camera.tick(START));
    assert_eq!(camera.off_and_on().settings(), [(SIZE.0, 1)]);
}

#[test]
fn a_setting_taken_back_to_a_value_outside_the_table_leaves_the_overlay() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Now, START).unwrap();
    camera.tick(START);
    camera.notes.bank_restored(&TABLE, |_| StoredCode(100), START);
    assert!(camera.tick(later(200)));
    assert_eq!(camera.off_and_on().settings(), []);
    assert!(!camera.slots[0].windows(6).any(|bytes| bytes[..4] == [0xfe, 0, 2, 0]));
}

#[test]
fn an_overlay_that_does_not_fit_leaves_the_slot_and_is_tried_again() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Now, START).unwrap();
    camera.tick(START);
    // A newer build's section fills the record up to the last four bytes.
    let slot = &mut camera.slots[1];
    let used = u32::from_le_bytes(slot[12..16].try_into().unwrap()) as usize;
    let filler = RECORD_BYTES - 8 - used - 4;
    slot[used..used + 4].copy_from_slice(&[9, 0, filler as u8, (filler >> 8) as u8]);
    slot[12..16].copy_from_slice(&(RECORD_BYTES as u32 - 8).to_le_bytes());
    reseal(slot);
    let mut full = camera.off_and_on();
    full.notes.setting(&TABLE, note(SIZE, 1), Urgency::Now, START).unwrap();
    assert!(!full.tick(START));
    assert_eq!(full.not_kept(), Some(NotKept::TooLong));
    full.notes.drop_settings(START);
    assert!(full.tick(later(200)));
    assert_eq!(full.not_kept(), None);
}

#[test]
fn the_last_generation_is_not_written_over() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Now, START).unwrap();
    camera.tick(START);
    camera.slots[1][16..20].copy_from_slice(&u32::MAX.to_le_bytes());
    reseal(&mut camera.slots[1]);
    let mut last = camera.off_and_on();
    last.notes.setting(&TABLE, note(FILM, 6), Urgency::Now, START).unwrap();
    assert!(!last.tick(START));
    assert_eq!(last.not_kept(), Some(NotKept::Exhausted));
    assert_eq!(last.off_and_on().settings(), [(FILM.0, 5)]);
}

/// Card A in the reader, the media task's view of it and what was done to it.
#[derive(Clone)]
struct FakeCard {
    sectors: BTreeMap<Sector, SectorPage>,
    present: bool,
    locked: bool,
    attached: bool,
    attaches: u32,
    writes: Vec<Sector>,
    transfers: u32,
    /// The card is pulled during this transfer.
    pulled_at: Option<u32>,
    /// A slot that cannot be read this many times.
    unreadable: Option<(Unit, u32)>,
    refuses_writes: bool,
    loses_writes: bool,
    /// The supply ends after this many sectors more.
    sectors_left: Option<u32>,
    /// The transfer that takes too long.
    slow_at: Option<u32>,
    /// These reads, counted from the next one, pass without moving anything.
    empty_reads: core::ops::Range<usize>,
}

/// The tag at the end of one of our sectors, from the format's description.
fn tag(sector: &mut SectorPage, card: CardNumber, unit: Unit, position: u8) {
    let number = unit.first().0 + u32::from(position);
    sector[504..508].copy_from_slice(&card.0[..4]);
    let crc = crc32(&[&card.0, &number.to_le_bytes(), &[unit as u8, position], &sector[..508]]);
    sector[508..].copy_from_slice(&crc.to_le_bytes());
}

fn slot_of(record: &Record, card: CardNumber, unit: Unit) -> SlotPage {
    let mut page = [0; 4096];
    for (position, (sector, payload)) in page.chunks_exact_mut(512).zip(record.chunks_exact(504)).enumerate() {
        let mut bytes = [0; 512];
        bytes[..504].copy_from_slice(payload);
        tag(&mut bytes, card, unit, position as u8);
        sector.copy_from_slice(&bytes);
    }
    page
}

/// A partition table with one entry: type and first sector.
fn table(entries: &[(u8, u32)]) -> SectorPage {
    let mut sector = [0; 512];
    for (at, (kind, start)) in entries.iter().enumerate() {
        let entry = &mut sector[0x1be + 16 * at..][..16];
        entry[4] = *kind;
        entry[8..12].copy_from_slice(&start.to_le_bytes());
        entry[12..16].copy_from_slice(&1_000_000u32.to_le_bytes());
    }
    sector[510..].copy_from_slice(&[0x55, 0xaa]);
    sector
}

fn marker(card: CardNumber) -> SectorPage {
    let mut sector = [0; 512];
    sector[..8].copy_from_slice(b"XM1AREA1");
    sector[8..16].copy_from_slice(&card.0);
    for (at, first) in [64u32, 112, 72, 120].into_iter().enumerate() {
        sector[16 + 4 * at..][..4].copy_from_slice(&first.to_le_bytes());
    }
    tag(&mut sector, card, Unit::Marker, 0);
    sector
}

const MARKER: Sector = Sector(88);
const SLOTS: [Sector; 2] = [Sector(64), Sector(112)];
const UNITS: [Unit; 2] = [Unit::SettingsA, Unit::SettingsB];
const OTHER_CARD: CardNumber = CardNumber([9; 8]);

impl FakeCard {
    /// As the card tool leaves it.
    fn prepared(number: CardNumber) -> Self {
        let mut card = Self {
            sectors: BTreeMap::from([(Sector(0), table(&[(0x0c, 2048)])), (MARKER, marker(number))]),
            present: true,
            locked: false,
            attached: true,
            attaches: 0,
            writes: Vec::new(),
            transfers: 0,
            pulled_at: None,
            unreadable: None,
            refuses_writes: false,
            loses_writes: false,
            sectors_left: None,
            slow_at: None,
            empty_reads: 0..0,
        };
        for unit in UNITS {
            card.put(unit.first(), &slot_of(&empty(number), number, unit));
        }
        card
    }

    fn put(&mut self, first: Sector, bytes: &[u8]) {
        for (at, sector) in bytes.chunks_exact(512).enumerate() {
            self.sectors.insert(Sector(first.0 + at as u32), sector.try_into().unwrap());
        }
    }

    fn sector(&self, at: Sector) -> SectorPage {
        self.sectors.get(&at).copied().unwrap_or([0; 512])
    }

    fn transferred(&mut self) {
        self.attached = false;
        self.present &= self.pulled_at != Some(self.transfers);
        self.transfers += 1;
    }

    /// The transfer just made as its caller sees it.
    fn answer(&self, passed: bool) -> Transfer {
        if self.slow_at == Some(self.transfers - 1) {
            Transfer::TooSlow
        } else if passed {
            Transfer::Passed
        } else {
            Transfer::Failed
        }
    }
}

/// The test keeps the card in its hands while the medium has it.
struct Reader<'a> {
    card: &'a RefCell<FakeCard>,
    page: SlotPage,
}

impl Card for Reader<'_> {
    type Volume = ();
    type AttachMark = bool;

    fn volume(&self) -> Option<()> {
        self.card.borrow().present.then_some(())
    }

    fn locked(&self) -> bool {
        self.card.borrow().locked
    }

    fn page(&mut self) -> &mut SlotPage {
        &mut self.page
    }

    fn read(&mut self, first: Sector, count: usize) -> Transfer {
        let mut card = self.card.borrow_mut();
        card.transferred();
        let empty = card.empty_reads.contains(&0);
        card.empty_reads = card.empty_reads.start.saturating_sub(1)..card.empty_reads.end.saturating_sub(1);
        if empty {
            return card.answer(true);
        }
        for at in 0..count {
            self.page[at * 512..][..512].copy_from_slice(&card.sector(Sector(first.0 + at as u32)));
        }
        let passed = match &mut card.unreadable {
            Some((unit, times)) if unit.first() == first && *times > 0 => {
                *times -= 1;
                false
            }
            _ => true,
        };
        card.answer(passed)
    }

    fn write(&mut self, first: Sector) -> Transfer {
        let mut card = self.card.borrow_mut();
        card.transferred();
        card.writes.push(first);
        if !card.refuses_writes && !card.loses_writes {
            let left = card.sectors_left.map_or(8, |left| left.min(8)) as usize;
            card.sectors_left = card.sectors_left.map(|all| all - left as u32);
            card.put(first, &self.page[..left * 512]);
        }
        card.answer(!card.refuses_writes)
    }

    fn attach_mark(&self) -> bool {
        self.card.borrow().attached
    }

    fn restore(&mut self, mark: bool) {
        self.card.borrow_mut().attached = mark;
    }

    fn request_attach(&mut self) {
        self.card.borrow_mut().attaches += 1;
    }
}

/// A camera from switching on, over Card A.
struct Session<'a> {
    raw: Raw<Reader<'a>>,
    store: Store,
    notes: Notes<8>,
}

impl<'a> Session<'a> {
    fn on(card: &'a RefCell<FakeCard>) -> Self {
        let mut raw = Raw::new(Reader { card, page: [0; 4096] });
        let mut store = Store::new(BODY, BuildId(1));
        let answer = raw.read_candidates(&BODY, store.candidates(), || true);
        let _ = store.read(answer);
        Self { raw, store, notes: Notes::new() }
    }

    fn change(&mut self, code: u16, now: Tick) -> Option<Result<(), MediumError>> {
        self.notes.setting(&TABLE, note(FILM, code), Urgency::Now, now).unwrap();
        self.tick(now)
    }

    fn tick(&mut self, now: Tick) -> Option<Result<(), MediumError>> {
        let answer = self.raw.replace(&self.store.begin(&mut self.notes, FREE, now, false)?, || true);
        self.store.finished(&mut self.notes, answer, now);
        Some(answer)
    }

    fn not_kept(&self) -> Option<NotKept> {
        self.store.not_kept(&self.notes, START)
    }

    fn film(&self) -> Option<u16> {
        self.store.slot()?.settings(&TABLE).find(|note| note.id == FILM).map(|note| note.code.0)
    }

    /// A mount or the end of a USB session.
    fn look_again(&mut self) {
        let answer = self.store.held().map(|held| self.raw.confirm(&held));
        if let Some(answer) = answer {
            self.store.confirmed(answer);
        }
    }

    /// Out, and a card in again.
    fn card_moved(&mut self) {
        self.store.card_out();
        self.look_again();
    }
}

/// Every path ends with the volume attached or with an attach asked for.
fn ended(card: &RefCell<FakeCard>) -> bool {
    let card = card.borrow();
    card.attached || card.attaches > 0
}

fn prepared() -> RefCell<FakeCard> {
    RefCell::new(FakeCard::prepared(CARD))
}

/// A card whose slot B holds film 5 and whose slot A is the next target.
fn used() -> RefCell<FakeCard> {
    let card = prepared();
    assert_eq!(Session::on(&card).change(5, START), Some(Ok(())));
    card
}

/// `CardAreaTests.hs` pins the same CRCs for the card tool.
#[test]
fn the_card_tools_marker_and_empty_slots_are_the_ones_read_here() {
    assert_eq!(marker(CARD)[508..], 0x4481dee1u32.to_le_bytes());
    assert_eq!(UNITS.map(|unit| crc32(&[&slot_of(&empty(CARD), CARD, unit)])), [0x4b46f119, 0xa2a1c68e]);
    assert_eq!(Session::on(&prepared()).not_kept(), None);
}

#[test]
fn settings_go_to_the_two_slots_in_turn_and_nowhere_else() {
    let card = prepared();
    let before = card.borrow().sectors.clone();
    let mut session = Session::on(&card);
    for code in 1..=3 {
        assert_eq!(session.change(code, START), Some(Ok(())));
        assert_eq!(Session::on(&card).film(), Some(code));
    }
    let after = card.borrow();
    assert_eq!(after.writes, [SLOTS[1], SLOTS[0], SLOTS[1]]);
    assert!(after.attached && after.attaches == 0);
    let ours = |sector: &Sector| SLOTS.iter().any(|slot| (slot.0..slot.0 + 8).contains(&sector.0));
    assert!(after.sectors.iter().all(|(sector, bytes)| ours(sector) || before.get(sector) == Some(bytes)));
}

#[test]
fn a_card_whose_table_reaches_into_the_area_or_is_no_table_is_not_written() {
    let with = |change: fn(&mut SectorPage)| {
        let mut sector = table(&[(0x0c, 2048)]);
        change(&mut sector);
        sector
    };
    let tables = [
        [0; 512],
        table(&[]),
        table(&[(0x0c, 127)]),
        table(&[(0x0c, 63)]),
        table(&[(0x0c, 0)]),
        table(&[(0xee, 1)]),
        table(&[(0xee, 2048)]),
        table(&[(0x0c, 2048), (0xee, 1)]),
        table(&[(0x0c, 2048), (0x83, 4096)]),
        table(&[(0x0c, 2048), (0, 63)]),
        table(&[(0x0c, 2048), (0x0c, 4096), (0x0c, 8192), (0x0c, 100)]),
        table(&[(0, 0), (0x0c, 2048)]),
        with(|sector| sector[510] = 0),
        with(|sector| sector[54..57].copy_from_slice(b"FAT")),
        with(|sector| sector[82..85].copy_from_slice(b"FAT")),
        with(|sector| sector[0x1be] = 0xf4),
        with(|sector| sector[0x1be + 12..0x1be + 16].fill(0)),
    ];
    for (at, table) in tables.into_iter().enumerate() {
        let card = used();
        let mut running = Session::on(&card);
        card.borrow_mut().sectors.insert(Sector(0), table);
        card.borrow_mut().writes.clear();
        assert_eq!(running.change(6, START), Some(Err(MediumError::NotOurs)), "table {at}");
        assert_eq!(running.not_kept(), Some(NotKept::OtherCard), "table {at}");
        assert_eq!(Session::on(&card).not_kept(), Some(NotKept::NoArea), "table {at}");
        assert!(card.borrow().writes.is_empty() && ended(&card), "table {at}");
    }
    for table in [table(&[(0x07, 32768)]), table(&[(0x06, 135)]), table(&[(0x0b, 8192), (0x0e, 128)])] {
        let card = used();
        card.borrow_mut().sectors.insert(Sector(0), table);
        assert_eq!(Session::on(&card).change(6, START), Some(Ok(())));
    }
}

#[test]
fn a_format_that_clears_the_gap_is_seen_at_once_and_at_the_next_start() {
    let card = used();
    let mut session = Session::on(&card);
    {
        let mut card = card.borrow_mut();
        card.sectors.clear();
        card.sectors.insert(Sector(0), table(&[(0x0c, 8192)]));
        card.writes.clear();
    }
    session.look_again();
    assert_eq!(session.not_kept(), Some(NotKept::OtherCard));
    assert_eq!(session.change(6, START), None);
    let next = Session::on(&card);
    assert_eq!((next.not_kept(), next.film()), (Some(NotKept::Unclaimed), None));
    assert!(card.borrow().writes.is_empty());
}

#[test]
fn a_marker_that_is_not_whole_is_no_marker() {
    let changes: [fn(&mut SectorPage); 5] = [
        |sector| sector[0] ^= 1,
        |sector| sector[8] ^= 1,
        |sector| sector[16] ^= 1,
        |sector| sector[400] = 1,
        |sector| sector.fill(0),
    ];
    for change in changes {
        let card = used();
        change(card.borrow_mut().sectors.get_mut(&MARKER).unwrap());
        assert_eq!(Session::on(&card).not_kept(), Some(NotKept::NoArea));
    }
    // Whole markers of another layout.
    let changes: [fn(&mut SectorPage); 3] = [|sector| sector[7] = b'2', |sector| sector[16..20].copy_from_slice(&65u32.to_le_bytes()), |sector| sector[400] = 1];
    for change in changes {
        let mut other = marker(CARD);
        change(&mut other);
        tag(&mut other, CARD, Unit::Marker, 0);
        let card = used();
        card.borrow_mut().sectors.insert(MARKER, other);
        assert_eq!(Session::on(&card).not_kept(), Some(NotKept::NoArea));
    }
}

#[test]
fn a_slot_torn_by_a_cut_is_written_again_after_a_start() {
    for written in 1..8 {
        let card = used();
        let old = card.borrow().clone();
        assert_eq!(Session::on(&card).change(6, START), Some(Ok(())));
        for position in written..8 {
            let at = Sector(SLOTS[0].0 + position);
            let sector = old.sector(at);
            card.borrow_mut().sectors.insert(at, sector);
        }
        let mut next = Session::on(&card);
        assert_eq!(next.film(), Some(5), "{written} sectors");
        assert_eq!(next.change(7, START), Some(Ok(())), "{written} sectors");
        assert_eq!(Session::on(&card).film(), Some(7), "{written} sectors");
    }
}

#[test]
fn a_sector_that_is_not_ours_is_never_written_over() {
    let record = empty(CARD);
    let own = slot_of(&record, CARD, Unit::SettingsA);
    let sector = |page: &SlotPage, position: usize| -> SectorPage { page[position * 512..][..512].try_into().unwrap() };
    for position in 0..8 {
        let picture = core::array::from_fn(|at| (at * 7 + position) as u8);
        let mut half_tagged = sector(&own, position);
        half_tagged[504] ^= 1;
        let number = SLOTS[0].0 + position as u32;
        let crc = crc32(&[&CARD.0, &number.to_le_bytes(), &[Unit::SettingsA as u8, position as u8], &half_tagged[..508]]);
        half_tagged[508..].copy_from_slice(&crc.to_le_bytes());
        let strangers = [
            picture,
            [0; 512],
            [0xff; 512],
            sector(&slot_of(&record, CARD, Unit::SettingsB), position),
            sector(&slot_of(&record, CARD, Unit::JournalA), position),
            sector(&slot_of(&record, OTHER_CARD, Unit::SettingsA), position),
            sector(&own, (position + 1) % 8),
            half_tagged,
        ];
        for (kind, stranger) in strangers.into_iter().enumerate() {
            let card = used();
            let at = Sector(SLOTS[0].0 + position as u32);
            card.borrow_mut().sectors.insert(at, stranger);
            card.borrow_mut().writes.clear();
            let mut session = Session::on(&card);
            assert_eq!((session.film(), session.not_kept()), (Some(5), Some(NotKept::Damaged)), "kind {kind} at {position}");
            session.look_again();
            assert_eq!(session.change(6, START), None);
            assert_eq!(session.not_kept(), Some(NotKept::Damaged));
            assert!(card.borrow().writes.is_empty() && card.borrow().sector(at) == stranger);
        }
    }
}

#[test]
fn a_slot_spoilt_while_the_camera_is_on_is_not_written_and_the_sign_stays() {
    let card = used();
    let mut session = Session::on(&card);
    card.borrow_mut().sectors.insert(Sector(66), [0; 512]);
    assert_eq!(session.change(6, START), Some(Err(MediumError::Damaged)));
    session.look_again();
    assert_eq!(session.not_kept(), Some(NotKept::Damaged));
    assert_eq!(session.tick(later(9000)), None);
    assert_eq!(session.film(), Some(5));
    assert_eq!(card.borrow().writes.len(), 1);
}

#[test]
fn a_lost_newer_slot_loads_the_older_one_with_a_sign() {
    let card = used();
    assert_eq!(Session::on(&card).change(6, START), Some(Ok(())));
    card.borrow_mut().sectors.insert(Sector(66), [0xff; 512]);
    let session = Session::on(&card);
    assert_eq!((session.film(), session.not_kept()), (Some(5), Some(NotKept::Damaged)));
}

#[test]
fn a_newer_slot_beside_one_that_is_not_ours_loads_with_a_sign() {
    let card = used();
    assert_eq!(Session::on(&card).change(6, START), Some(Ok(())));
    card.borrow_mut().sectors.insert(SLOTS[1], [0; 512]);
    let session = Session::on(&card);
    assert_eq!((session.film(), session.not_kept()), (Some(6), Some(NotKept::Damaged)));
}

#[test]
fn two_slots_that_are_not_ours_load_nothing() {
    let card = used();
    for slot in SLOTS {
        card.borrow_mut().sectors.insert(slot, [0; 512]);
    }
    let session = Session::on(&card);
    assert_eq!((session.film(), session.not_kept()), (None, Some(NotKept::Damaged)));
}

#[test]
fn a_slot_of_a_newer_format_beside_a_damaged_one_is_still_named() {
    let card = used();
    let mut record = empty(CARD);
    record[8] = 2;
    reseal(&mut record);
    card.borrow_mut().put(SLOTS[1], &slot_of(&record, CARD, Unit::SettingsB));
    card.borrow_mut().sectors.insert(SLOTS[0], [0; 512]);
    assert_eq!(Session::on(&card).not_kept(), Some(NotKept::NewerFormat));
}

/// Every mix of an old and a new slot, then a start, a second cut write, a start and a write.
#[test]
fn a_write_cut_twice_leaves_settings_that_were_saved_and_can_be_written() {
    let card = used();
    for code in [6, 7] {
        assert_eq!(Session::on(&card).change(code, START), Some(Ok(())));
    }
    let mixed = |old: &FakeCard, new: &FakeCard, written: u32| {
        let mut mix = old.clone();
        for position in (0..8).filter(|position| written >> position & 1 == 1) {
            mix.sectors.insert(Sector(64 + position), new.sector(Sector(64 + position)));
        }
        RefCell::new(mix)
    };
    let old = card.borrow().clone();
    assert_eq!(Session::on(&card).change(8, START), Some(Ok(())));
    for first in 0..255 {
        let cut = mixed(&old, &card.borrow(), first);
        let before = cut.borrow().clone();
        let mut next = Session::on(&cut);
        assert!([Some(7), Some(8)].contains(&next.film()), "{first:02x}");
        assert_eq!(next.change(9, START), Some(Ok(())), "{first:02x}");
        for second in [0, 1, 0x80, 0x55, 0xfe, 0x7f] {
            let twice = mixed(&before, &cut.borrow(), second);
            let mut again = Session::on(&twice);
            assert!([Some(7), Some(8), Some(9)].contains(&again.film()), "{first:02x} {second:02x}");
            assert_eq!(again.change(10, START), Some(Ok(())));
            assert_eq!(Session::on(&twice).film(), Some(10));
        }
    }
}

/// A card and its copy, swapped without a report after every pair of histories.
#[test]
fn a_copied_card_is_written_only_where_it_equals_the_one_last_seen() {
    let base = used();
    assert_eq!(Session::on(&base).change(6, START), Some(Ok(())));
    let histories: [&[u16]; 7] = [&[], &[3], &[4], &[3, 4], &[4, 3], &[3, 4, 5], &[3, 4, 5, 7]];
    let after = |history: &[u16]| {
        let card = RefCell::new(base.borrow().clone());
        for &code in history {
            assert_eq!(Session::on(&card).change(code, START), Some(Ok(())));
        }
        card.borrow_mut().writes.clear();
        card
    };
    for mine in histories {
        for theirs in histories {
            let card = after(mine);
            let mut session = Session::on(&card);
            card.replace(after(theirs).into_inner());
            session.change(9, START);
            assert_eq!(!card.borrow().writes.is_empty(), mine == theirs, "{mine:?} {theirs:?}");
        }
    }
}

#[test]
fn a_card_pulled_while_the_candidates_are_read_gets_no_other_transfer() {
    for pulled_at in 0..4 {
        let card = used();
        card.borrow_mut().transfers = 0;
        card.borrow_mut().pulled_at = Some(pulled_at);
        let session = Session::on(&card);
        assert_eq!((card.borrow().transfers, session.not_kept()), (pulled_at + 1, Some(NotKept::Absent)));
    }
}

#[test]
fn a_whole_slot_from_another_place_or_card_does_not_load() {
    for (card_number, unit) in [(CARD, Unit::SettingsB), (OTHER_CARD, Unit::SettingsA)] {
        let card = prepared();
        let mut record = empty(card_number);
        record[16] = 9;
        reseal(&mut record);
        card.borrow_mut().put(SLOTS[0], &slot_of(&record, card_number, unit));
        let session = Session::on(&card);
        assert_eq!(session.store.slot().map(|slot| slot.generation()), Some(Generation(0)));
        assert_eq!(session.not_kept(), Some(NotKept::Damaged));
    }
}

#[test]
fn the_other_slot_is_not_written_when_someone_else_did() {
    let changes: [fn(&mut Record); 4] = [
        |record| record[8] = 2,
        |record| record[32..48].fill(1),
        |record| record[16] = 9,
        |record| record[0] = b'Y',
    ];
    for change in changes {
        let card = used();
        let mut session = Session::on(&card);
        let mut record = empty(CARD);
        change(&mut record);
        reseal(&mut record);
        card.borrow_mut().put(SLOTS[0], &slot_of(&record, CARD, Unit::SettingsA));
        assert_eq!(session.change(6, START), Some(Err(MediumError::NotOurs)));
        assert_eq!(card.borrow().writes.len(), 1);
    }
}

#[test]
fn a_held_slot_with_a_spoilt_tag_is_not_the_one_last_seen() {
    let card = used();
    let mut session = Session::on(&card);
    card.borrow_mut().sectors.get_mut(&SLOTS[1]).unwrap()[511] ^= 1;
    assert_eq!(session.change(6, START), Some(Err(MediumError::NotOurs)));
    assert_eq!(card.borrow().writes.len(), 1);
}

#[test]
fn after_a_card_went_out_no_card_is_read_or_written_until_the_next_start() {
    let counts = |card: &RefCell<FakeCard>| (card.borrow().transfers, card.borrow().writes.len());
    let refused = |session: &mut Session, card: &RefCell<FakeCard>| {
        let before = counts(card);
        session.card_moved();
        assert_eq!((session.film(), session.not_kept()), (Some(5), Some(NotKept::OtherCard)));
        assert_eq!(session.change(6, START), None);
        assert_eq!(session.tick(later(9000)), None);
        assert_eq!(counts(card), before);
    };
    let card = used();
    let mut session = Session::on(&card);
    refused(&mut session, &card);
    let first = card.replace(FakeCard::prepared(OTHER_CARD));
    refused(&mut session, &card);
    card.replace(first);
    refused(&mut session, &card);
    assert_eq!(Session::on(&card).film(), Some(5));
}

#[test]
fn another_card_whose_swap_was_not_reported_is_not_written_nor_the_first_one_after_it() {
    for used_before in [true, false] {
        let card = if used_before { used() } else { prepared() };
        let mut session = Session::on(&card);
        let first = card.replace(FakeCard::prepared(OTHER_CARD));
        assert_eq!(session.change(6, START), Some(Err(MediumError::NotOurs)));
        assert_eq!(session.not_kept(), Some(NotKept::OtherCard));
        assert!(card.borrow().writes.is_empty());
        card.replace(first);
        let writes = card.borrow().writes.len();
        session.look_again();
        assert_eq!(session.tick(later(9000)), None);
        assert_eq!(card.borrow().writes.len(), writes);
    }
}

#[test]
fn a_card_that_goes_out_during_a_read_or_a_write_ends_both() {
    let mut store = Store::new(BODY, BuildId(1));
    let [a, b] = store.candidates();
    *a = empty(CARD);
    *b = empty(CARD);
    store.card_out();
    assert_eq!(store.read(Ok([Reading::Ours; 2])).err(), Some(NotKept::OtherCard));
    let _ = store.candidates();
    assert_eq!(store.read(Ok([Reading::Ours; 2])).err(), Some(NotKept::OtherCard));

    for answer in [Ok(()), Err(MediumError::Absent)] {
        let mut camera = Camera::with_empty_card();
        camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Now, START).unwrap();
        assert!(camera.store.begin(&mut camera.notes, FREE, START, false).is_some());
        camera.store.card_out();
        camera.store.finished(&mut camera.notes, answer, START);
        assert_eq!(camera.store.not_kept(&camera.notes, START), Some(NotKept::OtherCard));
        assert!(camera.store.begin(&mut camera.notes, FREE, later(9000), true).is_none());
    }
}

#[test]
fn a_locked_card_is_read_and_not_written_until_it_is_unlocked() {
    let card = used();
    card.borrow_mut().locked = true;
    let mut session = Session::on(&card);
    assert_eq!(session.film(), Some(5));
    assert_eq!(session.change(6, START), Some(Err(MediumError::Locked)));
    assert_eq!(session.not_kept(), Some(NotKept::Locked));
    card.borrow_mut().locked = false;
    assert_eq!(session.tick(later(999)), None);
    assert_eq!(session.tick(later(1000)), Some(Ok(())));
    assert_eq!(session.not_kept(), None);
}

#[test]
fn a_card_pulled_during_any_transfer_gets_no_other() {
    const TRANSFERS: u32 = 6;
    for pulled_at in 0..=TRANSFERS {
        let card = prepared();
        let mut session = Session::on(&card);
        let start = card.borrow().transfers;
        card.borrow_mut().pulled_at = Some(start + pulled_at);
        let answer = session.change(5, START);
        let seen = card.borrow();
        if pulled_at == TRANSFERS {
            assert_eq!((answer, seen.transfers), (Some(Ok(())), start + TRANSFERS));
            continue;
        }
        assert_eq!(answer, Some(Err(MediumError::Absent)), "transfer {pulled_at}");
        assert_eq!((seen.transfers, seen.attaches), (start + pulled_at + 1, 1));
        assert_eq!(session.not_kept(), Some(NotKept::Absent));
    }
}

#[test]
fn a_card_that_is_absent_gets_no_transfer() {
    let card = prepared();
    let mut session = Session::on(&card);
    let before = card.borrow().transfers;
    card.borrow_mut().present = false;
    assert_eq!(session.change(5, START), Some(Err(MediumError::Absent)));
    assert_eq!(card.borrow().transfers, before);
}

#[test]
fn after_two_failed_writes_only_a_new_start_lifts_the_stop() {
    let faults: [fn(&mut FakeCard); 2] = [|card| card.refuses_writes = true, |card| card.loses_writes = true];
    for fault in faults {
        let card = used();
        let mut session = Session::on(&card);
        fault(&mut card.borrow_mut());
        card.borrow_mut().attaches = 0;
        assert_eq!(session.change(6, START), Some(Err(MediumError::Failed)));
        assert_eq!(card.borrow().attaches, 1);
        assert_eq!(session.film(), Some(5));
        assert_eq!(session.tick(START), None);
        assert_eq!(session.tick(later(1000)), Some(Err(MediumError::Failed)));
        for _ in 0..2 {
            session.look_again();
            assert_eq!(session.not_kept(), Some(NotKept::Failing));
            assert_eq!(session.change(6, later(9000)), None);
        }
        session.card_moved();
        assert_eq!(session.tick(later(9000)), None);
        assert_eq!(Session::on(&card).change(6, START), Some(Err(MediumError::Failed)));
    }
}

#[test]
fn after_one_transfer_that_took_too_long_nothing_is_transferred_until_the_next_start() {
    for at in 0..6 {
        let card = used();
        let mut session = Session::on(&card);
        let slow = card.borrow().transfers + at;
        {
            let mut card = card.borrow_mut();
            card.attaches = 0;
            card.slow_at = Some(slow);
        }
        assert_eq!(session.change(6, START), Some(Err(MediumError::TooSlow)), "transfer {at}");
        session.look_again();
        assert_eq!(session.tick(later(9000)), None);
        assert_eq!(session.not_kept(), Some(NotKept::Failing));
        assert_eq!((card.borrow().transfers, card.borrow().attaches), (slow + 1, 1));
        assert_eq!(Session::on(&card).change(7, START), Some(Ok(())));
    }
}

#[test]
fn a_slow_transfer_at_the_start_is_the_last_one() {
    for at in 0..4 {
        let card = used();
        let slow = card.borrow().transfers + at;
        card.borrow_mut().slow_at = Some(slow);
        let mut session = Session::on(&card);
        assert_eq!(session.not_kept(), Some(NotKept::Unread));
        assert_eq!(session.change(6, START), None);
        assert_eq!(card.borrow().transfers, slow + 1, "transfer {at}");
    }
}

#[test]
fn a_success_between_two_failures_starts_the_count_again() {
    let card = prepared();
    let mut session = Session::on(&card);
    for round in 0..3 {
        card.borrow_mut().refuses_writes = true;
        assert_eq!(session.change(5, later(round * 2000)), Some(Err(MediumError::Failed)));
        assert_eq!(session.not_kept(), Some(NotKept::Failing));
        card.borrow_mut().refuses_writes = false;
        assert_eq!(session.tick(later(round * 2000 + 1000)), Some(Ok(())));
        assert_eq!(session.not_kept(), None);
    }
    assert_eq!(session.store.slot().map(|slot| slot.generation()), Some(Generation(3)));
}

#[test]
fn a_slot_that_reads_at_the_second_try_is_used_and_an_attach_asked_for() {
    let card = used();
    assert_eq!(Session::on(&card).change(6, START), Some(Ok(())));
    card.borrow_mut().unreadable = Some((Unit::SettingsA, 1));
    let mut session = Session::on(&card);
    assert_eq!((session.film(), session.not_kept()), (Some(6), None));
    assert_eq!(card.borrow().attaches, 1);
    assert_eq!(session.change(7, START), Some(Ok(())));
}

#[test]
fn a_slot_that_cannot_be_read_keeps_the_session_from_writing() {
    let card = used();
    assert_eq!(Session::on(&card).change(6, START), Some(Ok(())));
    card.borrow_mut().unreadable = Some((Unit::SettingsA, 2));
    let mut session = Session::on(&card);
    assert_eq!((session.film(), session.not_kept()), (Some(5), Some(NotKept::Unread)));
    session.look_again();
    assert_eq!(session.change(7, START), None);
    assert_eq!(Session::on(&card).film(), Some(6));
}

#[test]
fn a_change_that_waits_for_a_minute_after_the_last_key_gives_the_sign() {
    let sign = |camera: &Camera, at: u32| camera.store.not_kept(&camera.notes, later(at));
    let usb = Busy { usb_session: true, ..FREE };
    let mut camera = Camera::with_empty_card();
    for at in (0..=9000).step_by(500) {
        camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Now, later(at)).unwrap();
        assert!(camera.store.begin(&mut camera.notes, usb, later(at), false).is_none());
        assert_eq!(sign(&camera, at), None);
    }
    assert!(camera.store.begin(&mut camera.notes, usb, later(14_999), false).is_none());
    assert_eq!((sign(&camera, 14_999), sign(&camera, 15_000)), (None, Some(NotKept::Overdue)));
    assert!(camera.tick(later(15_000)));
    assert_eq!(sign(&camera, 90_000), None);
}

#[test]
fn an_exposure_or_a_clip_of_any_length_gives_no_sign() {
    let sign = |camera: &Camera, at: u32| camera.store.not_kept(&camera.notes, later(at));
    let takes = [Busy { pictures_open: true, ..FREE }, Busy { armed: true, ..FREE }, Busy { half_pressed: true, ..FREE }];
    for take in takes {
        let mut camera = Camera::with_empty_card();
        camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Now, START).unwrap();
        for at in (0..=50_000).step_by(1000) {
            assert!(camera.store.begin(&mut camera.notes, take, later(at), false).is_none());
            assert_eq!(sign(&camera, at), None);
        }
        assert_eq!((sign(&camera, 55_999), sign(&camera, 56_000)), (None, Some(NotKept::Overdue)));
    }
}

#[test]
fn a_capture_hold_that_is_never_lifted_gives_the_sign_after_an_hour() {
    let hold = Busy { pictures_open: true, ..FREE };
    let mut camera = Camera::with_empty_card();
    let sign = |camera: &Camera, at: u32| camera.store.not_kept(&camera.notes, later(at));
    for start in [0, 1_000_000] {
        camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Now, later(start)).unwrap();
        for at in (0..365_000).step_by(1000) {
            assert!(camera.store.begin(&mut camera.notes, hold, later(start + at), false).is_none());
            assert_eq!(sign(&camera, start + at), None);
        }
        assert!(camera.store.begin(&mut camera.notes, hold, later(start + 365_000), false).is_none());
        assert_eq!(sign(&camera, start + 365_000), Some(NotKept::Overdue));
        assert!(camera.tick(later(start + 370_000)));
    }
}

#[test]
fn a_refused_request_is_tried_again_without_a_sign_or_a_count() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Now, START).unwrap();
    for round in 0..4 {
        let at = later(round * 1000);
        assert!(camera.store.begin(&mut camera.notes, FREE, at, false).is_some());
        camera.store.finished(&mut camera.notes, Err(MediumError::Busy), at);
        assert_eq!(camera.store.not_kept(&camera.notes, at), None);
        assert!(camera.store.writes());
    }
    assert!(camera.tick(later(4000)));
}

#[test]
fn the_numbers_of_the_reasons_stay() {
    use NotKept::*;
    let reasons = [Unread, NoArea, OtherBody, NewerFormat, Broken, OtherCard, Damaged, Locked, Absent, Exhausted, TooLong, Failing, Overdue, TooLate];
    assert!(reasons.into_iter().zip(1..).all(|(reason, number)| reason as u8 == number));
}

/// Stock's driver answers so after four failed tries.
#[test]
fn a_read_that_moved_nothing_counts_as_failed_wherever_it_happens() {
    for at in 0..5 {
        let card = used();
        let mut session = Session::on(&card);
        card.borrow_mut().attaches = 0;
        card.borrow_mut().empty_reads = at..at + 1;
        assert_eq!(session.change(6, START), Some(Err(MediumError::Failed)), "read {at}");
        assert_eq!(card.borrow().attaches, 1);
        assert_eq!(session.tick(later(1000)), Some(Ok(())));
        assert_eq!(Session::on(&card).film(), Some(6));
    }
    // A lost write whose read-back fails too.
    let card = used();
    let mut session = Session::on(&card);
    card.borrow_mut().loses_writes = true;
    card.borrow_mut().empty_reads = 4..5;
    assert_eq!(session.change(6, START), Some(Err(MediumError::Failed)));
    let card = used();
    card.borrow_mut().empty_reads = 0..8;
    assert_eq!(Session::on(&card).not_kept(), Some(NotKept::Unread));
}

#[test]
fn good_looks_between_two_failed_ones_start_their_count_again_but_not_the_writes() {
    let card = used();
    let mut session = Session::on(&card);
    for _ in 0..3 {
        card.borrow_mut().unreadable = Some((Unit::SettingsB, 1));
        session.look_again();
        assert_eq!(session.not_kept(), Some(NotKept::Failing));
        session.look_again();
        assert_eq!(session.not_kept(), None);
    }
    card.borrow_mut().refuses_writes = true;
    assert_eq!(session.change(6, START), Some(Err(MediumError::Failed)));
    session.look_again();
    assert_eq!(session.tick(later(1000)), Some(Err(MediumError::Failed)));
    session.look_again();
    assert_eq!(session.not_kept(), Some(NotKept::Failing));
    assert_eq!(session.change(7, later(9000)), None);
}

#[test]
fn a_write_without_an_answer_gives_the_sign_after_a_minute() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Now, START).unwrap();
    assert!(camera.store.begin(&mut camera.notes, FREE, START, false).is_some());
    assert_eq!(camera.store.not_kept(&camera.notes, later(5999)), None);
    assert_eq!(camera.store.not_kept(&camera.notes, later(6000)), Some(NotKept::Overdue));
    camera.store.finished(&mut camera.notes, Err(MediumError::Absent), later(7000));
    assert!(camera.tick(later(8000)));
    assert_eq!(camera.store.not_kept(&camera.notes, later(90_000)), None);
}

#[test]
fn a_change_during_a_write_counts_its_own_minute() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(&TABLE, note(FILM, 5), Urgency::Now, START).unwrap();
    assert!(camera.store.begin(&mut camera.notes, FREE, START, false).is_some());
    camera.notes.setting(&TABLE, note(FILM, 6), Urgency::Now, later(4000)).unwrap();
    camera.store.finished(&mut camera.notes, Ok(()), later(4100));
    assert_eq!(camera.store.not_kept(&camera.notes, later(9999)), None);
    assert_eq!(camera.store.not_kept(&camera.notes, later(10_000)), Some(NotKept::Overdue));
}

/// Each failed look asks for an attach, whose mount looks again.
#[test]
fn a_slot_that_no_longer_reads_ends_the_looks_after_two_failures() {
    let card = used();
    let mut session = Session::on(&card);
    card.borrow_mut().unreadable = Some((Unit::SettingsB, u32::MAX));
    session.look_again();
    let mut served = 0;
    while card.borrow().attaches > served {
        served += 1;
        assert!(served < 5);
        session.look_again();
    }
    assert_eq!(session.not_kept(), Some(NotKept::Failing));
    let transfers = card.borrow().transfers;
    assert_eq!(session.change(6, START), None);
    assert_eq!(card.borrow().transfers, transfers);
}

#[test]
fn the_marker_gets_a_second_try_at_the_start() {
    let card = used();
    card.borrow_mut().unreadable = Some((Unit::Marker, 1));
    let mut session = Session::on(&card);
    assert_eq!((session.film(), session.not_kept()), (Some(5), None));
    assert_eq!(session.change(6, START), Some(Ok(())));
    card.borrow_mut().unreadable = Some((Unit::Marker, 2));
    let session = Session::on(&card);
    assert_eq!((session.film(), session.not_kept()), (None, Some(NotKept::Unread)));
}

#[test]
fn the_sign_names_an_unreadable_slot_on_either_side() {
    let card = used();
    for unit in UNITS {
        card.borrow_mut().unreadable = Some((unit, 2));
        assert_eq!(Session::on(&card).not_kept(), Some(NotKept::Unread));
    }
}

#[test]
fn a_record_encoded_in_place_is_the_one_encoded_from_elsewhere() {
    let mut record = empty(CARD);
    for (at, byte) in record.iter_mut().enumerate() {
        *byte = (at * 7 + at / 251) as u8;
    }
    let place = Place { card: CARD, unit: Unit::JournalB };
    let (mut apart, mut in_place) = ([0; 4096], [0xee; 4096]);
    place.encode(&record, &mut apart);
    in_place[..RECORD_BYTES].copy_from_slice(&record);
    place.encode_in_place(&mut in_place);
    assert!(in_place == apart && place.wrote(&in_place));
    assert!(*decode(&mut in_place) == record);
}

/// A card from a shop or a computer: a partition table, and `fill` in front of the partition.
fn ordinary(fill: u8) -> RefCell<FakeCard> {
    let mut card = FakeCard::prepared(CARD);
    card.sectors.clear();
    card.sectors.insert(Sector(0), table(&[(0x0c, 8192)]));
    card.sectors.extend((64..128).map(|at| (Sector(at), [fill; 512])));
    RefCell::new(card)
}

const NEW: CardNumber = CardNumber(*b"ordinary");

impl Session<'_> {
    fn claim(&mut self) -> Result<(), MediumError> {
        assert!(self.store.claim(NEW));
        self.lay_out()
    }

    fn lay_out(&mut self) -> Result<(), MediumError> {
        let answer = self.store.layout().map(|layout| self.raw.lay_out(&layout, || true)).unwrap();
        self.store.laid_out(&mut self.notes, answer);
        answer
    }

    /// The camera says that it has formatted the card.
    fn formatted(&mut self) -> Result<(), MediumError> {
        assert!(self.store.formatted(NEW, &self.notes, true));
        self.lay_out()
    }
}

#[test]
fn an_ordinary_card_gets_the_card_tools_area_once_the_owner_agrees() {
    for fill in [0, 0xff] {
        let card = ordinary(fill);
        let mut session = Session::on(&card);
        assert_eq!((session.not_kept(), session.change(5, START)), (Some(NotKept::Unclaimed), None));
        assert!(card.borrow().writes.is_empty() && ended(&card));
        assert_eq!(session.claim(), Ok(()));
        assert_eq!(card.borrow().sector(Sector(88)), marker(NEW));
        let tool = FakeCard::prepared(NEW);
        assert!(UNITS.iter().all(|unit| (0..8).all(|at| card.borrow().sector(Sector(unit.first().0 + at)) == tool.sector(Sector(unit.first().0 + at)))));
        assert!(card.borrow().writes.iter().all(|first| (64..128).contains(&first.0)));
        assert_eq!(session.tick(START), Some(Ok(())));
        assert_eq!(Session::on(&card).film(), Some(5));
    }
}

#[test]
fn a_card_with_anything_in_front_of_its_pictures_gets_no_area() {
    for at in 64..128 {
        let card = ordinary(0);
        card.borrow_mut().sectors.get_mut(&Sector(at)).unwrap()[at as usize] = 1;
        let mut session = Session::on(&card);
        assert_eq!((session.not_kept(), session.store.claim(NEW)), (Some(NotKept::NoArea), false), "sector {at}");
    }
    let card = ordinary(0);
    let mut session = Session::on(&card);
    card.borrow_mut().sectors.insert(Sector(1), core::array::from_fn(|at| *b"EFI PART".get(at).unwrap_or(&0)));
    assert_eq!((session.claim(), session.not_kept()), (Err(MediumError::NotOurs), Some(NotKept::NoArea)));
    assert!(card.borrow().writes.is_empty());
}

#[test]
fn a_layout_cut_after_any_sector_is_finished_at_the_next_start() {
    // Six writes of eight sectors: the marker, the four units, the marker.
    for cut in 0..=48 {
        let card = ordinary(0xff);
        let mut session = Session::on(&card);
        card.borrow_mut().sectors_left = Some(cut);
        let _ = session.claim();
        card.borrow_mut().sectors_left = None;
        let next = Session::on(&card);
        assert_eq!(next.not_kept(), (cut == 0).then_some(NotKept::Unclaimed), "cut {cut}");
        drop(next);
        if cut > 0 {
            assert_eq!(Session::on(&card).change(5, START), Some(Ok(())), "cut {cut}");
            assert_eq!(card.borrow().sector(Sector(88)), marker(NEW));
        }
    }
}

#[test]
fn another_body_does_not_finish_a_layout() {
    let card = ordinary(0);
    let mut session = Session::on(&card);
    card.borrow_mut().sectors_left = Some(20);
    let _ = session.claim();
    card.borrow_mut().sectors_left = None;
    card.borrow_mut().writes.clear();
    let mut raw = Raw::new(Reader { card: &card, page: [0; 4096] });
    let mut other = Store::new(BodyIdentity([9; 16]), BuildId(1));
    let answer = raw.read_candidates(&BodyIdentity([9; 16]), other.candidates(), || true);
    assert_eq!((answer, card.borrow().writes.len()), (Err(MediumError::NotOurs), 0));
}

#[test]
fn a_cut_layout_is_left_alone_while_the_camera_is_in_use_or_the_card_is_locked() {
    let card = ordinary(0);
    let mut session = Session::on(&card);
    card.borrow_mut().sectors_left = Some(20);
    let _ = session.claim();
    card.borrow_mut().sectors_left = None;
    card.borrow_mut().writes.clear();
    let mut raw = Raw::new(Reader { card: &card, page: [0; 4096] });
    let mut store = Store::new(BODY, BuildId(1));
    assert_eq!(raw.read_candidates(&BODY, store.candidates(), || false), Err(MediumError::Busy));
    card.borrow_mut().locked = true;
    assert_eq!(raw.read_candidates(&BODY, store.candidates(), || true), Err(MediumError::Locked));
    assert!(card.borrow().writes.is_empty());
    card.borrow_mut().locked = false;
    assert_eq!(Session::on(&card).not_kept(), None);
}

#[test]
fn a_locked_ordinary_card_says_so_and_can_be_asked_for_again() {
    let card = ordinary(0);
    let mut session = Session::on(&card);
    card.borrow_mut().locked = true;
    assert_eq!((session.claim(), session.not_kept()), (Err(MediumError::Locked), Some(NotKept::Locked)));
    card.borrow_mut().locked = false;
    assert_eq!((session.claim(), session.not_kept()), (Ok(()), None));
}

/// What stock's format leaves of the area.
fn wipe(card: &RefCell<FakeCard>) {
    card.borrow_mut().sectors.extend((64..128).map(|at| (Sector(at), [0; 512])));
}

#[test]
fn a_formatted_card_carries_the_settings_again_in_both_slots() {
    let card = prepared();
    let mut session = Session::on(&card);
    assert_eq!(session.change(5, START), Some(Ok(())));
    // Noted and not yet written when the format comes.
    session.notes.setting(&TABLE, note(FILM, 6), Urgency::Settled, START).unwrap();
    wipe(&card);
    assert_eq!((session.formatted(), session.not_kept()), (Ok(()), None));
    assert!(!session.notes.any());
    assert_eq!(card.borrow().sector(Sector(88)), marker(NEW));
    for lost in [Unit::SettingsA, Unit::SettingsB] {
        let kept = card.borrow().sector(lost.first());
        card.borrow_mut().sectors.insert(lost.first(), [0x55; 512]);
        assert_eq!(Session::on(&card).film(), Some(6));
        card.borrow_mut().sectors.insert(lost.first(), kept);
    }
    assert_eq!(session.change(1, START), Some(Ok(())));
    assert_eq!(Session::on(&card).film(), Some(1));
}

#[test]
fn a_cut_while_the_settings_return_leaves_a_card_that_keeps_settings() {
    for cut in 1..=48 {
        let card = prepared();
        let mut session = Session::on(&card);
        session.change(5, START);
        wipe(&card);
        card.borrow_mut().sectors_left = Some(cut);
        let _ = session.formatted();
        card.borrow_mut().sectors_left = None;
        let next = Session::on(&card);
        // The marker, then slot A.
        assert_eq!((next.not_kept(), next.film()), (None, (cut >= 16).then_some(5)), "cut {cut}");
    }
}

#[test]
fn a_formatted_card_that_cannot_be_written_yet_is_asked_for_again() {
    let card = prepared();
    let mut session = Session::on(&card);
    session.change(5, START);
    wipe(&card);
    assert!(!session.store.formatted(NEW, &session.notes, false));
    assert_eq!((session.not_kept(), session.change(6, START)), (Some(NotKept::NoArea), None));
    card.borrow_mut().locked = true;
    assert_eq!((session.formatted(), session.not_kept()), (Err(MediumError::Locked), Some(NotKept::NoArea)));
    card.borrow_mut().locked = false;
    assert_eq!(session.formatted(), Ok(()));
    assert_eq!(Session::on(&card).film(), Some(6));
}

#[test]
fn a_card_without_our_settings_gets_none_by_a_format_and_one_that_was_not_formatted_is_not_written() {
    let card = ordinary(0);
    let mut session = Session::on(&card);
    assert!(!session.store.formatted(NEW, &session.notes, true));
    assert_eq!(session.not_kept(), Some(NotKept::Unclaimed));

    let card = prepared();
    let mut session = Session::on(&card);
    assert_eq!(session.formatted(), Err(MediumError::NotOurs));
    assert!(card.borrow().writes.is_empty());
}
