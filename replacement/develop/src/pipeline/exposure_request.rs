//! What development gives the sensor's side for one exposure: a raw frame, a still buffer, the settings and where the record goes.

use super::frame_buffers::{Entry, Shutter, KEEPS_ORDER};
use super::notices::Notice;
use super::picture_order_stock::{mark_reached, picture_record};
use super::pictures::{begun, count, current, first_of_kind, kind_of_exposure, numbered, wanted, Bracket, Class, Picture, Step, DARK_FRAME, MODE, MODE_FAST_SERIES, SERVICE};
use super::shared::{Address32, ByteOffset};

/// The settings of the next exposure, and behind them the block for the correction's parameters.
const SETTINGS: Address32 = Address32(0x0159_5b30);
const PARAMETERS: Address32 = Address32(0x0159_5b88);
/// What the second pass over the frame reads: two tables, the frame's time and the still buffer.
const TABLES: Address32 = Address32(0x0159_5bd0);
const SECOND_TABLE: ByteOffset = ByteOffset(0xb20);
const TABLES_WORD: Address32 = Address32(0x0159_5b78);
const SECOND_TABLE_WORD: Address32 = Address32(0x0159_5b7c);
const TIME_WORD: Address32 = Address32(0x0159_5b80);
const STILL_BUFFER_WORD: Address32 = Address32(0x0159_5b84);
const RECTANGLE: Address32 = Address32(0x0159_6708);

/// The small image that is made from the frame while it comes in: width, half the height, stride, address and size.
const SMALL_IMAGE: [Address32; 5] = [Address32(0x0159_672c), Address32(0x0159_6730), Address32(0x0159_6734), Address32(0x0159_6738), Address32(0x0159_673c)];
const SMALL_IMAGE_PLACE: Address32 = Address32(0x0158_3e78);
const SMALL_IMAGE_REQUEST: Address32 = Address32(0x0159_6718);
const SMALL_IMAGE_WORDS: [Address32; 2] = [Address32(0x015a_db70), Address32(0x015a_db74)];

/// Which exposures the levels are kept for, and where each lies.
const LEVELS_OF: Address32 = Address32(0x015a_db54);
const LEVELS: Address32 = Address32(0x015a_db64);
const LEVELS_KEPT: u32 = 3;
const DARK_FRAME_RUNS: Address32 = Address32(0x015a_d540);
const FIXED_PATTERN_OFF: Address32 = Address32(0x0159_4c54);

/// The exposure's own number, by which the sensor's side keeps its blocks.
const EXPOSURE: ByteOffset = ByteOffset(0x1f0);
const COLOUR: u32 = 0x6c0;

const EXPOSURE_OVER: u32 = 1;
const DARK_FRAME_OVER: u32 = 3;
/// The face search of the picture at the last of these places stops.
const PICTURES_WITH_FACES: u32 = 4;

const BEGUN: u32 = 0;
const DARK_FRAME_BEGUN: u32 = 2;

/// Stock's clock for the frame is this constant.
const TIME: u32 = 0x5fec_35c0;

/// Told about each step of the exposure by the sensor's side.
const STEPS: Address32 = Address32(0x00e7_f9ec);

unsafe extern "C" {
    fn xm1_pictures_prepare_exposure(class: Class);
    fn xm1_pictures_stop_faces(picture: u32);
    fn xm1_pictures_exposure_settings(state: Address32, first: Entry, second: Entry, settings: Address32, parameters: Address32);
    fn xm1_pictures_exposure_time_block(exposure: u32) -> Address32;
    fn xm1_pictures_default_rectangle(rectangle: Address32);
    fn xm1_pictures_exposure_sensitivity(picture: u32);
    fn xm1_pictures_exposure_record(exposure: u32) -> Address32;
    fn xm1_pictures_record_number(record: Address32, number: u32);
    fn xm1_pictures_record_closes(record: Address32, closes: u32);
    fn xm1_pictures_record_levels(record: Address32, number: u32);
    fn xm1_pictures_exposure_levels(exposure: u32) -> u32;
    fn xm1_pictures_small_image_take(kind: u32) -> u32;
    fn xm1_pictures_small_image_at(kind: u32, place: u32) -> Address32;
    fn xm1_pictures_exposure_block_a(exposure: u32) -> u32;
    fn xm1_pictures_exposure_block_b(exposure: u32) -> u32;
    fn xm1_pictures_exposure_block_c(exposure: u32) -> u32;
    fn xm1_pictures_exposure_block_d(exposure: u32) -> u32;
    fn xm1_pictures_exposure_block_e(exposure: u32) -> u32;
    fn xm1_pipeline_image_conversion_selection(colour: u32) -> u32;
    fn xm1_pictures_start_exposure(
        steps: Address32, outputs: u32, readout: Readout, settings: Address32, block_a: u32, levels: Address32, block_b: u32, block_c: u32, block_d: u32, zero: u32,
        block_e: u32, parameters: Address32, small_image: Address32, colour: u32, record: Address32,
    );
}

