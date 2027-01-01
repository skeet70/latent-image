//! What happens when an exposure's frame is in memory: which small image and which faces are shown, and whether faces are searched.

use super::exposure_request::exposure_of;
use super::notices::{Details, Notice};
use super::picture_order_stock::{mark_reached, picture_record};
use super::pictures::{Bracket, Class, Picture, BASE_FRAME, FACE_DETECTION, MODE, MODE_FAST_SERIES, MULTIPLE_EXPOSURE, TAKEN};
use super::shared::{Address32, ByteOffset};

/// Up to ten faces: their count, two words, then 184 bytes each.
#[derive(Clone, Copy)]
struct Faces(Address32);
const FACES_WORDS: usize = 0x740 / 4;
const FACE_BYTES: u32 = 184;
const MOST_FACES: u32 = 10;
/// By the exposure, in the sensor's coordinates.
const FOUND: Faces = Faces(Address32(0x0158_3730));
const FOUND_BY_US: Address32 = Address32(0x0158_3e70);
const SCRATCH: Faces = Faces(Address32(0x015a_e390));
/// On the screen, for a single picture or a composed one.
const SHOWN: Faces = Faces(Address32(0x015a_ead0));
const SHOWN_IN_SERIES: Faces = Faces(Address32(0x015a_dc50));

const DETECTOR: Address32 = Address32(0x0157_c458);
const DETECTOR_FACES: Faces = Faces(Address32(0x0157_c478));
const DETECTOR_STEP: Address32 = Address32(0x0157_cbb8);
const DETECTOR_PICTURE: Address32 = Address32(0x0157_cbec);
#[derive(Clone, Copy)]
#[repr(u32)]
enum Search {
    None = 0,
    FromFaces = 1,
    Whole = 25,
}

/// The small image on the screen and the one of the exposure that follows it, -1 for none.
const SMALL_SHOWN: Address32 = Address32(0x0158_3e74);
const SMALL_NEXT: Address32 = Address32(0x0158_3e78);
const NO_PLACE: u32 = u32::MAX;
const SMALL_IMAGE_WORDS: usize = 7;

const LEVELS_OF: [Address32; 3] = [Address32(0x015a_db54), Address32(0x015a_db58), Address32(0x015a_db5c)];

const ASPECT: u32 = 0x4f0;
const RED_EYE: u32 = 0x578;
const SEARCHES: u32 = 0x5a8;
const PROFILE: u32 = 0x644;
const OWN_FACES: u32 = 0x74c;
const FACES_KEPT: u32 = 0x2760;
/// Each of them, set to 1, wants the levels at once.
const LEVELS_AT_ONCE: [u32; 3] = [0x2770, 0x2774, 0x277c];
const FACE_CHOSEN: u32 = 0x309c;
const SHOWS_NEXT: u32 = 0x322c;
const MODE_TWO_IMAGES: u32 = 0x1e;

const SEARCHED: ByteOffset = ByteOffset(0x394);
const TOLD: ByteOffset = ByteOffset(0x380);
const TOLD_ARRIVED: u32 = 1;
const LEVELS_READY: ByteOffset = ByteOffset(0x68);
const ARRIVED_IN_BRACKET: u32 = 148;
const FACES_FROM_PICTURE: u32 = 0xa015;
/// The profile and aspect of the screen.
const SCREEN: (u32, u32) = (4, 0);

