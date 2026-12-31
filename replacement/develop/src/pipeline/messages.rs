//! The frame module's messages: which picture one is for, what it marks, and which pictures go on after it.

use super::frame_arrival::mark_series;
use super::picture_order_stock::{mark_reached, picture_record, FILES_BEGUN, FILES_ENDED};
use super::pictures::{count, current, loadtest_setting, numbered, under_way, Bracket, Class, Picture, MULTIPLE_EXPOSURE, SERIES, TAKEN};
use super::shared::{Address32, ByteOffset};

/// A message as it came: code, two bytes, the length of its data and the data.
const MESSAGE: Address32 = Address32(0x015a_d430);
const LENGTH: ByteOffset = ByteOffset(4);
const DATA: ByteOffset = ByteOffset(12);
const DATA_BYTES: u32 = 256;
const FROM: ByteOffset = ByteOffset(8);
/// From an operation: what it says and which operation it is.
const SAID: ByteOffset = ByteOffset(0x18);
const OPERATION: ByteOffset = ByteOffset(0x1c);
const MESSAGE_PICTURE: Address32 = Address32(0x015a_d53c);

/// Rows of code, what an operation says, the operation, the event and an action.
const TABLE: Address32 = Address32(0x00e8_a928);
const ROW: ByteOffset = ByteOffset(20);
const ANY_OPERATION: u32 = 51;
const NO_EVENT: [u32; 2] = [0xd8, u32::MAX];

const FROM_OPERATION: u16 = 0x9b00;
const NOBODY: u32 = u32::MAX;

const WAITS: u32 = 0x275c;
const NOT_SAVED: u32 = 0x27ac;
const SAVED_LATER: u32 = 0x600;
const EXPOSURE_RESULT: ByteOffset = ByteOffset(0x388);
const EXPOSED: u32 = 2;
/// Which part of taking pictures runs, for the program that asked.
const PHASE: Address32 = Address32(0x0157_dc04);
const FRAME_ADDRESS: u32 = 0x8c;
const FRAME_READ: u32 = 4;
const LOADTEST_WITHOUT_FRAME: u32 = 0xa6;

unsafe extern "C" {
    fn xm1_develop_decode() -> i32;
    /// Ours, of the order of a picture.
    fn xm1_pipeline_image_order_picture(picture: u32);
    fn xm1_pictures_wait_in_background(picture: u32);
    fn xm1_pictures_take_exposure_data(picture: u32);
    fn xm1_pictures_share_exposure_data(picture: u32);
    fn xm1_pictures_free_request_block(picture: u32);
}

fn code() -> u16 {
    unsafe { MESSAGE.half() }
}
fn data(at: ByteOffset) -> u32 {
    unsafe { MESSAGE.offset(at).word() }
}

/// Keeps the message, as its handlers read it.
unsafe fn keep(message: Address32) {
    unsafe {
        MESSAGE.write_half(message.half());
        for at in [2, 3].map(ByteOffset) {
            MESSAGE.offset(at).write_byte(message.offset(at).byte());
        }
        let length = message.offset(LENGTH).word();
        MESSAGE.offset(LENGTH).write_word(length);
        let from = Address32(if length == 0 { 0 } else { message.offset(FROM).word() });
        for at in (0..length.min(DATA_BYTES)).map(ByteOffset) {
            MESSAGE.offset(DATA).offset(at).write_byte(from.offset(at).byte());
        }
    }
}

struct Row {
    event: u32,
    action: u32,
}
fn row() -> Option<Row> {
    let mut row = TABLE;
    loop {
        let [own, said, operation, event, action] = [0, 4, 8, 12, 16].map(|field| unsafe { row.offset(ByteOffset(field)).word() });
        let of_operation = said == data(SAID) && (operation == ANY_OPERATION || operation == data(OPERATION));
        match own as u16 {
            0 => return None,
            own if own == code() && (own != FROM_OPERATION || of_operation) => return Some(Row { event, action }),
            _ => row = row.offset(ROW),
        }
    }
}

