//! A new picture: its state from the camera's settings, its exposure and its place before all others.

use super::frame_buffers::take_early_block;
use super::notices::Notice;
use super::picture_order_stock::{mark_reached, picture_record};
use super::pictures::{
    begun, first_of_kind, in_service, insert_first, kind_of_exposure, wanted, Bracket, Class, Picture, Step, BASE_FRAME, DRIVE, EXPOSURES_BEGUN, EXPOSURES_LEFT, FRAME, FRAMES, MODE,
    MODE_FAST_SERIES, MULTIPLE_EXPOSURE, NOT_SAVED, ORIGIN, PICTURES_HELD, SERIES, TAKEN,
};
use super::shared::{Address32, ByteOffset};

/// What the pools keep for a picture that has no state yet.
const EARLY_HOLDER: Address32 = Address32(0x015a_d654);
/// The words of the last small image.
const SMALL_IMAGE: [Address32; 2] = [Address32(0x0159_6718), Address32(0x0159_672c)];
const SMALL_IMAGE_BYTES: u32 = 20;
const FACES_CORRECTED: Address32 = Address32(0x0158_3e70);
/// How many raw frames may be held, as a program for the factory sets it.
const FEWER_FRAMES: Address32 = Address32(0x0158_1f50);
const SERIES_NUMBER: Address32 = Address32(0x0157_dc00);
const PICTURE_KIND: Address32 = Address32(0x0158_3fbc);
const COUNTS: Address32 = Address32(0x0159_67d8);
/// Frames of a multiple exposure, and halves of mode 0x1e.
const FRAMES_TAKEN: Address32 = Address32(0x0159_5af8);
/// The exposures' numbers, in the order in which they were prepared.
const EXPOSURES: Address32 = Address32(0x015a_db54);
const REQUEST: Address32 = Address32(0x0157_dc28);
const MESSAGE: Address32 = Address32(0x015a_d430);
const MESSAGE_BYTES: u32 = 0x10c;
const NOT_SAVED_BY_SETTING: Address32 = Address32(0x0159_4c54);

/// A record begins here, and ends in the first words of the next.
const RECORD: ByteOffset = ByteOffset(0x1f0);
const RECORD_BYTES: u32 = 464;
const EXPOSURE: ByteOffset = ByteOffset(0x1f0);
const STATE: ByteOffset = ByteOffset(0x1f4);
const ASKED: ByteOffset = ByteOffset(0x1f8);
const LAST_OF_SERIES: ByteOffset = ByteOffset(0x208);
const LAST_OF_SERIES_IN_SERIES: ByteOffset = ByteOffset(0x214);
const REVIEW: ByteOffset = ByteOffset(0x38c);
const RED_EYE_WANTED: ByteOffset = ByteOffset(0x390);
/// The raw frame's pool and use, and two more; -1 without one.
const FRAMES_OWNED: [ByteOffset; 4] = [ByteOffset(0x3ac), ByteOffset(0x3b0), ByteOffset(0x3b4), ByteOffset(0x3b8)];
const NO_REVIEW: u32 = 0x81;
const ENDS_SERIES: u32 = 190;
const TIME: u32 = 0x5fec_35c0;

const IN_USE: u32 = 0x3268;
const COMPOSED_BY_ORIGIN: u32 = 0x400;
const MODE_HALVES: u32 = 0x1e;
const MODE_BASE_FIRST: u32 = 0x1a;

