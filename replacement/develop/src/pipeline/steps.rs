//! What a picture's event does when its rules allow it to begin: an operation, a notice or a step of the module.

use super::exposure_request::{exposure_of, request_exposure};
use super::frame_buffers::Shutter;
use super::notices::{Details, Notice};
use super::picture_order_stock::{expects_more, mark_reached, postpone, settle};
use super::pictures::{all_exposures_begun, count, current, first_of_kind, one_exposure_more, Bracket, Class, Picture, Step, MULTIPLE_EXPOSURE, TAKEN};
use super::shared::{Address32, ByteOffset};

unsafe extern "C" {
    fn xm1_pipeline_order_set_conditions(picture: u32);
    fn xm1_develop_files_ended(picture: u32);
    fn xm1_pictures_exposure_record(exposure: u32) -> Address32;
    fn xm1_pictures_exposure_goes_on();
    fn xm1_pictures_run_operation(picture: u32, operation: u32);
    fn xm1_pictures_capture_messages(on: u32);
    fn xm1_pictures_event_4(picture: u32);
    fn xm1_pictures_frame_arrived(picture: u32);
    fn xm1_pictures_event_157(picture: u32);
    fn xm1_pictures_event_158(picture: u32);
    fn xm1_pictures_event_159(picture: u32);
    fn xm1_pictures_event_161(picture: u32) -> u32;
    fn xm1_pictures_event_162(picture: u32);
    fn xm1_pictures_event_168(picture: u32);
    fn xm1_pictures_event_175(picture: u32);
    fn xm1_pictures_event_196_may(picture: u32) -> u32;
    fn xm1_pictures_event_196(picture: u32);
    fn xm1_pictures_event_198(picture: u32) -> u32;
    fn xm1_pictures_event_200();
    fn xm1_pictures_event_202(zero: u32);
    fn xm1_pictures_event_208(picture: u32) -> u32;
    fn xm1_pictures_event_209(picture: u32);
}

const DROPPED: u32 = 0x27cc;
const MESSAGE_KIND: Address32 = Address32(0x0158_3fb8);
/// A word of the exposure's record: 0 when the shutter does not close after it.
const CLOSES: ByteOffset = ByteOffset(4);

const NOT_SAVED: u32 = 0x27ac;
const SAVED_LATER: u32 = 0x600;
const FIRST_KEEPS_ORDER: u32 = 0x27a4;
const TOLD_EXPOSURE: u32 = 2;
const PICTURE_ENDS: u32 = 210;
/// Events in pairs, a start and its end.
const PAIRS: [(u32, u32); 4] = [(0, 5), (8, 9), (20, 117), (196, 207)];

const LIGHT: u32 = 11;
const JPEG_OR_RAF: u32 = 13;
const IN_ONE_PASS: u32 = 23;
const TWO_FILES: u32 = 17;
const SMALL_IMAGE: u32 = 30;
const SHARED_STEPS: u32 = 49;

/// Stock's number of the operation that an event begins.
fn operation(event: u32) -> Option<u32> {
    Some(match event {
        20 => 12, 22 => 14, 24 => 13, 26 => 15, 28 => 16, 30 => 17, 32 => 18, 34 => 6, 36 => 19, 38 => 20, 40 => 37, 42 => 21, 44 => 22,
        46 => 10, 48 => 11, 50 => 40, 52 => 41, 56 => 43, 58 => 44, 60 => 45, 62 => 46, 64 => 47, 66 => 48, 68 => 31, 70 => 7, 72 => 38,
        74 => 39, 76 => 23, 78 => 9, 80 => 35, 82 => 34, 84 => 29, 86 => 30, 88 => 33, 90 => 32, 92 => 8, 94 => 36, 96 => 27, 98 => 28,
        100 => 24, 102 => 25, 104 => 26, 106 => 0, 108 => 1, 110 => 2,
        _ => return None,
    })
}
/// The reason with which an event ends a wait.
fn ends_wait(event: u32) -> Option<u32> {
    Some(match event {
        54 => 6,
        132 => 8,
        133 => 9,
        134 => 3,
        135 => 4,
        141 => 10,
        142 => 11,
        _ => return None,
    })
}