impl Picture {
    fn count_file(self, counter: ByteOffset) {
        let counter = picture_record(self.0).offset(counter);
        unsafe { counter.write_byte(counter.byte().wrapping_add(1)) };
    }
    fn mark_all(self, event: u32) {
        if self.bracket() == Bracket::OneExposure { mark_series(self, event) } else { mark_reached(self.0, event) }
    }

    fn frame_read(self) {
        let dark = self.reached(2);
        if loadtest_setting() != Some(LOADTEST_WITHOUT_FRAME) && !self.holds(5) {
            unsafe { xm1_pictures_take_exposure_data(self.0) };
            mark_reached(self.0, if dark { 15 } else { 14 });
            unsafe { xm1_pictures_share_exposure_data(self.0) };
        }
        unsafe { xm1_pictures_free_request_block(self.0) };
        self.mark_all(if dark { 3 } else { 1 });
        if !dark {
            self.keep_exposure_result();
        }
    }
    /// What the message says of the exposure.
    fn keep_exposure_result(self) {
        let result = data(DATA);
        unsafe {
            picture_record(self.0).offset(EXPOSURE_RESULT).write_word(result);
            if result != EXPOSED {
                PHASE.write_word(0);
            }
        }
    }
    /// The last exposure of a picture is over, and so are those of all others.
    fn exposures_over(self) {
        let exposed = |picture: Picture| unsafe { picture_record(picture.0).offset(EXPOSURE_RESULT).word() } == EXPOSED;
        if !exposed(self) && under_way().all(|(other, _)| other == self || exposed(other)) {
            unsafe { PHASE.write_word(3) };
        }
    }

    fn operation_said(self) {
        match data(SAID) {
            53 if self.reached(191) || self.word(WAITS) == 0 => {
                if self.reached(191) {
                    unsafe { self.at(WAITS).write_word(0) };
                }
                self.end_wait(FRAME_READ);
            }
            100 | 104 | 106 => self.count_file(FILES_BEGUN),
            254 if matches!(data(OPERATION), 46..=48) => self.count_file(FILES_ENDED),
            _ => {}
        }
    }

    fn receive(self) {
        let by_shutter = |dark, light| if self.reached(2) { dark } else { light };
        match code() {
            0x1379 => mark_reached(self.0, by_shutter(15, 14)),
            0x133b => mark_reached(self.0, if data(DATA) == 0 { 179 } else { 180 }),
            0x133d => {
                unsafe { xm1_pictures_wait_in_background(self.0) };
                if self.reached(128) {
                    unsafe { self.at(WAITS).write_word(0) };
                    self.end_wait(FRAME_READ);
                }
            }
            0x137d if self.holds(9) => self.mark_all(by_shutter(17, 16)),
            0x137e => self.frame_read(),
            FROM_OPERATION => self.operation_said(),
            _ => {}
        }
    }

    fn advance(self) {
        unsafe { xm1_pipeline_image_order_picture(self.0) };
    }
    fn advance_before(self, back: u32) {
        if let Some(other) = self.before(back, 0) {
            other.advance();
        }
    }
    /// Number `at` of its series, by where their raw frames lie.
    fn in_order_of_frames(self, at: u32) -> Option<Picture> {
        let series = self.word(SERIES);
        let members = || under_way().map(|(picture, _)| picture).filter(|picture| picture.word(SERIES) == series).enumerate();
        let key = |(place, picture): (usize, Picture)| (picture.word(FRAME_ADDRESS) as i32, place);
        members().find(|&own| members().filter(|&other| key(other) < key(own)).count() as u32 == at).map(|(_, picture)| picture)
    }
    /// The picture with this `frame` among those up to this one, or the oldest.
    fn of_frame(self, frame: u32) -> Option<Picture> {
        let places = || (0..count(TAKEN)).rev();
        let known = places().any(|at| numbered(at, 0) == Some(self));
        places().skip_while(|&at| numbered(at, 0) != Some(self)).filter_map(|at| numbered(at, TAKEN)).find(|picture| picture.frame() == frame).or_else(|| known.then(|| numbered(0, TAKEN)).flatten())
    }
    fn shared_step_waits(self) -> bool {
        !self.reached(if self.holds(23) { 28 } else { 20 }) && self.reached(161)
    }

