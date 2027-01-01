use std::cell::RefCell;
use std::collections::BTreeMap;

use crate::{Body, Custom, Desk, EntryName, Event, Keeper, Payload, Reply, Request, Shown, Wake};
use xm1_settings_file::area::{Place, Sector, SlotPage, Unit};
use xm1_settings_file::notes::Tick;
use xm1_settings_file::raw::{Card, Raw, Transfer};
use xm1_settings_file::record::{crc32, BodyIdentity, BuildId, CardNumber, Counter, EntryIndex, Gains, Note, RECORD_BYTES};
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
    fn read(&mut self, Sector(first): Sector, count: usize) -> Transfer {
        for (at, sector) in self.page.chunks_exact_mut(512).take(count).enumerate() {
            sector.copy_from_slice(self.medium.borrow().sectors.get(&(first + at as u32)).unwrap_or(&[0; 512]));
        }
        Transfer::Passed
    }
    fn write(&mut self, Sector(first): Sector) -> Transfer {
        let mut medium = self.medium.borrow_mut();
        medium.writes += 1;
        for (at, sector) in self.page.chunks_exact(512).enumerate() {
            medium.sectors.insert(first + at as u32, sector.try_into().unwrap());
        }
        Transfer::Passed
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
    at_custom: bool,
    /// C's record, and what stock took from it when the dial last came to C.
    custom: Values,
    in_use: Values,
    /// Stock was told that the dial came to C and has not yet taken the record.
    entering: bool,
    request: Option<Request>,
    reply: Option<Reply>,
    bank: Option<Shown>,
    counter: Option<Counter>,
    gains: [u16; 6],
    /// What the camera works with: the ordinary values and C's.
    taken_up: Option<(Vec<Note>, Values)>,
}

/// The first of a payload's 40 bytes; the others are 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Values(u8);

impl Custom for Hands {
    fn at_custom(&self) -> bool { self.at_custom }
    fn custom(&self) -> Payload { core::array::from_fn(|at| if at == 0 { self.custom.0 } else { 0 }) }
    fn put_custom(&mut self, payload: &Payload) { self.custom = Values(payload[0]) }
    fn enter_custom(&mut self) -> bool {
        self.entering = !self.deaf;
        !self.deaf
    }
    fn request(&self) -> Option<Request> { self.request }
    fn reply(&mut self, reply: Reply) { (self.request, self.reply) = (None, Some(reply)) }
    fn show_bank(&mut self, bank: &Shown) { self.bank = Some(*bank) }
}