#[derive(Clone, Copy)]
#[repr(u32)]
enum Readout {
    Light = 0,
    /// A dark frame follows.
    LastLight = 2,
    Dark = 3,
}

/// What the sensor's side makes of the frame while it comes in.
struct Outputs(u32);
impl Outputs {
    const FRAME: u32 = 1;
    const SMALL_IMAGE: u32 = 0x20;
    const FIRST: u32 = 0x40;
    const FIXED_PATTERN: u32 = 0x200;
    const LEVELS: u32 = 0x18e;
    const LEVELS_AGAIN: u32 = 0x80;

    fn of(picture: Picture, class: Class, shutter: Shutter) -> Self {
        let light = shutter == Shutter::Open;
        let first = begun() == 1;
        let frame = match (light, first) {
            (false, _) => if picture.word(DARK_FRAME) == 2 { Self::FRAME } else { 0 },
            (true, true) if unsafe { SERVICE[0].byte() } != 1 => Self::FRAME | Self::FIRST,
            _ => Self::FRAME,
        };
        let pattern = light && matches!(class, Class::Single | Class::Composed) && unsafe { FIXED_PATTERN_OFF.byte() } != 1;
        let small = light && class != Class::Mode29;
        let levels = match class {
            Class::Composed if light && picture.base() != Some(picture) => 0,
            Class::Mode29 if !first => Self::LEVELS_AGAIN,
            Class::Series if !first && ((picture.bracket() != Bracket::None) || picture.word(MODE) != MODE_FAST_SERIES) => Self::LEVELS_AGAIN,
            _ => Self::LEVELS,
        };
        Self(frame | if pattern { Self::FIXED_PATTERN } else { 0 } | if small { Self::SMALL_IMAGE } else { 0 } | levels)
    }
}

pub(super) fn exposure_of(picture: Picture) -> u32 {
    unsafe { picture_record(picture.0).offset(EXPOSURE).word() }
}

fn write_settings(picture: Picture, exposure: u32, frame: Entry) {
    unsafe {
        xm1_pictures_exposure_settings(picture.at(0), frame, frame, SETTINGS, PARAMETERS);
        let time = xm1_pictures_exposure_time_block(exposure);
        time.write_word(TIME);
    }
}

/// The shutter stays closed between the exposures of a composition or a series, but for a bracket.
fn number_record(picture: Picture, class: Class, record: Address32) {
    let more = matches!(class, Class::Series | Class::Composed) && picture.bracket() != Bracket::OneExposure && begun() < wanted();
    unsafe {
        xm1_pictures_record_number(record, begun().min(255));
        xm1_pictures_record_closes(record, more.into());
    }
}

fn keep_levels(picture: Picture, exposure: u32, record: Address32) {
    for at in 0..LEVELS_KEPT {
        let field = |base: Address32| base.offset(ByteOffset(4 * at));
        let source = unsafe { field(LEVELS_OF).word() };
        let levels = if source == 0 {
            0
        } else {
            let own = (picture.bracket() != Bracket::None) || picture.word(MODE) == MODE_FAST_SERIES;
            unsafe { xm1_pictures_exposure_levels(if own { source } else { exposure }) }
        };
        unsafe { field(LEVELS).write_word(levels) };
        if source != 0 {
            unsafe { xm1_pictures_record_levels(record, at + 1) };
        }
    }
    if picture.bracket() == Bracket::OneExposure {
        unsafe { xm1_pictures_record_levels(record, 1) };
    }
}

fn place_small_image(picture: Picture) {
    if picture.is_plain_series() {
        let entry = unsafe {
            let place = xm1_pictures_small_image_take(0);
            SMALL_IMAGE_PLACE.write_word(place);
            xm1_pictures_small_image_at(0, place)
        };
        let field = |at| unsafe { entry.offset(ByteOffset(at)).word() };
        let (width, height, stride) = (field(20), field(16), field(12));
        for (word, value) in SMALL_IMAGE.into_iter().zip([width, height >> 1, stride, field(4), stride.wrapping_mul(width)]) {
            unsafe { word.write_word(value) };
        }
    } else {
        for word in &SMALL_IMAGE[3..] {
            unsafe { word.write_word(0) };
        }
    }
    unsafe {
        SMALL_IMAGE_WORDS[0].write_word(SMALL_IMAGE_REQUEST.0);
        SMALL_IMAGE_WORDS[1].write_word(SMALL_IMAGE_REQUEST.0 + 20);
    }
}

