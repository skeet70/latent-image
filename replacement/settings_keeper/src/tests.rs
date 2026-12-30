use std::cell::RefCell;
use std::collections::BTreeMap;

use crate::{Body, Desk, Event, Keeper};
use xm1_settings_file::area::{Place, Sector, SlotPage, Unit};
use xm1_settings_file::notes::Tick;
use xm1_settings_file::raw::{Card, Raw};
use xm1_settings_file::record::{crc32, BodyIdentity, BuildId, CardNumber, Note, RECORD_BYTES};
use xm1_settings_file::store::{Busy, NotKept};
use xm1_settings_table::{exposure_compensation, film_simulation, white_balance, PropertyId, StoredCode, SETTINGS};

const NUMBER: CardNumber = CardNumber(*b"01234567");
const BODY: BodyIdentity = BodyIdentity([7; 16]);
const FILM: PropertyId = film_simulation::ID;
const VELVIA: StoredCode = film_simulation::VELVIA;
const COMPENSATION: PropertyId = exposure_compensation::ID;

struct Medium {
    sectors: BTreeMap<u32, [u8; 512]>,
    present: bool,
    writes: usize,
}

struct Reader<'a> {
    medium: &'a RefCell<Medium>,
    page: SlotPage,
}

fn prepared() -> RefCell<Medium> {
    let mut table = [0; 512];
    table[0x1be + 4] = 0x0c;
    table[0x1be + 9] = 8;
    table[0x1be + 14] = 1;
    table[510..].copy_from_slice(&[0x55, 0xaa]);
    let mut sectors = BTreeMap::from([(0, table)]);
    let mut put = |unit: Unit, count: usize, content: &[u8]| {
        let mut page = [0; 4096];
        page[..content.len()].copy_from_slice(content);
        Place { card: NUMBER, unit }.encode_in_place(&mut page);
        for (at, sector) in page.chunks_exact(512).take(count).enumerate() {
            sectors.insert(unit.first().0 + at as u32, sector.try_into().unwrap());
        }
    };
    let mut marker = b"XM1AREA1".to_vec();
    marker.extend(NUMBER.0);
    marker.extend([64u32, 112, 72, 120].iter().flat_map(|first| first.to_le_bytes()));
    put(Unit::Marker, 1, &marker);
    let mut record = [0; RECORD_BYTES];
    record[..16].copy_from_slice(b"XM1SET01\x01\0\x40\0\x40\0\0\0");
    record[24..32].copy_from_slice(&NUMBER.0);
    let crc = crc32(&[&record[..RECORD_BYTES - 4]]);
    record[RECORD_BYTES - 4..].copy_from_slice(&crc.to_le_bytes());
    put(Unit::SettingsA, 8, &record);
    put(Unit::SettingsB, 8, &record);
    RefCell::new(Medium { sectors, present: true, writes: 0 })
}

impl Card for Reader<'_> {
    type Volume = ();
    type AttachMark = ();

    fn volume(&self) -> Option<()> { self.medium.borrow().present.then_some(()) }
    fn locked(&self) -> bool { false }
    fn page(&mut self) -> &mut SlotPage { &mut self.page }
    fn read(&mut self, Sector(first): Sector, count: usize) -> bool {
        for (at, sector) in self.page.chunks_exact_mut(512).take(count).enumerate() {
            sector.copy_from_slice(self.medium.borrow().sectors.get(&(first + at as u32)).unwrap_or(&[0; 512]));
        }
        true
    }
    fn write(&mut self, Sector(first): Sector) -> bool {
        let mut medium = self.medium.borrow_mut();
        medium.writes += 1;
        for (at, sector) in self.page.chunks_exact(512).enumerate() {
            medium.sectors.insert(first + at as u32, sector.try_into().unwrap());
        }
        true
    }
    fn attach_mark(&self) {}
    fn restore(&mut self, (): ()) {}
    fn request_attach(&mut self) {}
}

#[derive(Default)]
struct Hands {
    tick: u32,
    slept: u32,
    ordinary: BTreeMap<PropertyId, StoredCode>,
    applied: Vec<Note>,
    holds: Busy,
    /// The media task takes no requests.
    deaf: bool,
    told: usize,
    wakes: usize,
    sign: Option<NotKept>,
}