impl Body for Hands {
    fn now(&self) -> Tick { Tick(self.tick) }
    fn holds(&self) -> Busy { self.holds }
    fn ordinary(&self, id: PropertyId) -> StoredCode { self.ordinary.get(&id).copied().unwrap_or(StoredCode(0)) }
    fn put(&mut self, settings: impl Iterator<Item = Note>) { self.applied.extend(settings) }
    fn take_up(&mut self) { self.taken_up = Some((self.applied.clone(), self.custom)) }
    fn counter(&self) -> Counter { self.counter.unwrap_or(FROM_STOCK) }
    fn put_counter(&mut self, counter: Counter) { self.counter = Some(counter) }
    fn gains(&self) -> Gains { Gains(self.gains) }
    fn put_gains(&mut self, gains: Gains) { self.gains = gains.0 }
    fn new_card_number(&self) -> CardNumber { CardNumber(*b"ordinary") }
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
    keeper: Keeper<{ SETTINGS.len() }>,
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
fn a_card_put_in_after_the_start_is_neither_read_nor_written() {
    for pin_first in [false, true] {
        let card = prepared();
        card.borrow_mut().present = false;
        let mut session = Session::started(&card);
        assert_eq!((session.hands.slept, session.hands.sign), (0, Some(NotKept::Absent)));
        session.commit(FILM, VELVIA);
        session.hands.tick += 1000;
        card.borrow_mut().present = true;
        if pin_first {
            session.desk.card_moved();
        }
        session.mount();
        (0..5).for_each(|_| session.second(true));
        session.desk.card_moved();
        (0..5).for_each(|_| session.second(true));
        assert_eq!((session.hands.applied.len(), card.borrow().writes), (0, 0));
        session.step();
        assert_eq!(session.hands.sign, Some(NotKept::OtherCard));
    }
}

#[test]
fn no_mount_after_the_start_is_read_when_the_request_was_refused_or_served_late() {
    let card = prepared();
    let mut refused = Session::new(&card);
    refused.hands.deaf = true;
    refused.start();
    refused.mount();
    refused.step();
    assert_eq!((refused.hands.applied.len(), refused.hands.sign), (0, Some(NotKept::Unread)));

    card.borrow_mut().present = false;
    let mut late = Session::new(&card);
    late.start();
    assert!(late.media(Event::Asked, true));
    card.borrow_mut().present = true;
    assert!(!late.media(Event::Mounted, true));
    late.step();
    assert_eq!(late.hands.sign, Some(NotKept::Absent));
}

#[test]
fn a_card_mounted_during_the_start_is_read() {
    let card = prepared();
    card.borrow_mut().present = false;
    let mut session = Session::new(&card);
    session.mount();
    card.borrow_mut().present = true;
    session.mount();
    session.start();
    assert_eq!(session.hands.sign, None);
}

#[test]
fn the_start_waits_a_second_for_the_media_task() {
    let card = prepared();
    let mut session = Session::new(&card);
    session.start();
    assert_eq!(session.hands.slept, 100);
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
    session.desk.half_pressed(true);
    (0..5).for_each(|_| session.second(true));
    assert_eq!(session.hands.told, 0);
    session.desk.half_pressed(false);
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
    session.desk.card_moved();
    session.step();
    (0..5).for_each(|_| session.second(true));
    assert_eq!((session.hands.told, card.borrow().writes, session.hands.sign, session.hands.wakes), (0, 0, Some(NotKept::OtherCard), 0));

    let mut early = Session::new(&card);
    early.start();
    early.desk.card_moved();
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

#[test]
fn what_happens_between_the_request_and_the_write_stops_it() {
    let asked = |card| {
        let mut session = Session::started(card);
        session.commit(FILM, VELVIA);
        session.hands.tick += 200;
        session.step();
        assert_eq!(session.hands.told, 1);
        session
    };

    let card = prepared();
    let mut moved = asked(&card);
    moved.desk.card_moved();
    moved.step();
    (0..5).for_each(|_| moved.second(true));
    assert_eq!((card.borrow().writes, moved.hands.sign), (0, Some(NotKept::OtherCard)));

    let mut pressed = asked(&card);
    pressed.desk.half_pressed(true);
    (0..5).for_each(|_| pressed.second(true));
    assert_eq!((card.borrow().writes, pressed.hands.sign), (0, None));
    pressed.desk.half_pressed(false);
    (0..12).for_each(|_| pressed.second(true));
    assert_eq!(card.borrow().writes, 1);

    // The camera becomes busy while the slots are read.
    let card = prepared();
    let session = asked(&card);
    let Session { desk, mut raw, .. } = session;
    let asks = std::cell::Cell::new(0);
    let free = || asks.replace(asks.get() + 1) == 0;
    assert!(unsafe { desk.serve(&mut raw, Event::Asked, || (BODY, BuildId(1)), free) });
    assert_eq!((card.borrow().writes, asks.get()), (0, 2));
}

#[test]
fn another_card_of_this_body_is_not_written() {
    let card = prepared();
    let mut session = Session::started(&card);
    session.commit(FILM, VELVIA);
    (0..2).for_each(|_| session.second(true));
    session.commit(FILM, film_simulation::ASTIA);
    session.hands.tick += 200;
    session.step();
    card.replace(prepared().into_inner());
    session.second(true);
    assert_eq!((card.borrow().writes, session.hands.sign), (0, Some(NotKept::OtherCard)));
}

#[test]
fn any_mix_of_old_and_new_sectors_gives_the_old_or_the_new_value() {
    let card = prepared();
    let mut session = Session::started(&card);
    session.commit(FILM, VELVIA);
    (0..2).for_each(|_| session.second(true));
    let old = card.borrow().sectors.clone();
    session.commit(FILM, film_simulation::ASTIA);
    (0..3).for_each(|_| session.second(true));
    let new = card.borrow().sectors.clone();
    let changed: Vec<u32> = new.keys().copied().filter(|at| old[at] != new[at]).collect();
    for cut in 0..1u32 << changed.len() {
        for foreign in [None].into_iter().chain(changed.iter().copied().map(Some)) {
            let torn = prepared();
            for (bit, at) in changed.iter().enumerate() {
                let content = if foreign == Some(*at) { [0xa5; 512] } else if cut >> bit & 1 != 0 { new[at] } else { old[at] };
                torn.borrow_mut().sectors.insert(*at, content);
            }
            for at in old.keys().filter(|at| !changed.contains(at)) {
                torn.borrow_mut().sectors.insert(*at, old[at]);
            }
            let whole = cut + 1 == 1 << changed.len() && foreign.is_none();
            let expected = if whole { film_simulation::ASTIA } else { VELVIA };
            assert_eq!(film_at_next_start(&torn), Some(expected), "{cut:#x} {foreign:?}");
        }
    }
}

#[test]
fn a_wake_that_cannot_be_sent_or_timed_is_made_up_at_the_next_message() {
    let wake = Wake::new();
    wake.later(|| true);
    wake.later(|| panic!("a timer runs"));
    wake.timer_ended(|| false);
    assert_eq!([wake.take(), wake.take()], [true, false]);
    wake.later(|| false);
    assert!(wake.take());
    let started = std::cell::Cell::new(false);
    wake.later(|| { started.set(true); true });
    assert!(started.get());
}

#[test]
fn many_changes_send_one_message_until_the_next_look() {
    let wake = Wake::new();
    let sent = std::cell::Cell::new(0);
    let send = || { sent.set(sent.get() + 1); true };
    (0..3).for_each(|_| wake.changed(send));
    assert_eq!((sent.get(), wake.take()), (1, true));
    wake.changed(send);
    assert_eq!(sent.get(), 2);
}

/// A body whose sleep lets the media task run every `every` ticks, on the session's desk and card.
struct Closing<'a, 'b> {
    hands: &'b mut Hands,
    desk: &'b Desk,
    raw: &'b mut Raw<Reader<'a>>,
    every: u32,
}

impl Body for Closing<'_, '_> {
    fn now(&self) -> Tick { self.hands.now() }
    fn holds(&self) -> Busy { self.hands.holds() }
    fn ordinary(&self, id: PropertyId) -> StoredCode { self.hands.ordinary(id) }
    fn put(&mut self, settings: impl Iterator<Item = Note>) { self.hands.put(settings) }
    fn take_up(&mut self) { self.hands.take_up() }
    fn counter(&self) -> Counter { self.hands.counter() }
    fn put_counter(&mut self, counter: Counter) { self.hands.put_counter(counter) }
    fn gains(&self) -> Gains { self.hands.gains() }
    fn put_gains(&mut self, gains: Gains) { self.hands.put_gains(gains) }
    fn new_card_number(&self) -> CardNumber { self.hands.new_card_number() }
    fn tell_media(&mut self) -> bool { self.hands.tell_media() }
    fn wake_later(&mut self) { self.hands.wake_later() }
    fn sleep(&mut self) {
        self.hands.sleep();
        if self.hands.slept % self.every == 0 {
            unsafe { self.desk.serve(self.raw, Event::Asked, || (BODY, BuildId(1)), || true) };
        }
    }
    fn show(&mut self, not_kept: Option<NotKept>) { self.hands.show(not_kept) }
}

impl Custom for Closing<'_, '_> {
    fn at_custom(&self) -> bool { self.hands.at_custom() }
    fn custom(&self) -> Payload { self.hands.custom() }
    fn put_custom(&mut self, payload: &Payload) { self.hands.put_custom(payload) }
    fn enter_custom(&mut self) -> bool { self.hands.enter_custom() }
    fn request(&self) -> Option<Request> { self.hands.request() }
    fn reply(&mut self, reply: Reply) { self.hands.reply(reply) }
    fn show_bank(&mut self, bank: &Shown) { self.hands.show_bank(bank) }
}

impl Session<'_> {
    fn switch_off(&mut self, every: u32) {
        self.hands.slept = 0;
        let Session { desk, raw, keeper, hands } = self;
        unsafe { keeper.write_now(desk, &mut Closing { hands, desk, raw, every }) }
        desk.closing(true);
    }
}

#[test]
fn switching_off_writes_what_is_noted_at_once() {
    let card = prepared();
    let mut session = Session::started(&card);
    session.commit(COMPENSATION, StoredCode(3));
    session.commit(FILM, VELVIA);
    session.switch_off(3);
    assert_eq!((card.borrow().writes, session.hands.slept), (1, 3));
    assert_eq!(Session::started(&card).hands.applied.len(), 2);

    let mut unchanged = Session::started(&card);
    unchanged.switch_off(3);
    assert_eq!((card.borrow().writes, unchanged.hands.slept), (1, 0));
}

#[test]
fn a_change_during_a_write_is_written_before_the_camera_is_off() {
    let card = prepared();
    let mut session = Session::started(&card);
    session.commit(FILM, VELVIA);
    session.hands.tick += 200;
    session.step();
    session.commit(white_balance::ID, StoredCode(2));
    session.switch_off(5);
    assert_eq!((card.borrow().writes, session.hands.slept), (2, 10));
    assert_eq!(Session::started(&card).hands.applied.len(), 2);
}

#[test]
fn a_media_task_that_does_not_come_back_holds_the_camera_for_a_second_and_writes_no_more() {
    let card = prepared();
    let mut session = Session::started(&card);
    session.commit(FILM, VELVIA);
    session.switch_off(1000);
    assert_eq!(session.hands.slept, 100);
    session.media(Event::Asked, true);
    session.step();
    assert_eq!(card.borrow().writes, 0);

    session.desk.closing(false);
    (0..12).for_each(|_| session.second(true));
    assert_eq!(card.borrow().writes, 1);
}

#[test]
fn a_camera_in_use_is_switched_off_without_a_write() {
    let card = prepared();
    let mut session = Session::started(&card);
    session.commit(FILM, VELVIA);
    session.hands.holds.pictures_open = true;
    session.switch_off(1);
    assert_eq!((card.borrow().writes, session.hands.slept), (0, 0));
}

fn entry(number: usize) -> EntryIndex { EntryIndex::new(number - 1).unwrap() }

fn name(text: &str) -> EntryName { core::array::from_fn(|at| text.as_bytes().get(at).copied().unwrap_or(0)) }

impl Session<'_> {
    fn turn(&mut self, to_custom: bool) {
        self.hands.at_custom = to_custom;
        if to_custom {
            self.hands.in_use = self.hands.custom;
        }
        if self.keeper.has_news(&self.hands) {
            self.step();
        }
    }