unsafe extern "C" {
    fn xm1_buffers_configuration_byte(key: u32) -> u32;
    fn xm1_develop_lookup_width(profile: u32, aspect: u32) -> u32;
    fn xm1_develop_lookup_height(profile: u32, aspect: u32) -> u32;
    fn xm1_develop_fit_aspect(width: u32, height: u32, aspect: u32, fit: *mut Fit);
    fn xm1_pipeline_image_normalize_faces(state: Address32, faces: Address32);
    fn xm1_pictures_detector_reset(detector: Address32);
    fn xm1_pictures_detector_run(detector: Address32, zero: u32, area: *mut Area, faces: Address32);
    fn xm1_pictures_detector_wanted(picture: u32) -> u32;
    fn xm1_pictures_live_detector_stop();
    fn xm1_pictures_profile_in_use(profile: u32);
    fn xm1_pictures_small_image_give_back(kind: u32, place: u32);
    fn xm1_pictures_small_image_at(kind: u32, place: u32) -> Address32;
    fn xm1_pictures_review_decide(kind: u32, picture: u32);
    fn xm1_pictures_exposure_record(exposure: u32) -> Address32;
    fn xm1_pictures_exposure_block_e(exposure: u32) -> u32;
    fn xm1_pictures_sensor_faces(faces: Address32, found: u32);
}
/// Where the sensor's side keeps its faces in the exposure's last block.
const SENSOR_FACES: u32 = 0x414;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Fit {
    width: u32,
    height: u32,
    top: u32,
    bottom: u32,
    left: u32,
    right: u32,
}
/// Two columns, then two rows.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Area([u32; 4]);

/// From the picture's coordinates to the screen's, with its borders.
struct Screen {
    from: (u32, u32),
    to: (u32, u32),
    left: u32,
    top: u32,
}

fn size(profile: u32, aspect: u32) -> (u32, u32) {
    unsafe { (xm1_develop_lookup_width(profile, aspect), xm1_develop_lookup_height(profile, aspect)) }
}
fn quotient(numerator: u32, denominator: u32) -> u32 {
    numerator.checked_div(denominator).unwrap_or(0)
}

impl Screen {
    fn of(picture: Picture) -> Self {
        let aspect = picture.word(ASPECT);
        let from = size(picture.word(PROFILE), aspect);
        let (width, height) = size(SCREEN.0, SCREEN.1);
        let (mut screen, mut image) = (Fit::default(), Fit::default());
        unsafe {
            xm1_develop_fit_aspect(width, height, 1, &mut screen);
            xm1_develop_fit_aspect(width, 2 * width / 3, aspect, &mut image);
        }
        let (left, top) = (screen.left + image.left, screen.top + image.top);
        Self { from, to: (width - (left + screen.right + image.right), height - (top + screen.bottom + image.bottom)), left, top }
    }
    fn column(&self, value: u32) -> u32 {
        quotient(value.wrapping_mul(self.to.0), self.from.0).wrapping_add(self.left)
    }
    fn row(&self, value: u32) -> u32 {
        quotient(value.wrapping_mul(self.to.1), self.from.1).wrapping_add(self.top)
    }
    fn area(&self, Area([left, right, top, bottom]): Area) -> Area {
        Area([self.column(left), self.column(right), self.row(top), self.row(bottom)])
    }
}

impl Faces {
    fn count(self) -> u32 {
        unsafe { self.0.word() }
    }
    fn clear(self) {
        for at in 0..FACES_WORDS as u32 {
            unsafe { self.0.offset(ByteOffset(4 * at)).write_word(0) };
        }
    }
    fn copy_from(self, from: Address32) {
        for at in (0..FACES_WORDS as u32).map(|at| ByteOffset(4 * at)) {
            unsafe { self.0.offset(at).write_word(from.offset(at).word()) };
        }
    }
    fn field(self, face: u32, at: u32) -> Address32 {
        self.0.offset(ByteOffset(face * FACE_BYTES + at))
    }
    fn onto(self, screen: &Screen) {
        for face in 0..self.count().min(MOST_FACES) {
            for (at, column) in [(12, true), (16, true), (20, false), (24, false)] {
                let place = self.field(face, at);
                unsafe { place.write_word(if column { screen.column(place.word()) } else { screen.row(place.word()) }) };
            }
        }
    }
    /// The picture's own faces, moved to where its crop puts them.
    fn of_picture(self, picture: Picture) {
        self.copy_from(picture.at(OWN_FACES));
        unsafe { xm1_pipeline_image_normalize_faces(picture.at(0), self.0) };
    }
}

