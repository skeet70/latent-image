use xm1_develop_settings::settings::{Color, DynamicRange, FilmSimulation, HighlightTone, NoiseReduction, PictureSettings, ShadowTone, Sharpness, Step};
use xm1_raw_conversion::{begin::{Callbacks, Conversion, Order, Station, Stopped}, frame::{Places, FRAME_BYTES}, picture::{self, Unknown}, Changes, ColorSpace, Push, Shift, Temperature, WhiteBalance};
use xm1_raw_file::{taken::{Hundredths, Orientation, Taken}, Saved, RECORD_BYTES, TAG_BLOCK_BYTES};
use xm1_record_pool::{KernelError, Machine, RecordSlot, Semaphore};

const TAKEN: Taken = Taken { orientation: Orientation::Level, dates: [[0; 20]; 2], largest_aperture: Hundredths(430), stabilized: false, rating: 0 };

fn with(white_balance: WhiteBalance) -> Changes {
    Changes {
        push: Push::NONE,
        settings: PictureSettings {
            film: FilmSimulation::Provia, dynamic_range: DynamicRange::Percent100, highlight: HighlightTone(Step::Zero), shadow: ShadowTone(Step::Zero),
            color: Color(Step::Zero), sharpness: Sharpness(Step::Zero), noise_reduction: NoiseReduction(Step::Zero),
        },
        white_balance,
        shift: [Shift::NONE; 2],
        color_space: ColorSpace::Srgb,
    }
}

#[test]
fn a_white_balance_takes_the_gains_that_the_raw_file_holds_for_it() {
    let kelvin = Temperature::new(10_000).unwrap();
    for (balance, kept) in [(WhiteBalance::Auto, 0x71c), (WhiteBalance::Daylight, 0x1894), (WhiteBalance::Custom, 0x18b8), (WhiteBalance::Temperature(kelvin), 0x1978)] {
        let mut record = [0; RECORD_BYTES];
        record[kept..kept + 6].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
        with(balance).apply(&TAKEN, &mut record);
        assert_eq!(record[0x2224..0x222a], [1, 2, 3, 4, 5, 6], "{balance:?}");
    }
}

#[test]
fn values_outside_the_menu_do_not_exist() {
    assert_eq!(Temperature::new(5001), None);
    assert_eq!((Push::new(-4), Push::new(10)), (None, None));
    assert_eq!((Shift::new(-10), Shift::new(10)), (None, None));
    assert!(Push::new(-3).is_some() && Push::new(9).is_some() && Shift::new(-9).is_some() && Shift::new(9).is_some());
}

/// A record that says ISO AUTO, a range of 100 percent and stock's plain settings.
fn plain() -> [u8; RECORD_BYTES] {
    let mut record = [0; RECORD_BYTES];
    with(WhiteBalance::Auto).apply(&TAKEN, &mut record);
    record
}

#[test]
fn the_settings_laid_over_a_record_are_read_from_it() {
    let mut changes = with(WhiteBalance::Daylight);
    changes.settings.film = FilmSimulation::ProNegHigh;
    changes.settings.dynamic_range = DynamicRange::Percent400;
    changes.settings.highlight = HighlightTone(Step::Plus2);
    changes.settings.color = Color(Step::Minus1);
    let mut record = plain();
    changes.apply(&TAKEN, &mut record);
    assert_eq!(picture::settings(&record), Ok(changes.settings));
    assert_eq!(picture::shot(&record).unwrap().light.0, 5);
}

#[test]
fn what_has_no_counterpart_in_our_development_is_refused_with_its_place() {
    // The Classic Chrome of a changed firmware, a picture made of several exposures and an effect among them.
    for (at, value) in [(0x508, 13), (0x524, 5), (0x4bc, 26), (0x4b4, 0x19), (0x530, 1)] {
        let mut record = plain();
        record[at] = value;
        let read = picture::settings(&record).map(drop).and_then(|()| picture::shot(&record).map(drop));
        assert_eq!(read, Err(Unknown(at)));
    }
}