    fn change_at_custom(&mut self, value: u8) { (self.hands.custom, self.hands.in_use) = (Values(value), Values(value)) }

    fn ask(&mut self, request: Request) -> Option<Reply> {
        self.hands.request = Some(request);
        self.step();
        if self.hands.reply.is_none() {
            self.second(true);
        }
        if core::mem::take(&mut self.hands.entering) {
            self.hands.in_use = self.hands.custom;
        }
        self.hands.reply.take()
    }

    fn choices(&self) -> (Option<EntryIndex>, Option<EntryIndex>) { self.hands.bank.map(|bank| (bank.current, bank.default)).unwrap() }
}

/// A camera at C with the values 1 in entry 1, the default, and 2 in entry 2, the one in use, all on the card.
fn with_bank(card: &RefCell<Medium>) {
    let mut session = Session::started(card);
    session.turn(true);
    for number in 1..=2 {
        session.change_at_custom(number);
        assert_eq!(session.ask(Request::Save(entry(number.into()), Some(name("Street")))), Some(Reply::Done));
    }
    assert_eq!(session.ask(Request::MakeDefault(entry(1))), Some(Reply::Done));
    (0..12).for_each(|_| session.second(true));
}

#[test]
fn a_camera_switched_on_at_c_uses_the_entry_it_was_switched_off_with() {
    let card = prepared();
    with_bank(&card);
    let mut session = Session::new(&card);
    session.hands.at_custom = true;
    session.mount();
    session.start();
    assert_eq!(session.hands.custom, Values(2));
    assert_eq!(session.hands.taken_up.as_ref().unwrap().1, Values(2));
    assert_eq!(session.choices(), (Some(entry(2)), Some(entry(1))));
    assert_eq!(session.hands.bank.unwrap().names[..3], [Some(name("Street")), Some(name("Street")), None]);
}

