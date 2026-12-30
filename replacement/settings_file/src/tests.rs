use std::cell::RefCell;
use std::collections::BTreeMap;

use crate::card_a::{Cluster, PreparedFile, Sector, SectorPage};
use crate::notes::{Notes, Tick, Urgency};
use crate::raw::{Card, Raw};
use crate::record::*;
use crate::store::{Busy, MediumError, NotKept, Store};

const BODY: BodyIdentity = BodyIdentity([7; 16]);
const PLACE: PlaceToken = PlaceToken([3; 8]);
const START: Tick = Tick(u32::MAX - 100);
const FILM: PropertyId = PropertyId(0xfe);
const SIZE: PropertyId = PropertyId(0xf6);
const FREE: Busy = Busy { pictures_open: false, armed: false, half_pressed: false };

/// Allows codes below 100 for numbers below 0x200; knows no others.
struct Table;

impl SettingsTable for Table {
    fn judge(&self, note: Note) -> Verdict {
        match (note.id.0, note.code.0) {
            (0x200.., _) => Verdict::Unknown,
            (_, 0..100) => Verdict::Allowed,
            _ => Verdict::Forbidden,
        }
    }
}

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

fn reseal(page: &mut Page) {
    let crc = crc32(&page[..SLOT_BYTES - 4]);
    page[SLOT_BYTES - 4..].copy_from_slice(&crc.to_le_bytes());
}

/// What `//recovery:prepare-sd-boot-card` puts into both slots.
fn empty(place: &PlaceToken) -> Page {
    let mut page = [0; SLOT_BYTES];
    page[..16].copy_from_slice(b"XM1SET01\x01\0\x40\0\x40\0\0\0");
    page[24..32].copy_from_slice(&place.0);
    reseal(&mut page);
    page
}

/// A card's two slots, a camera's store on it and the session's notes.
struct Camera {
    slots: [Page; 2],
    store: Store,
    notes: Notes<8>,
}

impl Camera {
    fn on(slots: [Page; 2]) -> Self {
        let mut store = Store::new(BODY, PLACE, BuildId(1));
        let [a, b] = store.candidates();
        *a = slots[0];
        *b = slots[1];
        let _ = store.read();
        Self { slots, store, notes: Notes::new() }
    }

    fn with_empty_card() -> Self {
        Self::on([empty(&PLACE); 2])
    }

    fn write(&mut self, now: Tick, busy: Busy, power_off: bool, stored: impl FnOnce(&Page, &mut Page) -> bool) -> bool {
        let Some(replace) = self.store.begin(&self.notes, &Table, busy, now, power_off) else { return false };
        let good = stored(replace.page, &mut self.slots[replace.side as usize]);
        self.store.finished(&mut self.notes, if good { Ok(()) } else { Err(MediumError::Failed) }, now);
        true
    }

    fn tick(&mut self, now: Tick) -> bool {
        self.write(now, FREE, false, |page, slot| {
            *slot = *page;
            true
        })
    }

    fn off_and_on(&self) -> Self {
        Self::on(self.slots)
    }

    fn settings(&self) -> Vec<(u16, u16)> {
        self.store.slot().map(|slot| slot.settings(&Table).map(|note| (note.id.0, note.code.0)).collect()).unwrap_or_default()
    }
}

#[test]
fn a_confirmed_setting_survives_power_off_two_seconds_later() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(note(FILM, 5), Urgency::Settled, START).unwrap();
    assert!(!camera.tick(later(199)));
    assert!(camera.tick(later(200)));
    assert!(!camera.tick(later(5000)));
    assert_eq!(camera.off_and_on().settings(), [(FILM.0, 5)]);
}

#[test]
fn each_change_moves_the_write_and_a_dial_waits_ten_seconds() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(note(FILM, 5), Urgency::Settled, START).unwrap();
    camera.notes.setting(note(FILM, 6), Urgency::Settled, later(150)).unwrap();
    assert!(!camera.tick(later(349)));
    assert!(camera.tick(later(350)));
    camera.notes.setting(note(SIZE, 1), Urgency::Deferred, later(400)).unwrap();
    assert!(!camera.tick(later(1399)));
    assert!(camera.tick(later(1400)));
    assert_eq!(camera.off_and_on().settings(), [(SIZE.0, 1), (FILM.0, 6)]);
}