fn chosen_face(picture: Picture) -> bool {
    let faces = Faces(picture.at(OWN_FACES));
    (0..faces.count().min(MOST_FACES)).any(|face| unsafe { faces.field(face, 0x90).word() } == 1)
}

fn small_image(place: Address32) -> Option<Address32> {
    let image = unsafe { xm1_pictures_small_image_at(0, place.word()) };
    (image.0 != 0).then_some(image)
}
/// The image of the exposure before gives way to this one's.
fn next_small_image() {
    unsafe {
        if SMALL_SHOWN.word() != NO_PLACE {
            xm1_pictures_small_image_give_back(0, SMALL_SHOWN.word());
            SMALL_SHOWN.write_word(NO_PLACE);
        }
        if SMALL_NEXT.word() != NO_PLACE {
            SMALL_SHOWN.write_word(SMALL_NEXT.word());
            SMALL_NEXT.write_word(NO_PLACE);
        }
    }
}
fn shown_small_image(picture: Picture, class: Class) -> Option<Address32> {
    let shown = match class {
        Class::Single if picture.word(MODE) == MODE_TWO_IMAGES => {
            return small_image(if picture.word(SHOWS_NEXT) == 1 { SMALL_NEXT } else { SMALL_SHOWN });
        }
        Class::Single => picture.word(MULTIPLE_EXPOSURE) != 1 && picture.needs_small_image(),
        Class::Composed => picture.word(BASE_FRAME) == 1,
        Class::Mode29 => false,
        Class::Series | Class::Mode44 => true,
    };
    if shown { small_image(SMALL_SHOWN) } else { None }
}

fn find_faces(picture: Picture, exposure: u32) {
    let from_picture = unsafe { xm1_buffers_configuration_byte(FACES_FROM_PICTURE) } != 0;
    if from_picture {
        SCRATCH.of_picture(picture);
        FOUND.copy_from(SCRATCH.0);
    } else {
        unsafe { xm1_pictures_sensor_faces(FOUND.0, xm1_pictures_exposure_block_e(exposure).wrapping_add(SENSOR_FACES)) };
    }
    unsafe { FOUND_BY_US.write_word(from_picture.into()) };
}

fn search(kind: Search) -> Area {
    let mut area = Area::default();
    unsafe {
        DETECTOR.write_word(kind as u32);
        if matches!(kind, Search::FromFaces) {
            DETECTOR_STEP.write_word(0);
        }
        DETECTOR_FACES.copy_from(FOUND.0);
        xm1_pictures_detector_run(DETECTOR, 0, &mut area, DETECTOR_FACES.0);
    }
    area
}

fn tell_of_picture(picture: Picture, class: Class, screen: &Screen, details: Details) {
    SHOWN.copy_from(FOUND.0);
    if unsafe { FOUND_BY_US.word() } == 1 {
        SHOWN.onto(screen);
    }
    if class == Class::Composed && picture.word(BASE_FRAME) == 0 {
        SHOWN.clear();
    }
    let area = if unsafe { xm1_pictures_detector_wanted(picture.0) } == 1 {
        search(Search::Whole)
    } else if picture.review() != REVIEW_FACES {
        Area::default()
    } else if FOUND.count() == 0 || picture.word(FACE_DETECTION) != 1 {
        unsafe { SHOWN.0.write_word(0) };
        search(Search::None)
    } else {
        search(Search::FromFaces)
    };
    let area = screen.area(area);
    Notice::FrameArrived.of_exposure(picture, Details { faces: SHOWN.0.0, area: (&raw const area) as u32, ..details });
}