#[test]
fn turning_the_dial_to_c_uses_the_default_entry() {
    let card = prepared();
    with_bank(&card);
    let mut session = Session::started(&card);
    session.turn(true);
    assert_eq!((session.hands.in_use, session.choices().0), (Values(1), Some(entry(1))));
    assert_eq!(session.ask(Request::Use(entry(2))), Some(Reply::Done));
    assert_eq!((session.hands.in_use, session.choices().0), (Values(2), Some(entry(2))));
    session.turn(false);
    session.turn(true);
    assert_eq!((session.hands.in_use, session.choices().0), (Values(1), Some(entry(1))));
}

#[test]
fn a_change_at_c_outlasts_a_turn_of_the_dial_but_not_the_camera_unless_it_is_saved() {
    let card = prepared();
    with_bank(&card);
    let mut session = Session::started(&card);
    session.turn(true);
    session.change_at_custom(9);
    session.turn(false);
    session.turn(true);
    assert_eq!(session.hands.in_use, Values(9));
    (0..12).for_each(|_| session.second(true));

    let mut next = Session::started(&card);
    next.turn(true);
    assert_eq!(next.hands.in_use, Values(1));
    next.change_at_custom(9);
    assert_eq!(next.ask(Request::Save(entry(1), None)), Some(Reply::Done));
    assert_eq!(next.hands.bank.unwrap().names[0], Some(name("Street")));
    next.second(true);
    let mut last = Session::started(&card);
    last.turn(true);
    assert_eq!(last.hands.in_use, Values(9));
}