#[test]
fn power_off_writes_what_is_noted_and_nothing_else() {
    let mut camera = Camera::with_empty_card();
    assert!(!camera.write(START, FREE, true, |_, _| true));
    camera.notes.setting(note(FILM, 5), Urgency::Deferred, START).unwrap();
    assert!(camera.write(START, FREE, true, |_, _| true));
}

#[test]
fn nothing_is_written_while_pictures_an_armed_word_or_a_half_press_hold() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(note(FILM, 5), Urgency::Now, START).unwrap();
    for busy in [Busy { pictures_open: true, ..FREE }, Busy { armed: true, ..FREE }, Busy { half_pressed: true, ..FREE }] {
        assert!(!camera.write(START, busy, true, |_, _| true));
    }
    assert!(camera.tick(START));
}

#[test]
fn a_cut_after_any_sector_keeps_the_previous_settings() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(note(FILM, 5), Urgency::Now, START).unwrap();
    camera.tick(START);
    for sectors in 0..8 {
        let mut cut = Camera { slots: camera.slots, ..camera.off_and_on() };
        cut.notes.setting(note(FILM, 6), Urgency::Now, START).unwrap();
        cut.write(START, FREE, false, |page, slot| {
            slot[..sectors * 512].copy_from_slice(&page[..sectors * 512]);
            true
        });
        let mut next = cut.off_and_on();
        assert_eq!(next.settings(), [(FILM.0, 5)], "after {sectors} sectors");
        next.notes.setting(note(FILM, 7), Urgency::Now, START).unwrap();
        assert!(next.tick(START));
        assert_eq!(next.off_and_on().settings(), [(FILM.0, 7)], "after {sectors} sectors");
    }
}

#[test]
fn a_failed_write_is_tried_once_more_and_then_not_again() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(note(FILM, 5), Urgency::Now, START).unwrap();
    assert!(camera.write(START, FREE, false, |_, _| false));
    assert_eq!(camera.store.not_kept(), None);
    assert!(!camera.tick(later(999)));
    assert!(camera.write(later(1000), FREE, false, |_, _| false));
    assert_eq!(camera.store.not_kept(), Some(NotKept::Failing));
    camera.notes.setting(note(FILM, 6), Urgency::Now, later(2000)).unwrap();
    assert!(!camera.tick(later(9000)));
}

#[test]
fn a_change_during_the_write_is_written_afterwards() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(note(FILM, 5), Urgency::Now, START).unwrap();
    let replace = camera.store.begin(&camera.notes, &Table, FREE, START, false).unwrap();
    camera.slots[replace.side as usize] = *replace.page;
    camera.notes.setting(note(FILM, 6), Urgency::Settled, START).unwrap();
    camera.store.finished(&mut camera.notes, Ok(()), START);
    assert_eq!(camera.off_and_on().settings(), [(FILM.0, 5)]);
    assert!(camera.tick(later(200)));
    assert_eq!(camera.off_and_on().settings(), [(FILM.0, 6)]);
}

#[test]
fn a_cancel_takes_back_a_value_that_was_already_written() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(note(FILM, 5), Urgency::Now, START).unwrap();
    camera.tick(START);
    camera.notes.bank_restored(|_| StoredCode(2), later(50));
    assert!(camera.tick(later(250)));
    assert_eq!(camera.off_and_on().settings(), [(FILM.0, 2)]);
    camera.notes.bank_restored(|_| StoredCode(2), later(300));
    assert!(!camera.tick(later(9000)));
}

