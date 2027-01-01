//! The pictures under way: which belong to one series, how each is taken and how far it is.
//!
//! Stock reports a picture that is not there and returns -1. Here it is `None`, and -1 only at stock's entries.

use super::picture_order_stock::{FILES_BEGUN, FILES_ENDED, holds_condition, picture_record, reached_event, PICTURES};
use super::shared::{Address32, ByteOffset};

unsafe extern "C" {
    fn xm1_pictures_move_on(picture: u32, step: Step);
    fn xm1_pictures_end_wait(picture: u32, reason: u32);
    fn xm1_develop_loadtest_current() -> u32;
    fn xm1_develop_loadtest_setting() -> u32;
    fn xm1_buffers_configuration_byte(key: u32) -> u32;
}

/// Pairs of a picture and its kind, the oldest first. -1 ends them.
const PLACES: Address32 = Address32(0x0157_be10);
const PLACE_BYTES: u32 = 8;
const STATES: Address32 = Address32(0x0157_dd3c);
const STATE_BYTES: u32 = 0x326c;
const NOBODY: u32 = u32::MAX;
/// The kind of a picture with a frame of its own.
pub(super) const TAKEN: u32 = 1;

/// Set while a service program takes the picture.
pub(super) const SERVICE: [Address32; 2] = [Address32(0x0157_dd34), Address32(0x0157_dd35)];
const EXPOSURES_WANTED: Address32 = Address32(0x0158_1f60);
pub(super) const EXPOSURES_BEGUN: Address32 = Address32(0x0159_67c4);
pub(super) const EXPOSURES_LEFT: [Address32; 3] = [Address32(0x0158_1f64), Address32(0x0158_1f68), Address32(0x0158_1f6c)];
const ENDS_WITH_LEFT: Address32 = Address32(0x0159_67b7);

pub(super) const DRIVE: u32 = 0x4a8;
pub(super) const MULTIPLE_EXPOSURE: u32 = 0x4ac;
pub(super) const MODE: u32 = 0x4b4;
const FLASH: u32 = 0x4e8;
pub(super) const FACE_DETECTION: u32 = 0x5a0;
const FACE_MARKS: u32 = 0x5c4;
pub(super) const DARK_FRAME: u32 = 0x640;
pub(super) const ORIGIN: u32 = 0x710;
pub(super) const FRAME: u32 = 0x1680;
pub(super) const FRAMES: u32 = 0x1682;
pub(super) const NOT_SAVED: u32 = 0x27ac;
pub(super) const SERIES: u32 = 0x2fa0;
pub(super) const BASE_FRAME: u32 = 0x2fb8;
const PLAN: u32 = 0x3098;

pub(super) const MODE_FAST_SERIES: u32 = 0x0f;
const MODE_WITHOUT_REVIEW: u32 = 0x20;

/// The record's words on the review and the red eye search.
const REVIEW: ByteOffset = ByteOffset(0x38c);
const RED_EYE_WANTED: ByteOffset = ByteOffset(0x390);
const REVIEW_KIND: ByteOffset = ByteOffset(0x39c);
const EXPECTED: ByteOffset = ByteOffset(0x30c);
const NO_REVIEW: u32 = 0x81;