#[test]
fn a_cleared_entry_is_no_ones_choice_and_leaves_c_as_it_is() {
    let card = prepared();
    with_bank(&card);
    let mut session = Session::started(&card);
    session.turn(true);
    assert_eq!(session.ask(Request::Clear(entry(1))), Some(Reply::Done));
    assert_eq!((session.choices(), session.hands.in_use), ((None, None), Values(1)));
    assert_eq!(session.ask(Request::Use(entry(1))), Some(Reply::EmptyEntry));
    assert_eq!(session.ask(Request::MakeDefault(entry(1))), Some(Reply::EmptyEntry));
    session.second(true);
    let mut next = Session::started(&card);
    next.turn(true);
    assert_eq!((next.choices(), next.hands.in_use), ((None, None), Values(0)));
}

#[test]
fn the_values_in_use_do_not_change_away_from_c_or_while_the_camera_is_in_use() {
    let card = prepared();
    with_bank(&card);
    let mut session = Session::started(&card);
    assert_eq!(session.ask(Request::Use(entry(2))), Some(Reply::NotNow));
    assert_eq!(session.ask(Request::Save(entry(2), None)), Some(Reply::NotNow));
    session.turn(true);
    session.hands.holds.pictures_open = true;
    assert_eq!(session.ask(Request::Use(entry(2))), Some(Reply::NotNow));
    assert_eq!((session.hands.in_use, session.choices().0), (Values(1), Some(entry(1))));
}