#[test]
fn a_newer_builds_entries_are_not_applied_but_survive_a_write() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(note(FILM, 5), Urgency::Now, START).unwrap();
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
    assert_eq!(older.store.not_kept(), None);
    assert_eq!(older.settings(), []);
    older.notes.setting(note(SIZE, 1), Urgency::Now, START).unwrap();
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
    camera.notes.setting(note(FILM, 5), Urgency::Now, START).unwrap();
    camera.notes.save_entry(index(2), entry(9), START);
    camera.tick(START);
    camera.notes.drop_settings(START);
    camera.notes.setting(note(SIZE, 1), Urgency::Now, START).unwrap();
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
fn the_counter_never_goes_back_and_is_written_after_twenty_pictures() {
    let mut camera = Camera::with_empty_card();
    for file in 1..=19 {
        camera.notes.picture_taken(Counter { folder: 101, file }, START);
    }
    assert!(!camera.tick(later(5000)));
    camera.notes.picture_taken(Counter { folder: 101, file: 20 }, later(5000));
    assert!(camera.tick(later(6000)));
    camera.notes.picture_taken(Counter { folder: 100, file: 999 }, later(6000));
    assert!(camera.write(later(6000), FREE, true, |_, _| true));
    assert_eq!(camera.store.slot().unwrap().counter(), Some(Counter { folder: 101, file: 20 }));
}

#[test]
fn a_slot_that_is_not_ours_to_write_closes_the_file() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(note(FILM, 5), Urgency::Now, START).unwrap();
    camera.tick(START);
    let cases: [(NotKept, fn(&mut Page)); 6] = [
        (NotKept::NewerFormat, |slot| slot[8] = 2),
        (NotKept::OtherBody, |slot| slot[32] ^= 1),
        (NotKept::Moved, |slot| slot[24] ^= 1),
        (NotKept::NoFile, |slot| slot.fill(0)),
        (NotKept::Broken, |slot| slot[48] = 1),
        (NotKept::Broken, |slot| slot[SLOT_BYTES - 5] = 1),
    ];
    for (reason, change) in cases {
        for side in 0..2 {
            let mut slots = camera.slots;
            change(&mut slots[side]);
            reseal(&mut slots[side]);
            let mut other = Camera::on(slots);
            assert_eq!(other.store.not_kept(), Some(reason), "slot {side}");
            other.notes.setting(note(FILM, 6), Urgency::Now, START).unwrap();
            assert!(!other.tick(START));
        }
    }
}

#[test]
fn a_doubled_number_makes_the_slot_unusable() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(note(SIZE, 1), Urgency::Now, START).unwrap();
    camera.notes.setting(note(FILM, 5), Urgency::Now, START).unwrap();
    camera.tick(START);
    camera.slots[1][74] = SIZE.0 as u8;
    reseal(&mut camera.slots[1]);
    assert_eq!(camera.off_and_on().store.not_kept(), Some(NotKept::Broken));
}

#[test]
fn a_value_outside_the_table_stops_the_write() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(note(FILM, 100), Urgency::Now, START).unwrap();
    let before = camera.slots;
    assert!(!camera.tick(START));
    assert_eq!(camera.store.not_kept(), Some(NotKept::ForbiddenValue));
    assert!(camera.slots == before);
}

#[test]
fn the_last_generation_is_not_written_over() {
    let mut camera = Camera::with_empty_card();
    camera.notes.setting(note(FILM, 5), Urgency::Now, START).unwrap();
    camera.tick(START);
    camera.slots[1][16..20].copy_from_slice(&u32::MAX.to_le_bytes());
    reseal(&mut camera.slots[1]);
    let mut last = camera.off_and_on();
    last.notes.setting(note(FILM, 6), Urgency::Now, START).unwrap();
    assert!(!last.tick(START));
    assert_eq!(last.store.not_kept(), Some(NotKept::Exhausted));
    assert_eq!(last.off_and_on().settings(), [(FILM.0, 5)]);
}

const FILE: PreparedFile = PreparedFile {
    name: *b"XM1SET  BIN",
    directory: Sector(40),
    entry: 3,
    first: Cluster(0x1_007f),
    bytes: 65_536,
    fat: Sector(32),
    slots: [Sector(9000), Sector(9064)],
};