pub(super) fn request_exposure(class: Class, shutter: Shutter) {
    let Some(mut picture) = first_of_kind(kind_of_exposure()) else { return };
    let light = shutter == Shutter::Open;
    if !light && picture.class() == Class::Composed {
        let Some(base) = picture.base() else { return };
        picture = base;
    }
    let exposure = exposure_of(picture);
    let frame = picture.take_frame(class, shutter);
    let still_buffer = picture.take_still_buffer(class, shutter);
    picture.take_request_block();
    if let Some(frame) = frame.filter(|_| light || picture.word(DARK_FRAME) == 2) {
        write_settings(picture, exposure, frame);
    }
    unsafe {
        if light {
            TABLES_WORD.write_word(TABLES.0);
            TIME_WORD.write_word(xm1_pictures_exposure_time_block(exposure).word());
            STILL_BUFFER_WORD.write_word(still_buffer);
        }
        SECOND_TABLE_WORD.write_word(if light { TABLES.offset(SECOND_TABLE).0 } else { 0 });
        xm1_pictures_default_rectangle(RECTANGLE);
        if matches!(class, Class::Series | Class::Composed | Class::Mode29) {
            xm1_pictures_exposure_sensitivity(picture.0);
        }
    }
    let outputs = Outputs::of(picture, class, shutter);
    let dark_follows = || class == Class::Composed && begun() == wanted() && picture.base().is_some_and(|base| base.word(DARK_FRAME) != 0);
    let readout = if !light { Readout::Dark } else if dark_follows() { Readout::LastLight } else { Readout::Light };
    unsafe { DARK_FRAME_RUNS.write_word((!light).into()) };
    let record = unsafe { xm1_pictures_exposure_record(exposure) };
    number_record(picture, class, record);
    keep_levels(picture, exposure, record);
    if outputs.0 & Outputs::SMALL_IMAGE != 0 {
        place_small_image(picture);
    }
    unsafe {
        let blocks = [
            xm1_pictures_exposure_block_a(exposure), xm1_pictures_exposure_block_b(exposure), xm1_pictures_exposure_block_c(exposure),
            xm1_pictures_exposure_block_d(exposure), xm1_pictures_exposure_block_e(exposure),
        ];
        let colour = xm1_pipeline_image_conversion_selection(picture.at(COLOUR).byte().into());
        xm1_pictures_start_exposure(
            STEPS, outputs.0, readout, SETTINGS, blocks[0], LEVELS, blocks[1], blocks[2], blocks[3], 0, blocks[4], PARAMETERS, SMALL_IMAGE_WORDS[0], colour, record,
        );
    }
    match class {
        Class::Series | Class::Composed if light => Notice::SeriesExposureRequested.of_series(picture),
        Class::Mode29 if light => Notice::SeriesExposureRequested.of_mode_29(picture),
        Class::Series | Class::Composed | Class::Mode29 => {}
        _ => if light { Notice::ExposureRequested } else { Notice::DarkFrameRequested }.of_single(picture),
    }
    mark_reached(picture.0, if light { BEGUN } else { DARK_FRAME_BEGUN });
}

impl Picture {
    /// The next exposure of what is being taken, once this picture leaves room for it.
    pub(super) fn next_exposure(self) -> Option<()> {
        const NO_PLACE: u32 = u32::MAX;
        let class = self.class();
        if begun() >= wanted() {
            return None;
        }
        if class != Class::Composed && !current().is_some_and(Picture::drive_3_or_7) {
            self.has_room().then_some(())?;
        } else if self.word(KEEPS_ORDER) == 1 {
            self.has_room_in_order(begun() + 1).then_some(())?;
        }
        if self.is_plain_series() && unsafe { SMALL_IMAGE_PLACE.word() } != NO_PLACE {
            return None;
        }
        let over = if class != Class::Composed && self.holds(11) { DARK_FRAME_OVER } else { EXPOSURE_OVER };
        let needed = [Some(over), self.holds(25).then_some(5), self.reached(198).then_some(199)];
        needed.into_iter().flatten().all(|event| self.reached(event)).then_some(())?;
        if self.drive_3_or_7() && !self.has_room() {
            let last = self.last()?;
            last.reached(35).then_some(())?;
            last.move_on(Step::RoomForMore);
        }
        unsafe { xm1_pictures_prepare_exposure(class) };
        request_exposure(class, Shutter::Open);
        if let Some(current) = current() {
            current.move_on(Step::ExposureRequested);
        }
        if count(0) >= PICTURES_WITH_FACES {
            if let Some(oldest) = numbered(PICTURES_WITH_FACES - 1, 0) {
                unsafe { xm1_pictures_stop_faces(oldest.0) };
            }
        }
        Some(())
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_pictures_next_exposure(picture: u32) -> u32 {
    Picture(picture).next_exposure().is_some().into()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_pictures_request_exposure(class: u32, kind: u32) {
    if let Some(class) = Class::parse(class) {
        request_exposure(class, Shutter::parse(kind));
    }
}