unsafe extern "C" {
    fn xm1_pictures_settings_to_state(state: Address32, holder: Address32);
    fn xm1_pictures_state_defaults(state: Address32);
    fn xm1_pictures_setting_3258() -> u32;
    fn xm1_pictures_setting_3240() -> u32;
    fn xm1_pictures_setting_3244() -> u32;
    fn xm1_pictures_setting_3248(row: u32, column: u32) -> u32;
    fn xm1_pictures_setting_3250() -> u32;
    fn xm1_pictures_setting_690() -> u32;
    fn xm1_pictures_oldest_multiple(picture: u32) -> Picture;
    fn xm1_pictures_exposure_head(exposure: u32) -> Address32;
    fn xm1_pictures_expand_origin(flags: u32) -> u32;
    fn xm1_pictures_recognised_scene(code: u32) -> u32;
    fn xm1_pictures_new_exposure(one: u32) -> u32;
    fn xm1_pictures_exposure_from_first(state: Address32, exposure: u32);
    fn xm1_pictures_take_exposure_head(exposure: u32);
    fn xm1_pictures_take_exposure_tail(exposure: u32);
    fn xm1_pictures_new_block_a(exposure: u32);
    fn xm1_pictures_new_block_b(exposure: u32);
    fn xm1_pictures_new_block_c(exposure: u32);
    fn xm1_pictures_new_block_d(exposure: u32);
    fn xm1_pictures_new_block_e(exposure: u32);
    fn xm1_pictures_new_block_f(exposure: u32);
    fn xm1_pictures_new_block_g(exposure: u32);
    fn xm1_pictures_new_block_h(exposure: u32);
    fn xm1_pictures_new_block_i(exposure: u32);
    fn xm1_buffers_configuration_byte(key: u32) -> u32;
    fn xm1_pictures_take_background(picture: u32) -> u32;
    fn xm1_pictures_background_of(picture: u32) -> Address32;
    fn xm1_pictures_clear_background(background: Address32);
    fn xm1_pictures_take_group(picture: u32) -> u32;
}

fn fill(from: Address32, bytes: u32) {
    for at in (0..bytes).step_by(4) {
        unsafe { from.offset(ByteOffset(at)).write_word(0) };
    }
}

impl Picture {
    fn set(self, field: u32, value: u32) {
        unsafe { self.at(field).write_word(value) };
    }
    fn set_half(self, field: u32, value: u32) {
        unsafe { self.at(field).write_half(value as u16) };
    }
    fn set_in_record(self, field: ByteOffset, value: u32) {
        unsafe { picture_record(self.0).offset(field).write_word(value) };
    }

    /// One whose state nobody uses.
    fn unused() -> Option<Self> {
        let picture = (0..PICTURES_HELD).map(Picture).find(|picture| picture.word(IN_USE) == 0)?;
        picture.set(IN_USE, 1);
        Some(picture)
    }

    fn read_settings(self) {
        unsafe {
            fill(picture_record(self.0).offset(RECORD), RECORD_BYTES);
            xm1_pictures_settings_to_state(self.at(0), EARLY_HOLDER);
            self.set(0x78, FEWER_FRAMES.word());
            for words in SMALL_IMAGE {
                fill(words, SMALL_IMAGE_BYTES);
            }
            FACES_CORRECTED.write_word(0);
            xm1_pictures_state_defaults(self.at(0));
            self.set(0x3258, xm1_pictures_setting_3258());
            self.set(0x3240, xm1_pictures_setting_3240());
            self.set(0x3244, xm1_pictures_setting_3244());
            for row in 0..4 {
                for column in 0..2 {
                    self.at(0x3248 + 2 * row + column).write_byte(xm1_pictures_setting_3248(row, column) as u8);
                }
            }
            self.at(0x3250).write_byte(xm1_pictures_setting_3250() as u8);
            self.set(0x220c, TIME);
            self.set(0x690, xm1_pictures_setting_690());
            self.set(0x2fac, EXPOSURES_LEFT[0].word());
            let series = SERIES_NUMBER.word();
            self.set(SERIES, series);
            self.set(0x2f9c, series);
            self.set(0x2210, COUNTS.0);
            self.set(0x2214, COUNTS.0 + 4);
            self.set(0x548, PICTURE_KIND.word());
        }
    }