/// `SdBootCardTests.hs` pins the same CRC for the card tool.
#[test]
fn the_card_tools_empty_slot_is_usable() {
    let page = empty(&FILE.place());
    assert_eq!(page[SLOT_BYTES - 4..], 0x3937c8fau32.to_le_bytes());
    assert_eq!(Slot::parse(&page, &BODY, &FILE.place()).map(|slot| slot.generation()), Ok(Generation(0)));
}

/// Card A in the reader: its sectors, the media task's view of it and what was done to it.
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
    unreadable: Option<Sector>,
    refuses_writes: bool,
    loses_writes: bool,
}

impl FakeCard {
    /// As the card tool leaves it.
    fn prepared() -> Self {
        let mut directory = [0; 512];
        directory[96..107].copy_from_slice(&FILE.name);
        directory[107] = 0x20;
        directory[116..118].copy_from_slice(&1u16.to_le_bytes());
        directory[122..124].copy_from_slice(&0x7fu16.to_le_bytes());
        directory[124..128].copy_from_slice(&FILE.bytes.to_le_bytes());
        let mut links = [[0; 512]; 2];
        links[0][508..512].copy_from_slice(&0x1_0080u32.to_le_bytes());
        links[1][0..4].copy_from_slice(&0x0fff_ffffu32.to_le_bytes());
        let mut card = Self {
            sectors: BTreeMap::from([(FILE.directory, directory), (LINKS[0], links[0]), (LINKS[1], links[1])]),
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
        };
        for slot in FILE.slots {
            card.put(slot, &empty(&FILE.place()));
        }
        card
    }

    fn put(&mut self, first: Sector, bytes: &[u8]) {
        for (at, sector) in bytes.chunks_exact(512).enumerate() {
            self.sectors.insert(Sector(first.0 + at as u32), sector.try_into().unwrap());
        }
    }

    fn transferred(&mut self) {
        self.attached = false;
        self.present &= self.pulled_at != Some(self.transfers);
        self.transfers += 1;
    }
}

const LINKS: [Sector; 2] = [Sector(32 + 0x200), Sector(32 + 0x201)];

/// The test keeps the card in its hands while the medium has it.
struct Reader<'a> {
    card: &'a RefCell<FakeCard>,
    page: Page,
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

    fn page(&mut self) -> &mut Page {
        &mut self.page
    }

    fn read(&mut self, first: Sector, count: u32) -> bool {
        let mut card = self.card.borrow_mut();
        card.transferred();
        for at in 0..count {
            let sector = card.sectors.get(&Sector(first.0 + at)).copied().unwrap_or([0; 512]);
            self.page[at as usize * 512..][..512].copy_from_slice(&sector);
        }
        card.unreadable != Some(first)
    }

    fn write(&mut self, first: Sector) -> bool {
        let mut card = self.card.borrow_mut();
        card.transferred();
        card.writes.push(first);
        if !card.refuses_writes && !card.loses_writes {
            card.put(first, &self.page);
        }
        !card.refuses_writes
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
        let mut raw = Raw::new(Reader { card, page: [0; SLOT_BYTES] }, FILE);
        let mut store = Store::new(BODY, FILE.place(), BuildId(1));
        if raw.read_candidates(store.candidates()).is_ok() {
            let _ = store.read();
        }
        Self { raw, store, notes: Notes::new() }
    }

    fn change(&mut self, code: u16, now: Tick) -> Option<Result<(), MediumError>> {
        self.notes.setting(note(FILM, code), Urgency::Now, now).unwrap();
        self.tick(now)
    }

    fn tick(&mut self, now: Tick) -> Option<Result<(), MediumError>> {
        let result = self.raw.replace(&self.store.begin(&self.notes, &Table, FREE, now, false)?);
        self.store.finished(&mut self.notes, result, now);
        Some(result)
    }

    fn film(&self) -> Option<u16> {
        self.store.slot()?.settings(&Table).find(|note| note.id == FILM).map(|note| note.code.0)
    }

    fn card_back(&mut self) {
        self.raw.card_may_have_changed();
        self.store.card_changed();
        let answer = self.store.held().map(|held| self.raw.confirm(&held));
        if let Some(answer) = answer {
            self.store.confirmed(answer);
        }
    }
}