#[test]
fn without_a_card_that_keeps_it_nothing_is_saved() {
    let card = prepared();
    with_bank(&card);
    let mut session = Session::started(&card);
    session.turn(true);
    session.desk.card_moved();
    assert_eq!(session.ask(Request::Save(entry(3), None)), Some(Reply::NotKept));
    assert_eq!(session.ask(Request::Use(entry(2))), Some(Reply::Done));
    card.borrow_mut().present = false;
    let mut without = Session::started(&card);
    assert_eq!(without.ask(Request::Clear(entry(1))), Some(Reply::NotKept));
}

#[test]
fn an_entry_stock_cannot_be_told_of_is_not_used() {
    let card = prepared();
    with_bank(&card);
    let mut session = Session::started(&card);
    session.turn(true);
    session.hands.deaf = true;
    assert_eq!(session.ask(Request::Use(entry(2))), Some(Reply::NotNow));
    assert_eq!((session.hands.custom, session.choices().0), (Values(1), Some(entry(1))));
}

#[test]
fn an_entry_that_came_too_late_for_c_is_not_shown_as_in_use() {
    let card = prepared();
    with_bank(&card);
    let mut session = Session::new(&card);
    session.hands.at_custom = true;
    session.start();
    session.media(Event::Asked, true);
    session.step();
    assert_eq!((session.hands.custom, session.choices()), (Values(0), (None, Some(entry(1)))));
    assert_eq!(session.ask(Request::Use(entry(2))), Some(Reply::Done));
    assert_eq!((session.hands.in_use, session.choices().0), (Values(2), Some(entry(2))));
}

#[test]
fn a_request_during_a_write_is_served_after_it() {
    let card = prepared();
    with_bank(&card);
    let mut session = Session::started(&card);
    session.turn(true);
    assert_eq!(session.ask(Request::Clear(entry(2))), Some(Reply::Done));
    session.hands.request = Some(Request::MakeDefault(entry(1)));
    session.step();
    assert_eq!(session.hands.reply, None);
    session.second(true);
    assert_eq!(session.hands.reply, Some(Reply::Done));
}

impl Session<'_> {
    fn shoot(&mut self, count: u16) {
        let last = self.hands.counter();
        self.hands.counter = Some(Counter { file: last.file + count, ..last });
        if self.keeper.has_news(&self.hands) {
            self.step();
        }
    }
}

const FROM_STOCK: Counter = Counter { folder: 101, file: 1087 };

fn started_with(medium: &RefCell<Medium>, stock: Counter) -> Session<'_> {
    let mut session = Session::new(medium);
    session.hands.counter = Some(stock);
    session.mount();
    session.start();
    session
}

#[test]
fn the_number_goes_on_after_the_pictures_were_moved_off_the_card() {
    let card = prepared();
    let mut session = started_with(&card, FROM_STOCK);
    session.shoot(3);
    assert_eq!(card.borrow().writes, 0);
    (0..3).for_each(|_| session.second(true));
    assert_eq!((card.borrow().writes, session.hands.wakes), (1, 0));
    // Stock starts with its old number again, because its chip is not written.
    assert_eq!(started_with(&card, FROM_STOCK).hands.counter(), Counter { folder: 101, file: 1090 });
}