#[derive(Clone, Copy)]
#[repr(u32)]
pub(super) enum Step {
    ExposureRequested = 2,
    SeriesEnded = 10,
    RoomForMore = 11,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub(super) enum Class {
    Single = 0,
    Series = 1,
    /// Several exposures become one picture.
    Composed = 2,
    Mode29 = 3,
    Mode44 = 4,
}

impl Class {
    pub(super) fn parse(word: u32) -> Option<Self> {
        [Self::Single, Self::Series, Self::Composed, Self::Mode29, Self::Mode44].into_iter().find(|&class| class as u32 == word)
    }
}

/// How a bracket's pictures come about.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Bracket {
    None = 0,
    /// Developed several times from one exposure.
    OneExposure = 1,
    Exposures = 3,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub(super) struct Picture(pub(super) u32);

fn place(at: u32) -> (u32, u32) {
    let entry = PLACES.offset(ByteOffset(at.wrapping_mul(PLACE_BYTES)));
    unsafe { (entry.word(), entry.offset(ByteOffset(4)).word()) }
}

pub(super) const PICTURES_HELD: u32 = PICTURES as u32;
/// Before all others. Not when it is under way already or no place is free.
pub(super) fn insert_first(picture: Picture, kind: u32) {
    let full = place(PICTURES_HELD - 1).0 != NOBODY;
    if full || picture.is_under_way() {
        return;
    }
    let write = |at: u32, (picture, kind): (u32, u32)| {
        let entry = PLACES.offset(ByteOffset(at * PLACE_BYTES));
        unsafe {
            entry.write_word(picture);
            entry.offset(ByteOffset(4)).write_word(kind);
        }
    };
    for at in (1..PICTURES_HELD).rev() {
        write(at, place(at - 1));
    }
    write(0, (picture.0, kind));
}

fn places() -> impl Iterator<Item = (u32, u32)> {
    (0..PICTURES as u32).map(place)
}

pub(super) fn under_way() -> impl Iterator<Item = (Picture, u32)> {
    places().take_while(|&(picture, _)| picture != NOBODY).map(|(picture, kind)| (Picture(picture), kind))
}

fn known(picture: u32) -> Option<Picture> {
    (picture != NOBODY).then_some(Picture(picture))
}

pub(super) fn count(kind: u32) -> u32 {
    under_way().filter(|&(_, own)| kind == 0 || own == kind).count() as u32
}

/// The `number`th of `kind`, or at place `number` for kind 0.
pub(super) fn numbered(number: u32, kind: u32) -> Option<Picture> {
    if number as usize >= PICTURES {
        None
    } else if kind == 0 {
        known(place(number).0)
    } else {
        places().filter(|&(_, own)| own == kind).nth(number as usize).and_then(|(picture, _)| known(picture))
    }
}

pub(super) fn current() -> Option<Picture> {
    known(place(0).0)
}

fn taken() -> impl Iterator<Item = Picture> {
    under_way().filter(|&(_, kind)| kind == TAKEN).map(|(picture, _)| picture)
}

pub(super) fn begun() -> u32 {
    unsafe { EXPOSURES_BEGUN.word() }
}
pub(super) fn wanted() -> u32 {
    unsafe { EXPOSURES_WANTED.word() }
}
pub(super) fn in_service() -> bool {
    SERVICE.iter().any(|flag| unsafe { flag.byte() } == 1)
}

impl Picture {
    pub(super) fn at(self, field: u32) -> Address32 {
        Address32(unsafe { STATES.word() }).offset(ByteOffset(self.0.wrapping_mul(STATE_BYTES).wrapping_add(field)))
    }
    pub(super) fn word(self, field: u32) -> u32 {
        unsafe { self.at(field).word() }
    }
    fn record_word(self, field: ByteOffset) -> u32 {
        unsafe { picture_record(self.0).offset(field).word() }
    }
    pub(super) fn holds(self, condition: u32) -> bool {
        unsafe { holds_condition(self.0, condition) }
    }
    pub(super) fn reached(self, event: u32) -> bool {
        unsafe { reached_event(self.0, event) }
    }
    pub(super) fn end_wait(self, reason: u32) {
        unsafe { xm1_pictures_end_wait(self.0, reason) };
    }
    /// Tells the class's own machine which step the picture has come to.
    pub(super) fn move_on(self, step: Step) {
        unsafe { xm1_pictures_move_on(self.0, step) };
    }
    pub(super) fn frame(self) -> u32 {
        unsafe { self.at(FRAME).half() }.into()
    }
    pub(super) fn unexpect(self, event: u32) {
        let word = picture_record(self.0).offset(EXPECTED).offset(ByteOffset(event / 32 * 4));
        unsafe { word.write_word(word.word() & !(1 << (event % 32))) };
    }