/// Every path ends with the volume attached or with an attach asked for.
fn ended(card: &RefCell<FakeCard>) -> bool {
    let card = card.borrow();
    card.attached || card.attaches > 0
}

#[test]
fn settings_go_to_the_prepared_sectors_in_turn_and_nowhere_else() {
    let card = RefCell::new(FakeCard::prepared());
    let before = card.borrow().sectors.clone();
    let mut session = Session::on(&card);
    for code in 1..=3 {
        assert_eq!(session.change(code, START), Some(Ok(())));
        assert_eq!(Session::on(&card).film(), Some(code));
    }
    let after = card.borrow();
    assert_eq!(after.writes, [FILE.slots[1], FILE.slots[0], FILE.slots[1]]);
    assert!(after.attached && after.attaches == 0);
    let ours = |sector: &Sector| FILE.slots.iter().any(|slot| (slot.0..slot.0 + 8).contains(&sector.0));
    assert!(after.sectors.iter().all(|(sector, bytes)| ours(sector) || before.get(sector) == Some(bytes)));
}

#[test]
fn a_deleted_moved_shortened_or_freed_file_is_not_written() {
    let changes: [(Sector, fn(&mut SectorPage)); 9] = [
        (FILE.directory, |entry| entry[96] = 0xe5),
        (FILE.directory, |entry| entry.fill(0)),
        (FILE.directory, |entry| entry[122] = 0x80),
        (FILE.directory, |entry| entry[116] = 0),
        (FILE.directory, |entry| entry[126] = 0),
        (FILE.directory, |entry| entry[107] = 0x10),
        (LINKS[0], |links| links.fill(0)),
        (LINKS[0], |links| links[508] = 0x90),
        (LINKS[1], |links| links[..4].copy_from_slice(&0x1_0081u32.to_le_bytes())),
    ];
    for (at, (sector, change)) in changes.into_iter().enumerate() {
        let card = RefCell::new(FakeCard::prepared());
        let mut session = Session::on(&card);
        change(card.borrow_mut().sectors.get_mut(&sector).unwrap());
        assert_eq!(session.change(5, START), Some(Err(MediumError::NotOurs)), "change {at}");
        assert_eq!(session.store.not_kept(), Some(NotKept::OtherCard), "change {at}");
        assert!(card.borrow().writes.is_empty() && ended(&card), "change {at}");
    }
}

#[test]
fn a_file_deleted_over_usb_is_noticed_though_it_was_fine_before() {
    let card = RefCell::new(FakeCard::prepared());
    let mut session = Session::on(&card);
    assert_eq!(session.change(5, START), Some(Ok(())));
    card.borrow_mut().sectors.get_mut(&FILE.directory).unwrap()[96] = 0xe5;
    session.card_back();
    assert_eq!(session.store.not_kept(), Some(NotKept::OtherCard));
    assert_eq!(session.change(6, START), Some(Err(MediumError::NotOurs)));
    assert_eq!(card.borrow().writes.len(), 1);
}

#[test]
fn a_format_bars_writes_until_the_next_start() {
    let card = RefCell::new(FakeCard::prepared());
    let mut session = Session::on(&card);
    session.raw.format_requested();
    session.card_back();
    assert_eq!(session.change(5, START), Some(Err(MediumError::NotOurs)));
    assert_eq!(Session::on(&card).change(5, START), Some(Ok(())));
}

#[test]
fn another_card_with_the_same_places_is_not_written_and_the_first_one_goes_on() {
    let card = RefCell::new(FakeCard::prepared());
    let mut session = Session::on(&card);
    assert_eq!(session.change(5, START), Some(Ok(())));
    let first = card.replace(FakeCard::prepared());
    session.card_back();
    let read = card.borrow().transfers;
    assert_eq!(session.change(6, START), Some(Err(MediumError::NotOurs)));
    assert!(card.borrow().writes.is_empty() && card.borrow().transfers == read);
    card.replace(first);
    session.card_back();
    assert_eq!(session.store.not_kept(), None);
    assert_eq!(session.tick(later(1000)), Some(Ok(())));
    assert_eq!(Session::on(&card).film(), Some(6));
}