#[test]
fn a_series_is_written_after_it_or_after_twenty_pictures() {
    let card = prepared();
    let mut session = started_with(&card, FROM_STOCK);
    for _ in 0..10 {
        session.shoot(1);
        session.second(true);
    }
    assert_eq!(card.borrow().writes, 0);
    for _ in 0..12 {
        session.shoot(1);
        session.second(true);
    }
    assert_eq!(card.borrow().writes, 1);
}

#[test]
fn a_number_stock_brings_that_is_higher_is_kept() {
    let card = prepared();
    let mut session = started_with(&card, FROM_STOCK);
    session.shoot(1);
    session.switch_off(1);
    let ahead = Counter { folder: 102, file: 2005 };
    assert_eq!(started_with(&card, ahead).hands.counter(), ahead);
}

#[test]
fn an_ordinary_card_keeps_this_sessions_changes_and_the_number_once_the_owner_says_so() {
    let card = prepared();
    card.borrow_mut().sectors.retain(|&at, _| at == 0);
    let mut session = started_with(&card, FROM_STOCK);
    assert_eq!(session.hands.sign, Some(NotKept::Unclaimed));
    session.commit(FILM, VELVIA);
    (0..12).for_each(|_| session.second(true));
    assert_eq!(card.borrow().writes, 0);

    session.hands.holds.pictures_open = true;
    assert_eq!(session.ask(Request::KeepOnCard), Some(Reply::NotNow));
    session.hands.holds.pictures_open = false;
    assert_eq!(session.ask(Request::KeepOnCard), Some(Reply::Done));
    (0..4).for_each(|_| session.second(true));
    assert_eq!((session.hands.sign, session.hands.wakes), (None, 0));

    let lower = Counter { folder: 100, file: 1 };
    let next = started_with(&card, lower);
    assert_eq!((next.hands.applied, next.hands.counter), (vec![Note { id: FILM, code: VELVIA }], Some(FROM_STOCK)));
}

#[test]
fn a_measured_white_balance_is_kept_with_its_gains_and_a_new_measurement_replaces_them() {
    let card = prepared();
    let mut session = Session::started(&card);
    for gains in [[300, 256, 400, 300, 256, 400], [310, 256, 390, 310, 256, 390]] {
        session.commit(white_balance::ID, white_balance::CUSTOM);
        // Stock stores what it measured after the choice.
        session.hands.gains = gains;
        assert!(session.keeper.has_news(&session.hands));
        session.step();
        (0..4).for_each(|_| session.second(true));
        let next = Session::started(&card);
        assert_eq!((next.hands.gains, next.hands.applied), (gains, vec![Note { id: white_balance::ID, code: white_balance::CUSTOM }]));
    }
}

#[test]
fn the_choice_of_a_measured_white_balance_without_a_measurement_is_not_applied() {
    let card = prepared();
    let mut session = Session::started(&card);
    session.commit(FILM, VELVIA);
    session.commit(white_balance::ID, white_balance::CUSTOM);
    (0..4).for_each(|_| session.second(true));
    assert_eq!(Session::started(&card).hands.applied, [Note { id: FILM, code: VELVIA }]);
}

#[test]
fn a_formatted_card_has_the_settings_before_the_next_picture() {
    let card = prepared();
    let mut session = Session::started(&card);
    session.commit(FILM, VELVIA);
    (0..4).for_each(|_| session.second(true));
    card.borrow_mut().sectors.retain(|&at, _| at == 0);
    session.hands.holds.pictures_open = true;
    assert_eq!(session.ask(Request::Formatted), Some(Reply::NotNow));
    session.hands.holds.pictures_open = false;
    assert_eq!((session.ask(Request::Formatted), session.hands.sign), (Some(Reply::Done), None));
    assert_eq!(Session::started(&card).hands.applied, [Note { id: FILM, code: VELVIA }]);
}