fn tell_of_series(picture: Picture, small_image: Option<Address32>, details: Details) {
    let mut copy = [0; SMALL_IMAGE_WORDS];
    if let Some(image) = small_image {
        for (at, word) in (0..).zip(&mut copy) {
            *word = unsafe { image.offset(ByteOffset(4 * at)).word() };
        }
    }
    SHOWN_IN_SERIES.of_picture(picture);
    Notice::FrameArrived.of_series_with(picture, Details { small_image: (&raw const copy) as u32, faces: SHOWN_IN_SERIES.0.0, ..details });
}

const REVIEW_FACES: u32 = 0x98;
const REVIEW_LEVELS: u32 = 0x97;

fn arrived(picture: Picture) {
    let class = picture.class();
    let exposure = exposure_of(picture);
    let record = picture_record(picture.0);
    let single = class == Class::Single;
    let fast = picture.word(MODE) == MODE_FAST_SERIES;
    let screen = Screen::of(picture);
    unsafe {
        xm1_pictures_detector_reset(DETECTOR);
        DETECTOR_PICTURE.write_word(picture.at(0).0);
        if picture.word(FACE_DETECTION) == 0 && if fast { picture.0 as i32 > 0 } else { single } {
            xm1_pictures_live_detector_stop();
        }
        xm1_pictures_profile_in_use(picture.word(PROFILE));
    }
    if picture.word(MULTIPLE_EXPOSURE) != 1 {
        next_small_image();
    }
    let small_image = shown_small_image(picture, class);
    unsafe { xm1_pictures_review_decide(0, picture.0) };
    let detects = unsafe { xm1_pictures_detector_wanted(picture.0) } == 1;
    unsafe {
        if detects {
            record.offset(SEARCHED).write_word(1);
        }
        picture.at(SEARCHES).write_word(detects.into());
    }
    let review = picture.review();
    if single {
        for word in LEVELS_OF {
            unsafe { word.write_word(0) };
        }
        let at_once = LEVELS_AT_ONCE.iter().any(|&field| picture.word(field) == 1) || picture.word(MULTIPLE_EXPOSURE) == 1;
        if at_once || matches!(review, REVIEW_LEVELS | REVIEW_FACES) {
            let levels = unsafe { xm1_pictures_exposure_record(exposure) };
            let ready = unsafe { levels.offset(LEVELS_READY).word() };
            if ready != 0 {
                let ready: unsafe extern "C" fn(Address32) = unsafe { core::mem::transmute(ready as usize) };
                unsafe { ready(levels) };
            }
        }
    }
    let red_eye = single && picture.word(RED_EYE) == 1 && matches!(review, 0x81 | 0x96);
    unsafe { picture.at(FACES_KEPT).write_word((!red_eye).into()) };
    if class != Class::Series && chosen_face(picture) {
        unsafe { picture.at(FACE_CHOSEN).write_word(1) };
    }
    find_faces(picture, exposure);
    let details = Details { small_image: small_image.map_or(0, |image| image.0), detects, ..Details::default() };
    match class {
        Class::Single | Class::Composed => tell_of_picture(picture, class, &screen, details),
        Class::Series => tell_of_series(picture, small_image, details),
        Class::Mode29 => Notice::FrameArrived.of_mode_29(picture),
        Class::Mode44 => {}
    }
    unsafe { record.offset(TOLD).write_word(record.offset(TOLD).word() | TOLD_ARRIVED) };
    if picture.bracket() == Bracket::OneExposure {
        mark_series(picture, ARRIVED_IN_BRACKET);
    }
}

pub(super) fn mark_series(picture: Picture, event: u32) {
    if picture.class() == Class::Single {
        return mark_reached(picture.0, event);
    }
    let last = picture.last();
    for back in 0..picture.series_length() {
        if let Some(other) = last.and_then(|last| last.before(back, TAKEN)) {
            mark_reached(other.0, event);
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_pictures_frame_arrived(picture: u32) {
    arrived(Picture(picture));
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_pictures_mark_series(picture: u32, event: u32) {
    mark_series(Picture(picture), event);
}
