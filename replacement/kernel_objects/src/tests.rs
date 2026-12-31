use crate::{area::{Area, Arena}, cyclic::{Callbacks, Slot, SLOTS}, Status};
use std::cell::Cell;

const ALIAS: u32 = 0x4000_0000;

#[test]
fn an_area_is_cut_once_and_held() {
    let (next, area, other) = (Cell::new(0x4000_1000), Area::empty(), Area::empty());
    let arena = || Arena { next: &next, end: 0x4000_1100 };
    assert_eq!(area.take(arena(), 0x42, 0), Ok(0x4000_1000));
    assert_eq!(other.take(arena(), 8, ALIAS), Ok(0x1040));
    assert_eq!(area.take(arena(), 0x42, 0), Err(Status::IN_USE));
    assert_eq!(area.take(arena(), 0x40, 0), Err(Status::NO_MEMORY));
}

#[test]
fn an_arena_ends_at_its_last_byte() {
    let next = Cell::new(0x1000);
    let arena = || Arena { next: &next, end: 0x1010 };
    assert_eq!(Area::empty().take(arena(), 0x11, 0), Err(Status::NO_MEMORY));
    assert_eq!(Area::empty().take(arena(), 0x10, 0), Ok(0x1000));
    assert_eq!(Area::empty().take(arena(), 4, 0), Err(Status::NO_MEMORY));
}

#[test]
fn callbacks_fill_from_the_last_slot_until_none_is_free() {
    let table = Callbacks::empty(30_001);
    for expected in (1..=SLOTS as u32).rev() {
        let slot = table.free().unwrap();
        assert_eq!(slot, Slot(expected));
        let token = table.claim(slot, 0x100 + expected, 10).unwrap();
        assert_eq!(table.find(token), Some(slot));
    }
    assert_eq!(table.free(), None);
    table.release(Slot(7));
    assert_eq!(table.free(), Some(Slot(7)));
}

#[test]
fn a_token_wraps_and_passes_held_ones() {
    let table = Callbacks::empty(39_999);
    assert_eq!(table.claim(Slot(64), 1, 1), Some(39_999));
    assert_eq!(table.claim(Slot(63), 1, 1), Some(30_001));
    let table = Callbacks::empty(39_998);
    assert_eq!(table.claim(Slot(64), 1, 1), Some(39_998));
    table.release(Slot(64));
    assert_eq!(table.find(39_998), None);
}