impl Picture {
    /// Whether the operation of `event` may begin now, besides the rules' lists.
    fn may_operate(self, event: u32) -> bool {
        match event {
            20 => !self.holds(SHARED_STEPS) || self.holds(IN_ONE_PASS) || self.all_reached(35),
            24 => !self.holds(SHARED_STEPS) || self.all_reached(35),
            28 => !self.holds(SHARED_STEPS) || !self.holds(IN_ONE_PASS) || self.all_reached(21),
            34 | 42 | 50 | 78 | 80 | 82 | 84 | 88 | 98 | 100 | 102 => self.composition_allows(event),
            62 => self.next_is_saved() && (!self.holds(SMALL_IMAGE) || !self.holds(TWO_FILES) || self.reached(71) || self.reached(193)),
            64 | 66 => self.next_is_saved(),
            _ => true,
        }
    }
    /// The picture before this one has begun all its files.
    fn next_is_saved(self) -> bool {
        self.after(1, 0).is_none_or(|other| other.files_begun_all())
    }
    fn has_files(self) -> bool {
        self.word(MULTIPLE_EXPOSURE) != 1 || self.holds(JPEG_OR_RAF)
    }

    /// The end of this exposure. `false` while it is not known whether another one follows.
    fn exposure_ends(self) -> bool {
        const ENDS: u32 = 9;
        let ended = || {
            mark_reached(self.0, ENDS);
            true
        };
        if current() != Some(self) {
            return ended();
        }
        if !all_exposures_begun() {
            return false;
        }
        let light = self.holds(LIGHT);
        if !self.reached(0) || (light && !self.reached(2)) {
            return ended();
        }
        let record = unsafe { xm1_pictures_exposure_record(exposure_of(self)) };
        if unsafe { record.offset(CLOSES).word() } == 0 {
            return ended();
        }
        let (begins, over) = if light { (11, 3) } else { (10, 1) };
        if !self.reached(begins) {
            return false;
        }
        if self.reached(over) {
            one_exposure_more();
            return ended();
        }
        unsafe { xm1_pictures_exposure_goes_on() };
        true
    }

    /// Tells that the exposure begins and ends, once there is room for its picture.
    fn tells_exposure(self) -> bool {
        let class = self.class();
        if class != Class::Composed && !(self.word(NOT_SAVED) == 1 && self.word(SAVED_LATER) == 0) {
            let in_order = || self.word(FIRST_KEEPS_ORDER) != 1 || self.has_room_in_order(1);
            if !self.has_room() || !in_order() {
                return false;
            }
        }
        if (self.holds(26) && !self.reached(201)) || (self.waits_before_exposure() && !self.reached(178)) {
            return false;
        }
        let tell = || [Notice::ExposureBegins, Notice::ExposureEnds].into_iter().for_each(|notice| notice.of_exposure(self, Details::default()));
        match class {
            Class::Composed => {
                let saved = if self.holds(41) { 57 } else { 59 };
                if !self.exposures_begun() || !self.first().is_some_and(|first| first.reached(saved)) {
                    return false;
                }
                self.free_all_made();
                tell();
            }
            Class::Series => {
                if let Some(taken) = first_of_kind(TAKEN) {
                    Notice::ExposureBegins.of_series(taken);
                    Notice::ExposureEnds.of_series(taken);
                    if taken.class() == Class::Single { taken.keep_told(TOLD_EXPOSURE) } else { taken.for_series(|other| other.keep_told(TOLD_EXPOSURE)) }
                }
            }
            Class::Single | Class::Mode44 => tell(),
            Class::Mode29 => {}
        }
        self.keep_told(TOLD_EXPOSURE);
        true
    }

    /// The picture's end, when nothing it began still runs and all it expects has come.
    fn ends(self) -> bool {
        const SAVED: u32 = 186;
        if self.holds(43) {
            let composed = self.composed();
            if composed {
                self.move_on(Step::RoomForMore);
            }
            return composed;
        }
        let saved = |picture: Option<Picture>| picture.is_some_and(|picture| picture.reached(SAVED));
        if self.bracket() != Bracket::None && !saved(current()) {
            return false;
        }
        if current() == Some(self) && !(self.reached(SAVED) && count(0) == 1) {
            return false;
        }
        self.unexpect(PICTURE_ENDS);
        let runs = PAIRS.into_iter().flat_map(|(first, last)| (first..=last).step_by(2)).any(|start| self.reached(start) && !self.reached(start + 1));
        if runs || expects_more(self.0) {
            return false;
        }
        self.move_on(if self.alone_in_series() { Step::SeriesEnded } else { Step::RoomForMore });
        true
    }

