//! The buffers that hold the clip's pictures between the image path and the engine.
use crate::memory::{read, write, Word, RECORD};
use crate::stock;

/// Another picture took no place, or there is no such one.
pub const NONE: u32 = 0xffff;
const NO_NUMBER: u32 = 0xffff_ffff;

#[repr(u32)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum State {
    Free = 0,
    /// Coded, and still needed.
    Kept = 1,
    Waiting = 2,
    AtEngine = 3,
}

#[repr(u32)]
#[derive(Clone, Copy)]
pub enum Field {
    Word0 = 0,
    First = 4,
    Bytes = 8,
    WordC = 0xc,
    Width = 0x10,
    Height = 0x14,
    Limit = 0x18,
    State = 0x1c,
    Held = 0x20,
    /// The image path's name for the buffer.
    Buffer = 0x28,
    Number = 0x2c,
    Turn = 0x34,
}

#[derive(Clone, Copy)]
pub struct Picture(pub u32);
impl Picture {
    fn at(self, field: Field) -> u32 { (RECORD + 0x17090).wrapping_add(self.0.wrapping_mul(56)) + field as u32 }
    pub fn get(self, field: Field) -> u32 { read(self.at(field)) }
    pub fn set(self, field: Field, value: u32) { write(self.at(field), value) }
    pub fn enter(self, state: State) { self.set(Field::State, state as u32) }
    pub fn clear(self) {
        self.enter(State::Free);
        self.set(Field::Held, 0);
        self.set(Field::Number, NO_NUMBER);
    }
    /// Gives the buffer back to the image path.
    pub fn release(self) {
        self.enter(State::Free);
        self.set(Field::Number, NO_NUMBER);
        stock::release_buffer(self.get(Field::Buffer));
    }
    pub fn exists(self) -> bool { self.0 != NONE }
}

pub fn free() -> Picture {
    (0..Word::PictureCount.get()).map(Picture).find(|picture| picture.get(Field::State) == State::Free as u32).unwrap_or(Picture(NONE))
}

/// The oldest one in this state.
pub fn oldest(state: State) -> Picture {
    let mut found = (NO_NUMBER, Picture(NONE));
    for picture in (0..Word::PictureCount.get()).map(Picture) {
        if picture.get(Field::State) == state as u32 && picture.get(Field::Number) <= found.0 { found = (picture.get(Field::Number), picture); }
    }
    found.1
}

pub fn release_waiting() {
    loop {
        let picture = oldest(State::Waiting);
        if !picture.exists() { return; }
        picture.release();
    }
}

/// The two pictures that the engine works with: the one it writes, and the one it looks back to.
#[repr(u32)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Use { Unused = 0, Written = 1, Latest = 2, LookedAt = 3 }

#[derive(Clone, Copy)]
pub struct Reference(pub u32);
impl Reference {
    fn at(self) -> u32 { RECORD + Word::References as u32 + 4 * self.0 }
    pub fn of(what: Use) -> Self {
        Self((0..Word::ReferenceCount.get()).find(|&index| read(Self(index).at()) == what as u32).unwrap_or(NONE))
    }
    pub fn exists(self) -> bool { self.0 != NONE }
    pub fn becomes(self, what: Use) { write(self.at(), what as u32) }
    pub fn address(self) -> u32 {
        match Word::Layout.get() {
            0 => self.0.wrapping_mul(0x3f_c000).wrapping_add(0x46b3_d200),
            1 => self.0.wrapping_mul(0x9_6000).wrapping_add(0x4bd0_4080),
            _ => 0,
        }
    }
}
