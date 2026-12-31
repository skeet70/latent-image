use xm1_develop_settings::settings::{Color, DynamicRange, FilmSimulation, HighlightTone, NoiseReduction, PictureSettings, ShadowTone, Sharpness, Step};
use xm1_raw_conversion::{picture::{self, Unknown}, Changes, ColorSpace, Orientation, Push, Shift, Taken, Temperature, WhiteBalance};
use xm1_raw_file::RECORD_BYTES;

const TAKEN: Taken = Taken { orientation: Orientation::Level, dates: [[0; 20]; 2] };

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
fn a_record_of_another_firmware_names_what_is_unknown() {
    // 13 is the Classic Chrome of a changed firmware.
    for (at, value) in [(0x508, 13), (0x524, 5), (0x4bc, 26)] {
        let mut record = plain();
        record[at] = value;
        let read = picture::settings(&record).map(drop).and_then(|()| picture::shot(&record).map(drop));
        assert_eq!(read, Err(Unknown(at)));
    }
}

#[test]
fn more_faces_than_the_record_holds_are_refused() {
    let mut record = plain();
    record[0x1b74] = 255;
    assert_eq!(picture::shot(&record).map(drop), Err(Unknown(0x1b74)));
}