    pub(super) fn class(self) -> Class {
        match self.word(MODE) {
            0x1d => Class::Mode29,
            0x2c => Class::Mode44,
            0x19 | 0x1a => Class::Composed,
            _ if self.word(DRIVE) != 0 => Class::Series,
            _ if self.word(ORIGIN) & 0x400 != 0 => Class::Composed,
            _ => Class::Single,
        }
    }
    pub(super) fn bracket(self) -> Bracket {
        match self.word(DRIVE) {
            4 | 6 => Bracket::Exposures,
            5 | 8 => Bracket::OneExposure,
            _ => Bracket::None,
        }
    }

    pub(super) fn is_plain_series(self) -> bool {
        self.class() == Class::Series && self.bracket() == Bracket::None
    }
    pub(super) fn drive_3_or_7(self) -> bool {
        matches!(self.word(DRIVE), 3 | 7)
    }

    fn series(self) -> impl Iterator<Item = Picture> {
        let series = self.word(SERIES);
        taken().filter(move |other| other.word(SERIES) == series)
    }
    pub(super) fn alone_in_series(self) -> bool {
        self.series().all(|other| other == self)
    }
    pub(super) fn is_under_way(self) -> bool {
        places().any(|(picture, _)| picture == self.0)
    }
    fn counts_all_files(self, counter: ByteOffset) -> bool {
        self.files() == Some(unsafe { picture_record(self.0).offset(counter).byte() }.into())
    }
    pub(super) fn files_begun_all(self) -> bool {
        self.counts_all_files(FILES_BEGUN)
    }
    pub(super) fn files_ended_all(self) -> bool {
        self.counts_all_files(FILES_ENDED)
    }
    pub(super) fn series_length(self) -> u32 {
        self.series().count() as u32
    }
    pub(super) fn for_series(self, mut body: impl FnMut(Picture)) {
        let mut back = 0;
        while back < self.series_length() {
            if let Some(other) = self.last().and_then(|last| last.before(back, TAKEN)) {
                body(other);
            }
            back += 1;
        }
    }
    pub(super) fn is_last(self) -> bool {
        self.bracket() != Bracket::OneExposure || self.last() == Some(self)
    }
    pub(super) fn review(self) -> u32 {
        self.record_word(REVIEW)
    }
    pub(super) fn first(self) -> Option<Picture> {
        self.series().next().or_else(|| taken().last())
    }
    pub(super) fn last(self) -> Option<Picture> {
        self.series().last().or_else(|| taken().next())
    }
    /// Of the `kind`, `back` places before this one.
    pub(super) fn before(self, back: u32, kind: u32) -> Option<Picture> {
        let own = places().position(|(picture, _)| picture == self.0)?;
        if kind == 0 {
            return known(place((own as u32).checked_sub(back)?).0);
        }
        (0..own as u32 + 1).rev().map(place).filter(|&(_, other)| other == kind).nth(back as usize).and_then(|(picture, _)| known(picture))
    }
    pub(super) fn after(self, ahead: u32, kind: u32) -> Option<Picture> {
        let own = places().position(|(picture, _)| picture == self.0)? as u32;
        if kind == 0 {
            return numbered(own.wrapping_add(ahead), 0);
        }
        (own..PICTURES as u32).map(place).take_while(|&(picture, _)| picture != NOBODY).filter(|&(_, other)| other == kind).nth(ahead as usize).map(|(picture, _)| Picture(picture))
    }
    /// The picture a composed one is built on.
    pub(super) fn base(self) -> Option<Picture> {
        let last = self.last()?;
        (0..self.series_length()).filter_map(|back| last.before(back, TAKEN)).find(|picture| picture.word(BASE_FRAME) == 1)
    }