    /// Begins `event`. `false` when it has to wait.
    fn begin(self, event: u32) -> bool {
        let class = self.class();
        let picture = self.0;
        // Of an event whose step always begins.
        let done = |()| true;
        if let Some(operation) = operation(event) {
            let may = self.may_operate(event);
            if may {
                unsafe { xm1_pictures_run_operation(picture, operation) };
            }
            return may;
        }
        if let Some(reason) = ends_wait(event) {
            return done(self.end_wait(reason));
        }
        match event {
            0 | 144 | 145 | 147 | 149 | 150 | 154 | 155 | 160 | 163..=166 | 169 | 172..=174 | 176 => false,
            2 => self.composition_allows(2) && done(request_exposure(class, Shutter::Closed)),
            4 => self.composition_allows(4) && self.small_image_ready() && done(unsafe { xm1_pictures_event_4(picture) }),
            6 => (self.reached(179) || self.reached(180)) && done(unsafe { xm1_pictures_capture_messages(0) }),
            7 => done(unsafe { xm1_pictures_capture_messages(1) }),
            8 => self.exposure_ends(),
            146 => done(if class == Class::Composed { Notice::CompositionBegins.of_single(self) }),
            148 => {
                let ready = self.is_last();
                if ready {
                    unsafe { xm1_pictures_frame_arrived(picture) };
                    settle(picture, 6);
                    settle(picture, 7);
                }
                ready
            }
            151 => self.tells_exposure(),
            152 => done(match class {
                Class::Single | Class::Composed => Notice::ExposureOver.of_exposure(self, Details::default()),
                Class::Series => Notice::ExposureOver.of_series(self),
                Class::Mode29 | Class::Mode44 => {}
            }),
            153 if self.has_files() && current() == Some(self) => self.files_begun_all() && done(self.tell_exposed()),
            157 => done(unsafe { xm1_pictures_event_157(picture) }),
            158 => done(unsafe { xm1_pictures_event_158(picture) }),
            159 => done(unsafe { xm1_pictures_event_159(picture) }),
            161 => unsafe { xm1_pictures_event_161(picture) == 1 },
            162 => done(unsafe { xm1_pictures_event_162(picture) }),
            168 => done(unsafe { xm1_pictures_event_168(picture) }),
            170 => done(Notice::SmallImageBegins.of_small_image(self)),
            171 => done(Notice::SmallImageEnds.of_small_image(self)),
            175 => done(unsafe { xm1_pictures_event_175(picture) }),
            177 if self.word(DROPPED) == 0 && self.has_files() && !matches!(class, Class::Mode29 | Class::Mode44) => {
                let encoded = [124, 125, 126].into_iter().any(|event| self.reached(event));
                if encoded && (class != Class::Series || self.has_first_frame()) {
                    self.tell_ended();
                }
                encoded
            }
            178 if self.has_files() => self.files_ended_all() && done(unsafe { xm1_develop_files_ended(picture) }),
            196 => (unsafe { xm1_pictures_event_196_may(picture) } == 1) && done(unsafe { xm1_pictures_event_196(picture) }),
            198 => unsafe { xm1_pictures_event_198(picture) == 1 },
            200 => done(unsafe { xm1_pictures_event_200() }),
            202 => {
                unsafe { MESSAGE_KIND.write_byte(0) };
                done(unsafe { xm1_pictures_event_202(0) })
            }
            208 => unsafe { xm1_pictures_event_208(picture) == 1 },
            209 => done(unsafe { xm1_pictures_event_209(picture) }),
            210 => self.ends(),
            _ => true,
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_pictures_begin_event(picture: u32, event: u32) {
    let own = Picture(picture);
    if !own.begin(event) {
        return postpone(picture, event);
    }
    settle(picture, event);
    if own.is_under_way() {
        unsafe { xm1_pipeline_order_set_conditions(picture) };
    }
}