impl Body for Hands {
    fn now(&self) -> Tick { Tick(self.tick) }
    fn holds(&self) -> Busy { self.holds }
    fn ordinary(&self, id: PropertyId) -> StoredCode { self.ordinary.get(&id).copied().unwrap_or(StoredCode(0)) }
    fn put(&mut self, settings: impl Iterator<Item = Note>) { self.applied.extend(settings) }
    fn tell_media(&mut self) -> bool {
        self.told += usize::from(!self.deaf);
        !self.deaf
    }
    fn wake_later(&mut self) { self.wakes += 1 }
    fn sleep(&mut self) {
        self.tick += 1;
        self.slept += 1;
    }
    fn show(&mut self, not_kept: Option<NotKept>) { self.sign = not_kept }
}

/// The two tasks of a camera from switching on, over a card.
struct Session<'a> {
    desk: Desk,
    raw: Raw<Reader<'a>>,
    keeper: Keeper<146>,
    hands: Hands,
}

impl<'a> Session<'a> {
    fn new(medium: &'a RefCell<Medium>) -> Self {
        Self {
            desk: Desk::new(),
            raw: Raw::new(Reader { medium, page: [0; 4096] }),
            keeper: Keeper::new(&SETTINGS),
            hands: Hands::default(),
        }
    }

    fn started(medium: &'a RefCell<Medium>) -> Self {
        let mut session = Self::new(medium);
        session.mount();
        session.start();
        session.hands.told = 0;
        session
    }

    fn media(&mut self, event: Event, free: bool) -> bool { unsafe { self.desk.serve(&mut self.raw, event, || (BODY, BuildId(1)), || free) } }
    fn mount(&mut self) { self.media(Event::Mounted, true); }
    fn start(&mut self) { unsafe { self.keeper.start(&self.desk, &mut self.hands) } }
    fn step(&mut self) { unsafe { self.keeper.step(&self.desk, &mut self.hands) } }

    fn commit(&mut self, id: PropertyId, code: StoredCode) {
        let before = self.hands.ordinary(id);
        self.hands.ordinary.insert(id, code);
        self.keeper.set(&self.hands, id, before, false);
        self.step();
    }

    /// A second, with the wake that was asked for and the media task's turn.
    fn second(&mut self, free: bool) {
        self.hands.tick += 100;
        if core::mem::take(&mut self.hands.wakes) > 0 {
            self.step();
        }
        if self.media(Event::Asked, free) {
            self.step();
        }
    }
}

fn film_at_next_start(medium: &RefCell<Medium>) -> Option<StoredCode> {
    Session::started(medium).hands.applied.iter().find(|note| note.id == FILM).map(|note| note.code)
}

#[test]
fn a_change_reaches_the_card_two_seconds_later_and_the_next_start_applies_it() {
    let card = prepared();
    let mut session = Session::started(&card);
    assert_eq!((session.hands.sign, session.hands.slept, session.hands.applied.len()), (None, 0, 0));
    session.commit(FILM, VELVIA);
    session.second(true);
    assert_eq!(card.borrow().writes, 0);
    session.second(true);
    assert_eq!((card.borrow().writes, session.hands.sign), (1, None));
    session.second(true);
    assert_eq!((card.borrow().writes, session.hands.wakes), (1, 0));
    let next = Session::started(&card);
    assert_eq!(next.hands.applied, [Note { id: FILM, code: VELVIA }]);
    assert_eq!((next.hands.told, next.hands.wakes), (0, 0));
}

#[test]
fn a_dialled_value_waits_ten_seconds() {
    let card = prepared();
    let mut session = Session::started(&card);
    session.commit(COMPENSATION, StoredCode(3));
    for _ in 0..9 {
        session.second(true);
    }
    assert_eq!(card.borrow().writes, 0);
    session.second(true);
    assert_eq!(card.borrow().writes, 1);
}

#[test]
fn a_change_during_the_write_is_written_after_it() {
    let card = prepared();
    let mut session = Session::started(&card);
    session.commit(FILM, VELVIA);
    session.hands.tick += 200;
    session.step();
    assert_eq!(session.hands.told, 1);
    session.commit(white_balance::ID, StoredCode(2));
    for _ in 0..3 {
        session.second(true);
    }
    assert_eq!((card.borrow().writes, session.hands.wakes), (2, 0));
    assert_eq!(Session::started(&card).hands.applied.len(), 2);
}

#[test]
fn the_start_waits_only_for_a_card_that_is_on_its_way() {
    let card = prepared();
    card.borrow_mut().present = false;
    let mut without = Session::started(&card);
    assert_eq!((without.hands.slept, without.hands.sign), (0, Some(NotKept::Unread)));

    card.borrow_mut().present = true;
    without.mount();
    without.step();
    assert_eq!((without.hands.applied.len(), without.hands.sign), (0, Some(NotKept::TooLate)));

    let mut slow = Session::new(&card);
    slow.start();
    assert_eq!(slow.hands.slept, 100);
}