    /// A picture whose series is not the current one has all its exposures.
    pub(super) fn exposures_ended(self) -> bool {
        let Some(current) = current() else { return true };
        if self.first() != Some(current) {
            return true;
        }
        begun() >= wanted() && current.reached(1) && (!current.holds(11) || current.reached(3))
    }
    pub(super) fn exposures_begun(self) -> bool {
        self.first() != current() || begun() == wanted()
    }
    fn dark_frame(self) -> bool {
        match self.class() {
            Class::Single | Class::Series => self.word(DARK_FRAME) != 0,
            Class::Composed => self.word(BASE_FRAME) == 1 && self.word(DARK_FRAME) != 0,
            Class::Mode29 | Class::Mode44 => false,
        }
    }
    fn base_exposed(self) -> bool {
        self.class() == Class::Composed && self.dark_frame() && begun() == wanted() && current().is_some_and(|current| current.reached(1))
    }

    fn review_kind(self) -> bool {
        matches!(self.record_word(REVIEW_KIND), 2..=8)
    }
    fn holds_review(self) -> bool {
        let fast = self.word(MODE) == MODE_FAST_SERIES;
        fast || (self.class() == Class::Series && matches!(self.word(DRIVE), 4 | 5 | 6 | 8))
    }
    fn waits_for_review(self) -> bool {
        match self.class() {
            Class::Single => self.review_kind(),
            Class::Composed => true,
            _ => self.holds_review(),
        }
    }
    pub(super) fn waits_before_exposure(self) -> bool {
        matches!(self.class(), Class::Single | Class::Series)
            && self.word(MULTIPLE_EXPOSURE) != 1
            && self.word(MODE) != MODE_WITHOUT_REVIEW
            && self.waits_for_review()
    }

    /// `None` while that is not known yet.
    fn files(self) -> Option<u32> {
        if self.word(MODE) == MODE_WITHOUT_REVIEW {
            return Some(1);
        }
        let undecided = self.class() == Class::Composed && (self.holds(42) || self.holds(43));
        if undecided || (self.holds(30) && !self.reached(128)) {
            return None;
        }
        Some([13, 14, 15].into_iter().filter(|&condition| self.holds(condition)).count() as u32)
    }

    pub(super) fn first_of_frames(self) -> bool {
        unsafe { self.at(FRAMES).half() == 1 }
    }
    pub(super) fn has_first_frame(self) -> bool {
        self.frame() == 1
    }
    fn marks_faces(self) -> bool {
        self.word(FACE_DETECTION) == 1
            && self.word(FACE_MARKS) == 1
            && !matches!(self.word(MODE), 0x1b | 0x1c)
            && self.word(FLASH) != 4
            && (self.word(MULTIPLE_EXPOSURE) != 1 || self.first_of_frames())
    }
    pub(super) fn needs_small_image(self) -> bool {
        if loadtest_setting() == Some(0xa9) {
            return true;
        }
        if in_service() || self.word(NOT_SAVED) == 1 || self.word(MODE) == MODE_WITHOUT_REVIEW || self.word(MULTIPLE_EXPOSURE) == 1 {
            return false;
        }
        self.review() != NO_REVIEW
            || self.record_word(RED_EYE_WANTED) == 1
            || self.marks_faces()
            || unsafe { xm1_buffers_configuration_byte(0xa440) } == 3
    }
    fn makes_small_image(self) -> bool {
        match self.class() {
            Class::Single => self.needs_small_image(),
            Class::Series if !self.holds_review() => self.word(DARK_FRAME) == 2,
            Class::Series => self.bracket() != Bracket::OneExposure || self.has_first_frame(),
            Class::Composed | Class::Mode29 | Class::Mode44 => true,
        }
    }
    pub(super) fn small_image_ready(self) -> bool {
        if self.class() != Class::Composed {
            return true;
        }
        if !self.makes_small_image() || self.word(BASE_FRAME) != 1 || !self.reached(21) {
            return false;
        }
        if self.dark_frame() {
            return self.reached(3);
        }
        begun() == wanted() && current().is_some_and(|current| current.reached(1))
    }