    /// The pictures of a composition, the base first.
    fn advance_composition(self) {
        let Some(base) = self.base() else { return };
        base.advance();
        for ahead in (0..self.series_length()).rev() {
            let other = self.first().and_then(|first| first.after(ahead, TAKEN));
            if other != self.base() {
                if let Some(other) = other {
                    other.advance();
                }
            }
        }
    }
}

fn advance_after(own: Picture) {
    if count(0) == 0 {
        return;
    }
    if own.is_under_way() {
        own.free_frames();
    }
    let behind = || current() != Some(own);
    if matches!(code(), 0x9b08 | 0x93e0) && behind() {
        own.advance_before(1);
    }
    if code() == FROM_OPERATION && matches!(data(SAID), 100 | 104 | 106) && behind() && own.files_begun_all() {
        own.advance_before(1);
    }
    if own.bracket() == Bracket::OneExposure && own.has_first_frame() && own.reached(34) && !own.reached(35) {
        own.advance_before(1);
        own.advance_before(2);
    }
    if own.word(NOT_SAVED) == 1 && own.word(SAVED_LATER) == 1 && own.reached(51) {
        if let Some(other) = own.before(1, TAKEN) {
            mark_reached(other.0, 195);
            other.advance();
        }
    }
    if let Some(current) = current() {
        current.next_exposure();
    }
    if let Some(current) = current().filter(|current| current.holds(48) && current.shared_step_waits()) {
        current.for_series(Picture::advance);
    }
    if let Some(current) = current().filter(|current| current.holds(49)) {
        if current.shared_step_waits() && current.all_reached(if current.holds(23) { 21 } else { 35 }) {
            let mut at = 0;
            while at < current.series_length() {
                if let Some(other) = current.in_order_of_frames(at) {
                    other.advance();
                }
                at += 1;
            }
        }
        if !current.reached(42) && current.all_reached(45) {
            current.for_series(|other| {
                mark_reached(other.0, 143);
                other.advance();
            });
        }
    }
    if own.class() == Class::Composed {
        return own.advance_composition();
    }
    for at in (0..count(0)).rev() {
        if let Some(other) = numbered(at, 0).filter(|other| other.word(MULTIPLE_EXPOSURE) == 1 && other.reached(148)) {
            other.advance();
        }
    }
    if own.bracket() != Bracket::None {
        for frame in 1..=own.series_length() {
            if let Some(other) = own.last().and_then(|last| last.of_frame(frame)) {
                other.advance();
            }
        }
        return;
    }
    if let Some(current) = current() {
        if current.reached(if current.drive_3_or_7() { 161 } else { 148 }) {
            current.advance();
        }
    }
}

/// 1 for a message of the table.
#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_pictures_receive(message: Address32) -> u32 {
    if message.0 == 0 {
        return 0;
    }
    unsafe { keep(message) };
    let Some(row) = row() else { return 0 };
    let picture = unsafe { xm1_develop_decode() } as u32;
    unsafe { MESSAGE_PICTURE.write_word(picture) };
    if picture != NOBODY {
        if !NO_EVENT.contains(&row.event) {
            mark_reached(picture, row.event);
        }
        if row.action != 0 {
            let action: unsafe extern "C" fn(u32) = unsafe { core::mem::transmute(row.action as usize) };
            unsafe { action(picture) };
        }
        Picture(picture).receive();
    }
    1
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_pictures_advance_after_message() {
    advance_after(Picture(unsafe { MESSAGE_PICTURE.word() }));
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_pictures_exposure_phase(over: u32, picture: u32) {
    match over {
        0 => Picture(picture).keep_exposure_result(),
        1 => Picture(picture).exposures_over(),
        _ => {}
    }
}