#[test]
fn a_conversion_carries_the_push_and_the_block_of_the_file() {
    let mut changes = with(WhiteBalance::Auto);
    changes.push = Push::new(-2).unwrap();
    let mut record = plain();
    changes.apply(&TAKEN, &mut record);
    let conversion = picture::conversion(&record, &[7; 57]).unwrap();
    assert_eq!((conversion.push, conversion.block), (-2, [7; 57]));
    record[0x1d3c..0x1d40].copy_from_slice(&10u32.to_le_bytes());
    assert_eq!(picture::conversion(&record, &[7; 57]), Err(Unknown(0x1d3c)));
}

#[test]
fn more_faces_than_the_record_holds_are_refused() {
    let mut record = plain();
    record[0x1b74] = 255;
    assert_eq!(picture::shot(&record).map(drop), Err(Unknown(0x1b74)));
}

/// A camera on which nothing may be touched.
struct Untouched;
impl Machine for Untouched {
    fn word(&self, _: u32) -> u32 { unreachable!() }
    fn half(&self, _: u32) -> u16 { unreachable!() }
    fn put_word(&mut self, _: u32, _: u32) { unreachable!() }
    fn put_half(&mut self, _: u32, _: u16) { unreachable!() }
    fn clear(&mut self, _: u32, _: u32) { unreachable!() }
    fn make(&mut self, _: Semaphore, _: u16) -> Result<(), KernelError> { unreachable!() }
    fn remove(&mut self, _: Semaphore) -> Result<(), KernelError> { unreachable!() }
}
impl Station for Untouched {
    fn write_back_cache(&mut self) { unreachable!() }
    fn lock(&mut self) { unreachable!() }
    fn unlock(&mut self) { unreachable!() }
    fn take_record_slot(&mut self) -> Result<RecordSlot, KernelError> { unreachable!() }
    fn open_raw_frame(&mut self, _: u32) -> Result<(), KernelError> { unreachable!() }
    fn store_record(&mut self, _: u32, _: &[u8; FRAME_BYTES]) { unreachable!() }
    fn post(&mut self, _: &Order) { unreachable!() }
}

#[test]
fn a_file_that_cannot_be_developed_leaves_the_camera_as_it_is() {
    // The frame's packing, its lines and its pixels, and the dial's position, by their places in the file's block.
    for (at, value, unknown) in [(0x78, 1, 0x49c), (4, 3289, 0x428), (8, 5122, 0x428), (0x90, 0x19, 0x4b4)] {
        let mut block = Vec::from(10u32.to_be_bytes());
        for (tag, length) in [(0x100u16, 4u16), (0x110, 4), (0x111, 4), (0x112, 4), (0x113, 4), (0x130, 4), (0x131, 36), (0x141, 4), (0x9650, 4), (0xc000, 21_952)] {
            block.extend(tag.to_be_bytes());
            block.extend(length.to_be_bytes());
            block.resize(block.len() + usize::from(length), 0);
        }
        let start = TAG_BLOCK_BYTES - 21_952;
        block[start + 3] = 1;
        for (at, word) in [(0x2f0 + 0x1298, 0x23a8), (4, 3288), (8, 4952), (0x78, 0x11), (at, value)] {
            block[start + 4 + at..][..4].copy_from_slice(&u32::to_le_bytes(word));
        }
        let conversion = Conversion {
            saved: Saved::find(block[..].try_into().unwrap()).unwrap(), changes: with(WhiteBalance::Auto), taken: TAKEN, at: [0; 20],
            places: Places { raw_frame: 0, coefficient_block: 0x200, workspace: 0, matching: 0 }, answer: 0, callbacks: Callbacks { stepped: 0, finished: 0 },
        };
        assert_eq!(conversion.begin(&mut Untouched, &mut [0; FRAME_BYTES]), Err(Stopped::Unknown(Unknown(unknown))));
    }
}