#[test]
fn a_late_record_is_not_applied_but_takes_this_sessions_changes() {
    let card = prepared();
    let mut first = Session::started(&card);
    first.commit(FILM, VELVIA);
    (0..2).for_each(|_| first.second(true));

    let mut late = Session::new(&card);
    late.start();
    late.mount();
    late.step();
    assert!(late.hands.applied.is_empty());
    late.commit(white_balance::ID, StoredCode(2));
    (0..2).for_each(|_| late.second(true));
    assert_eq!(late.hands.sign, Some(NotKept::TooLate));
    assert_eq!(Session::started(&card).hands.applied, [Note { id: white_balance::ID, code: StoredCode(2) }, Note { id: FILM, code: VELVIA }]);
}

#[test]
fn a_hold_a_refusal_and_a_deaf_media_task_only_delay_the_write() {
    let card = prepared();
    let mut session = Session::started(&card);
    session.commit(FILM, VELVIA);
    session.keeper.half_pressed(true);
    (0..5).for_each(|_| session.second(true));
    assert_eq!(session.hands.told, 0);
    session.keeper.half_pressed(false);
    session.hands.holds.pictures_open = true;
    (0..5).for_each(|_| session.second(true));
    assert_eq!(session.hands.told, 0);
    session.hands.holds.pictures_open = false;
    session.hands.deaf = true;
    (0..5).for_each(|_| session.second(true));
    session.hands.deaf = false;
    (0..20).for_each(|_| session.second(false));
    assert_eq!((card.borrow().writes, session.hands.sign), (0, None));
    assert!(session.hands.told > 1);
    (0..11).for_each(|_| session.second(true));
    assert_eq!((card.borrow().writes, session.hands.wakes), (1, 0));
    assert_eq!(film_at_next_start(&card), Some(VELVIA));
}

#[test]
fn a_request_that_is_never_answered_gives_the_sign() {
    let card = prepared();
    let mut session = Session::started(&card);
    session.commit(FILM, VELVIA);
    for _ in 0..70 {
        session.hands.tick += 100;
        session.step();
    }
    assert_eq!((session.hands.told, session.hands.sign), (1, Some(NotKept::Overdue)));
}

#[test]
fn a_request_nobody_made_does_not_touch_the_card() {
    let card = prepared();
    let mut session = Session::started(&card);
    session.commit(FILM, VELVIA);
    assert!(!session.media(Event::Asked, true));
    session.mount();
    (0..2).for_each(|_| session.second(true));
    assert!(!session.media(Event::Asked, true));
    assert_eq!((card.borrow().writes, session.hands.sign), (1, None));
}

#[test]
fn after_the_card_moved_nothing_is_asked_for_any_more() {
    let card = prepared();
    let mut session = Session::started(&card);
    session.commit(FILM, VELVIA);
    session.keeper.card_moved();
    session.step();
    (0..5).for_each(|_| session.second(true));
    assert_eq!((session.hands.told, card.borrow().writes, session.hands.sign, session.hands.wakes), (0, 0, Some(NotKept::OtherCard), 0));

    let mut early = Session::new(&card);
    early.start();
    early.keeper.card_moved();
    early.mount();
    early.step();
    assert_eq!((early.hands.applied.len(), early.hands.sign), (0, Some(NotKept::OtherCard)));
}

#[test]
fn at_custom_only_what_reached_the_ordinary_record_is_kept() {
    let card = prepared();
    let mut session = Session::started(&card);
    session.keeper.set(&session.hands, FILM, StoredCode(0), true);
    session.hands.ordinary.insert(PropertyId(0x36), StoredCode(2));
    session.keeper.set(&session.hands, PropertyId(0x36), StoredCode(0), true);
    session.step();
    (0..2).for_each(|_| session.second(true));
    assert_eq!(Session::started(&card).hands.applied, [Note { id: PropertyId(0x36), code: StoredCode(2) }]);
}

#[test]
fn a_restore_takes_a_kept_value_back() {
    let card = prepared();
    let mut session = Session::started(&card);
    session.commit(FILM, VELVIA);
    (0..2).for_each(|_| session.second(true));
    session.hands.ordinary.insert(FILM, film_simulation::PROVIA);
    session.keeper.restored(&session.hands);
    session.step();
    (0..2).for_each(|_| session.second(true));
    assert_eq!(film_at_next_start(&card), Some(film_simulation::PROVIA));
}