#[test]
fn a_locked_card_is_read_and_not_written_until_it_is_unlocked() {
    let card = RefCell::new(FakeCard::prepared());
    assert_eq!(Session::on(&card).change(5, START), Some(Ok(())));
    card.borrow_mut().locked = true;
    let mut session = Session::on(&card);
    assert_eq!(session.film(), Some(5));
    assert_eq!(session.change(6, START), Some(Err(MediumError::Locked)));
    assert_eq!(session.store.not_kept(), Some(NotKept::Locked));
    card.borrow_mut().locked = false;
    assert_eq!(session.tick(later(999)), None);
    assert_eq!(session.tick(later(1000)), Some(Ok(())));
    assert_eq!(session.store.not_kept(), None);
}

#[test]
fn a_card_pulled_during_any_transfer_is_never_written_afterwards() {
    for pulled_at in 0..8 {
        let card = RefCell::new(FakeCard::prepared());
        let mut session = Session::on(&card);
        let start = card.borrow().transfers;
        card.borrow_mut().pulled_at = Some(start + pulled_at);
        let result = session.change(5, START);
        let seen = card.borrow();
        if seen.present {
            assert_eq!(result, Some(Ok(())), "transfer {pulled_at}");
            continue;
        }
        assert_eq!(result, Some(Err(MediumError::Absent)), "transfer {pulled_at}");
        assert_eq!(seen.transfers, start + pulled_at + 1);
        assert_eq!(seen.attaches, 1);
    }
}

#[test]
fn a_write_the_card_refuses_or_loses_is_a_failure_and_asks_for_the_attach() {
    let faults: [fn(&mut FakeCard); 2] = [|card| card.refuses_writes = true, |card| card.loses_writes = true];
    for fault in faults {
        let card = RefCell::new(FakeCard::prepared());
        let mut session = Session::on(&card);
        fault(&mut card.borrow_mut());
        assert_eq!(session.change(5, START), Some(Err(MediumError::Failed)));
        assert_eq!(card.borrow().attaches, 1);
        assert_eq!(session.tick(START), None);
        assert_eq!(session.tick(later(1000)), Some(Err(MediumError::Failed)));
        assert_eq!(session.store.not_kept(), Some(NotKept::Failing));
        assert_eq!(session.change(6, later(9000)), None);
        session.card_back();
        assert!(session.tick(later(9000)).is_some());
    }
}

#[test]
fn a_slot_cut_in_its_write_is_replaced_and_a_foreign_one_is_not() {
    let card = RefCell::new(FakeCard::prepared());
    assert_eq!(Session::on(&card).change(5, START), Some(Ok(())));
    let whole = card.borrow().sectors[&FILE.slots[0]];
    card.borrow_mut().sectors.insert(Sector(FILE.slots[0].0 + 7), [0x55; 512]);
    assert_eq!(Session::on(&card).change(6, START), Some(Ok(())));
    assert_eq!(Session::on(&card).film(), Some(6));

    let card = RefCell::new(FakeCard::prepared());
    assert_eq!(Session::on(&card).change(5, START), Some(Ok(())));
    let mut foreign = whole;
    foreign[24] ^= 1;
    card.borrow_mut().sectors.insert(FILE.slots[0], foreign);
    let mut session = Session::on(&card);
    assert_eq!(session.film(), Some(5));
    assert_eq!(session.change(6, START), Some(Err(MediumError::NotOurs)));
}

#[test]
fn one_unreadable_slot_leaves_the_other_ones_settings() {
    let card = RefCell::new(FakeCard::prepared());
    assert_eq!(Session::on(&card).change(5, START), Some(Ok(())));
    card.borrow_mut().unreadable = Some(FILE.slots[0]);
    assert_eq!(Session::on(&card).film(), Some(5));
    assert!(ended(&card));
    card.borrow_mut().present = false;
    assert_eq!(Session::on(&card).store.not_kept(), Some(NotKept::Unread));
}