    fn count_frames(self) {
        let taken = || unsafe { FRAMES_TAKEN.half() };
        let count = |frames: u16| unsafe { FRAMES_TAKEN.write_half(frames) };
        if self.word(MODE) == MODE_HALVES {
            count(taken().wrapping_add(1));
            let first = taken() & 1 != 0;
            self.set(0x322c, if first { 1 } else { 2 });
            self.set(0x3230, ((self.word(0x624) != 0) == first).into());
            if !first {
                self.set(MAKES_FILES, 0);
            }
        }
        if self.word(MULTIPLE_EXPOSURE) != 1 {
            return self.set_half(FRAMES, 1);
        }
        if taken() > 1 {
            if let Some(newest) = first_of_kind(TAKEN) {
                unsafe { xm1_pictures_oldest_multiple(newest.0) }.move_on(Step::SeriesEnded);
            }
            count(taken().wrapping_sub(1));
        }
        count(taken().wrapping_add(1));
        self.set_half(FRAMES, taken().into());
    }

    /// The blocks of its exposure: the prepared one's, or for a later exposure of a series new ones like the first's.
    fn take_exposure(self, class: Class) {
        let prepared = |number: u32| unsafe { EXPOSURES.offset(ByteOffset(4 * number)).word() };
        let several = matches!(class, Class::Series | Class::Composed | Class::Mode29);
        if class == Class::Composed {
            let head = || unsafe { xm1_pictures_exposure_head(prepared(0)) };
            let scene = unsafe { head().offset(ByteOffset(0x31)).byte() };
            let origin = unsafe { xm1_pictures_expand_origin(head().offset(ByteOffset(0x2e)).half().into()) };
            if origin & COMPOSED_BY_ORIGIN != 0 {
                self.set(0x638, unsafe { xm1_pictures_recognised_scene(scene.into()) });
                self.set(ORIGIN, origin);
            }
        }
        let first = begun() == 0;
        let of_series = several && !first;
        let new = of_series && self.bracket() == Bracket::None && self.word(MODE) != MODE_FAST_SERIES;
        let exposure = if new { unsafe { xm1_pictures_new_exposure(1) } } else { prepared(begun()) };
        self.set_in_record(EXPOSURE, exposure);
        unsafe {
            if new {
                xm1_pictures_take_exposure_head(exposure);
            }
            if new || !several {
                xm1_pictures_new_block_a(exposure);
            }
            if new {
                xm1_pictures_new_block_b(exposure);
                xm1_pictures_new_block_c(exposure);
                xm1_pictures_new_block_d(exposure);
            }
            xm1_pictures_new_block_e(exposure);
            xm1_pictures_new_block_f(exposure);
            xm1_pictures_new_block_g(exposure);
            xm1_pictures_new_block_h(exposure);
            if of_series {
                xm1_pictures_take_exposure_tail(exposure);
            }
            if !first {
                xm1_pictures_new_block_i(exposure);
                xm1_pictures_exposure_from_first(self.at(0), exposure);
            }
        }
    }

    fn write_record(self, class: Class) {
        let asked = if matches!(class, Class::Series | Class::Composed | Class::Mode29) { REQUEST } else { MESSAGE };
        let to = picture_record(self.0).offset(ASKED);
        for at in (0..MESSAGE_BYTES).step_by(4).map(ByteOffset) {
            unsafe { to.offset(at).write_word(asked.offset(at).word()) };
        }
        self.set_in_record(STATE, self.at(0).0);
        self.set_in_record(RED_EYE_WANTED, self.word(0x5a8));
        for field in FRAMES_OWNED {
            self.set_in_record(field, u32::MAX);
        }
        self.set_in_record(REVIEW, if in_service() { NO_REVIEW } else { self.word(0x550) });
        self.set(NOT_SAVED, unsafe { NOT_SAVED_BY_SETTING.byte() }.into());
    }

    fn number(self, class: Class) {
        let number = begun() + 1;
        unsafe { EXPOSURES_BEGUN.write_word(number) };
        self.set_half(FRAME, if matches!(class, Class::Series | Class::Mode29) { number } else { 0 });
        match class {
            Class::Composed => {
                let base = if self.word(MODE) == MODE_BASE_FIRST { 1 } else { 2 };
                if number == base {
                    self.set(BASE_FRAME, 1);
                }
                self.set(0x2fe8, base);
                self.set(0x2fe4, number);
            }
            Class::Mode29 => self.begin_mode_29(),
            _ => {}
        }
        let makes_files = match class {
            Class::Single | Class::Mode29 => true,
            Class::Composed => self.word(BASE_FRAME) == 1,
            Class::Series => self.word(MODE) == MODE_FAST_SERIES || self.word(DRIVE) == 6 || self.has_first_frame(),
            Class::Mode44 => false,
        };
        if makes_files {
            self.set(MAKES_FILES, 1);
        }
    }

