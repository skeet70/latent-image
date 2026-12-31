use xm1_develop_settings::settings::{Color, DynamicRange, FilmSimulation, HighlightTone, NoiseReduction, PictureSettings, ShadowTone, Sharpness, Step};
use xm1_raw_conversion::{Changes, ColorSpace, Orientation, Push, Shift, Taken, Temperature, WhiteBalance};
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