    /// The last step before the files of a composed picture.
    pub(super) fn composed(self) -> bool {
        if !self.exposures_begun() {
            return false;
        }
        let (own, series) = if self.holds(3) { (85, 81) } else { (99, 97) };
        let reached = |picture: Option<Picture>, event| picture.is_some_and(|picture| picture.reached(event));
        reached(self.base(), own) || (reached(self.first(), series) && unsafe { Address32(self.word(PLAN)).offset(ByteOffset(0x58)).word() } != 1)
    }
    pub(super) fn all_reached(self, event: u32) -> bool {
        let last = self.last();
        (0..self.series_length()).all(|back| last.and_then(|last| last.before(back, TAKEN)).is_some_and(|picture| picture.reached(event)))
    }

    /// What a composed picture needs before `event` besides the rules' lists.
    pub(super) fn composition_allows(self, event: u32) -> bool {
        if self.class() != Class::Composed {
            return true;
        }
        let whole = |event| self.exposures_begun() && self.first().is_some_and(|first| first.reached(event));
        let of_base = |event| self.base().is_some_and(|base| base.reached(event));
        match event {
            2 => self.base_exposed(),
            4 => self.small_image_ready(),
            34 => of_base(197) && of_base(if self.base().is_some_and(Picture::dark_frame) { 3 } else { 1 }),
            42 => !self.holds(3) || (self.holds(42) && whole(77)),
            50 => {
                let last = match (self.holds(3), self.holds(40)) {
                    (_, false) => return true,
                    (false, true) => 103,
                    (true, true) => 73,
                };
                if !self.holds(13) {
                    self.unexpect(50);
                    return false;
                }
                self.reached(last) && (!self.holds(3) || whole(81))
            }
            78 | 100 => self.holds(40) && whole(95),
            80 => whole(89),
            82 => self.holds(40) && self.reached(73) && whole(81),
            84 => whole(81),
            88 => self.holds(3) || of_base(5),
            98 => whole(97),
            102 => {
                if !whole(97) {
                    return false;
                }
                let files = self.holds(41) || self.holds(13);
                if !files {
                    self.unexpect(102);
                }
                files
            }
            _ => false,
        }
    }
}

/// The factory's load test, while it runs.
pub(super) fn loadtest_setting() -> Option<u32> {
    unsafe { (xm1_develop_loadtest_current() == 1).then(|| xm1_develop_loadtest_setting()) }
}
pub(super) fn loadtest_takes_single() -> bool {
    matches!(loadtest_setting(), Some(0xa5 | 0xa7))
}

pub(super) fn all_exposures_begun() -> bool {
    begun() >= wanted()
}
pub(super) fn one_exposure_more() {
    unsafe { EXPOSURES_WANTED.write_word(wanted().wrapping_add(1)) };
}

/// A dark frame takes the place of one exposure of a series with drive 7.
pub(super) fn drop_exposure(picture: Picture) {
    let left = |at: usize| unsafe { EXPOSURES_LEFT[at].word() };
    if picture.word(DRIVE) != 7 || left(0) == 0 {
        return;
    }
    let less = left(0) - 1;
    unsafe {
        EXPOSURES_LEFT[0].write_word(less);
        EXPOSURES_LEFT[1].write_word(left(1).wrapping_sub(1));
        if left(2) != 0 {
            EXPOSURES_LEFT[2].write_word(left(2) - 1);
        }
        if ENDS_WITH_LEFT.byte() == 1 {
            EXPOSURES_WANTED.write_word(less);
        }
    }
}

/// The kind of place under which the next exposure's picture stands.
pub(super) fn kind_of_exposure() -> u32 {
    match current().map(Picture::class) {
        Some(Class::Mode29) => 3,
        Some(Class::Mode44) => 4,
        _ => TAKEN,
    }
}
pub(super) fn first_of_kind(kind: u32) -> Option<Picture> {
    under_way().find(|&(_, own)| own == kind).map(|(picture, _)| picture)
}

fn no_series_under_way() -> bool {
    under_way().all(|(picture, _)| picture.class() != Class::Series)
}

fn number(picture: Option<Picture>) -> u32 {
    picture.map_or(NOBODY, |picture| picture.0)
}

macro_rules! entries {
    ($($name:ident($($argument:ident),*) $body:expr;)*) => {$(
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $name($($argument: u32),*) -> u32 { $body }
    )*};
}

entries! {
    xm1_pictures_bracket(picture) Picture(picture).bracket() as u32;
    xm1_pictures_in_bracket(picture) (Picture(picture).bracket() != Bracket::None).into();
    xm1_pictures_drive_3_or_7(picture) Picture(picture).drive_3_or_7().into();
    xm1_pictures_drive_1(picture) (Picture(picture).word(DRIVE) == 1 && Picture(picture).word(MODE) != MODE_FAST_SERIES).into();
    xm1_pictures_alone_in_series(picture) Picture(picture).alone_in_series().into();
    xm1_pictures_one_exposure(picture) (Picture(picture).bracket() == Bracket::OneExposure).into();
    xm1_pictures_last(picture) number(Picture(picture).last());
    xm1_pictures_is_last(picture) Picture(picture).is_last().into();
    xm1_pictures_first(picture) number(Picture(picture).first());
    xm1_pictures_exposures_ended(picture) Picture(picture).exposures_ended().into();
    xm1_pictures_exposures_begun(picture) Picture(picture).exposures_begun().into();
    xm1_pictures_in_series(picture) Picture(picture).series().count() as u32;
    xm1_pictures_all_reached(picture, event) Picture(picture).all_reached(event).into();
    xm1_pictures_base(picture) number(Picture(picture).base());
    xm1_pictures_composed(picture) Picture(picture).composed().into();
    xm1_pictures_class(picture) Picture(picture).class() as u32;
    xm1_pictures_no_series() no_series_under_way().into();
    xm1_pictures_holds_review(picture) Picture(picture).holds_review().into();
    xm1_pictures_review_kind(picture) Picture(picture).review_kind().into();
    xm1_pictures_dark_frame(picture) Picture(picture).dark_frame().into();
    xm1_pictures_base_exposed(picture) Picture(picture).base_exposed().into();
    xm1_pictures_current_kind() kind_of_exposure();
    xm1_pictures_plain_series(picture) Picture(picture).is_plain_series().into();
    xm1_pictures_waits_for_review(picture) Picture(picture).waits_for_review().into();
    xm1_pictures_waits_before_exposure(picture) Picture(picture).waits_before_exposure().into();
    xm1_pictures_files(picture) Picture(picture).files().unwrap_or(NOBODY);
    xm1_pictures_first_of_frames(picture) Picture(picture).first_of_frames().into();
    xm1_pictures_marks_faces(picture) Picture(picture).marks_faces().into();
    xm1_pictures_needs_small_image(picture) Picture(picture).needs_small_image().into();
    xm1_pictures_makes_small_image(picture) Picture(picture).makes_small_image().into();
    xm1_pictures_small_image_ready(picture) Picture(picture).small_image_ready().into();
    xm1_pictures_composition_allows(event, picture) Picture(picture).composition_allows(event).into();
    xm1_pictures_count(kind) count(kind);
    xm1_pictures_numbered(at, kind) number(numbered(at, kind));
    xm1_pictures_before(picture, back, kind) number(Picture(picture).before(back, kind));
    xm1_pictures_after(picture, ahead, kind) number(Picture(picture).after(ahead, kind));
}