    fn begin_mode_29(self) {
        let results = Address32(self.word(0x3228));
        for at in [0x110, 0x10c].map(ByteOffset) {
            unsafe { results.offset(at).write_word(0) };
        }
        for field in [0x2780, 0x2790, 0x2794] {
            self.set(field, 1);
        }
        self.set(0x30d8, self.0);
        if self.word(0x5cc) == 4 && self.word(0x5bc) == 1 {
            self.set(0x27bc, 1);
        }
        let options = unsafe { xm1_buffers_configuration_byte(0x9f76) };
        if options & 3 != 0 {
            self.set(0x2784, 1);
        }
        if options & 4 != 0 {
            self.set(0x2788, 1);
        }
    }

    fn decide_files(self, class: Class) {
        let files = self.word(FILES);
        if files == RAW_ONLY {
            self.set(0x2764, 0);
        }
        self.set(0x2754, (self.word(0x5b0) != 0).into());
        if self.word(0x78) == 0 && self.word(MODE) == 1 && self.word(0x5e4) == 1 && files == JPEG_ONLY {
            match class {
                Class::Composed if self.word(ORIGIN) & COMPOSED_BY_ORIGIN != 0 => self.set(0x27a8, 1),
                Class::Single => self.set(0x27a4, 1),
                _ => {}
            }
        }
    }

    /// Whether the program asked for the end of the series with this picture, or with an earlier one.
    fn mark_end_of_series(self) {
        let asked = match self.class() {
            Class::Series => LAST_OF_SERIES_IN_SERIES,
            Class::Mode44 => ByteOffset(0),
            _ => LAST_OF_SERIES,
        };
        let ends = asked.0 == 0 || unsafe { picture_record(self.0).offset(asked).word() } == 1;
        let last = if ends {
            Some(unsafe { EXPOSURES_LEFT[0].word() })
        } else if begun() != 1 {
            first_of_kind(kind_of_exposure()).filter(|newest| newest.reached(ENDS_SERIES)).map(|newest| newest.word(LAST_FRAME))
        } else {
            None
        };
        if let Some(last) = last {
            mark_reached(self.0, ENDS_SERIES);
            self.set(LAST_FRAME, last);
        }
    }

    fn give_background(self, class: Class) {
        let own = matches!(class, Class::Mode29 | Class::Mode44);
        if own {
            unsafe {
                xm1_pictures_take_background(self.0);
                xm1_pictures_clear_background(xm1_pictures_background_of(self.0));
                xm1_pictures_take_group(self.0);
            }
        }
        self.set(0x2fa8, (!own).into());
    }
}

const MAKES_FILES: u32 = 0x2748;
const FILES: u32 = 0x578;
const JPEG_ONLY: u32 = 0;
const RAW_ONLY: u32 = 1;
const LAST_FRAME: u32 = 0x2fb0;

pub(super) fn new_picture(class: Class) {
    take_early_block(EARLY_HOLDER);
    let Some(picture) = Picture::unused() else { return };
    picture.read_settings();
    picture.count_frames();
    picture.take_exposure(class);
    picture.write_record(class);
    picture.number(class);
    picture.decide_files(class);
    let [left, _, kept] = EXPOSURES_LEFT.map(|word| unsafe { word.word() });
    if picture.word(DRIVE) == 7 && wanted() == left.wrapping_add(begun()).wrapping_sub(1).wrapping_sub(kept) {
        Notice::SeriesFilled.of_series(picture);
    }
    picture.mark_end_of_series();
    picture.give_background(class);
    insert_first(picture, if class == Class::Mode29 { 3 } else { TAKEN });
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_pictures_new_picture(class: u32) {
    if let Some(class) = Class::parse(class) {
        new_picture(class);
    }
}
