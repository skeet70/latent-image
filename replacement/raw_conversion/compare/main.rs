//! `raw-conversion-compare MEMORY SEED [CHECK=COUNT ...]`: the changed settings over a record, by stock and by ours.
//!
//! Stock's page turns the menu's choices into thirteen words, `0x12546a8`, and `0xebf880` lays them over the record. Both run here.

use std::process::ExitCode;

use stock_compare::{Check, Random, Stock};
use xm1_develop_settings::settings::{Color, DynamicRange, FilmSimulation, HighlightTone, NoiseReduction, PictureSettings, ShadowTone, Sharpness, Step};
use xm1_raw_conversion::{Changes, ColorSpace, Orientation, Push, Shift, Taken, Temperature, WhiteBalance};
use xm1_raw_file::RECORD_BYTES;

type Case = stock_compare::Case<()>;

const CHECKS: [Check<()>; 1] = [("changes", changes, 3000)];

const RECORD: u32 = 0x7002_0000;
const WHOLE_RECORD: usize = 0x3280;
const CHOICES: u32 = 0x7003_0000;
const SOURCE: u32 = 0x7003_1000;
const EXIF: u32 = 0x7003_2000;
const PAGE_CHOICES: u32 = 0x014e_a86c;
const PAGE_WORDS: u32 = 0x0151_4218;
/// A word of the Exif block and its address, which only stock's own Exif code reads.
const EXIF_LINKS: [usize; 2] = [0x19a8, 0x19b0];

fn prepare(stock: &mut Stock) {
    // The time of the conversion.
    stock.answer(0x00ea_a7b0, 0);
}

fn step(random: &mut Random) -> Step {
    random.pick(&Step::ALL)
}
/// The page's code of a step.
fn choice(step: Step) -> u32 {
    match step {
        Step::Minus2 => 0,
        Step::Plus2 => 1,
        Step::Zero => 2,
        Step::Plus1 => 3,
        Step::Minus1 => 4,
    }
}

fn changes(random: &mut Random, stock: &Stock) -> Case {
    let mut before: Vec<u8> = (0..WHOLE_RECORD).map(|_| random.below(256) as u8).collect();
    let mut set = |at: usize, value: u32| before[at..at + 4].copy_from_slice(&value.to_le_bytes());
    set(0x4b4, random.pick(&[0, 0x21, 0x23]));
    set(0x63c, random.below(4));
    set(0x6c8, random.below(5));
    set(0x648, random.below(2));
    set(0x64c, random.below(2));

    let thirds = random.below(13) as i8 - 3;
    let range = random.pick(&DynamicRange::ALL);
    let film = random.pick(&FilmSimulation::ALL);
    let [highlight, shadow, color, sharpness, noise_reduction] = [(); 5].map(|()| step(random));
    let kelvin = random.pick(&Temperature::KELVIN);
    let (balance, balance_choice) = random.pick(&[
        (WhiteBalance::Auto, 0), (WhiteBalance::Daylight, 1), (WhiteBalance::Shade, 2), (WhiteBalance::Fluorescent1, 3), (WhiteBalance::Fluorescent2, 4),
        (WhiteBalance::Fluorescent3, 5), (WhiteBalance::Incandescent, 8), (WhiteBalance::Underwater, 9), (WhiteBalance::Custom, 10),
        (WhiteBalance::Temperature(Temperature::new(kelvin).unwrap()), 15),
    ]);
    let shifts = [(); 2].map(|()| random.below(19) as i8 - 9);
    let color_space = random.pick(&[ColorSpace::Srgb, ColorSpace::AdobeRgb]);
    let (film_choice, color_choice) = match film {
        FilmSimulation::Provia => (0, None),
        FilmSimulation::Astia => (3, None),
        FilmSimulation::Velvia => (5, None),
        FilmSimulation::ProNegStandard => (6, None),
        FilmSimulation::ProNegHigh => (7, None),
        FilmSimulation::Monochrome => (0, Some(6)),
        FilmSimulation::Sepia => (0, Some(10)),
    };
    let color_choice = color_choice.unwrap_or(match color { Step::Plus2 => 1, Step::Plus1 => 2, Step::Zero => 0, Step::Minus2 => 4, Step::Minus1 => 5 });
    let range_choice = match range { DynamicRange::Percent100 => 100, DynamicRange::Percent200 => 200, DynamicRange::Percent400 => 400 };
    let choices = [
        i32::from(thirds) as u32, range_choice, film_choice, balance_choice, kelvin.into(), (i32::from(shifts[0]) * 20) as u32, (i32::from(shifts[1]) * 20) as u32,
        color_choice, choice(sharpness), choice(noise_reduction), choice(highlight), choice(shadow), u32::from(color_space == ColorSpace::AdobeRgb),
    ];
    let mut exif: Vec<u8> = (0..0x600).map(|_| random.below(256) as u8).collect();
    let held = random.below(10) as u16;
    exif[0x3c..0x3e].copy_from_slice(&held.to_le_bytes());

    let ours = Changes {
        push: Push::new(thirds).unwrap(),
        settings: PictureSettings {
            film, dynamic_range: range, highlight: HighlightTone(highlight), shadow: ShadowTone(shadow), color: Color(color), sharpness: Sharpness(sharpness),
            noise_reduction: NoiseReduction(noise_reduction),
        },
        white_balance: balance,
        shift: shifts.map(|steps| Shift::new(steps).unwrap()),
        color_space,
    };
    let taken = Taken { orientation: Orientation::from_exif(held), dates: [exif[0x2a8..0x2bc].try_into().unwrap(), exif[0x2bc..0x2d0].try_into().unwrap()] };
    let mut record: Box<[u8; RECORD_BYTES]> = before[..RECORD_BYTES].to_vec().into_boxed_slice().try_into().unwrap();
    ours.apply(&taken, &mut record);
    let words = |bytes: &[u8]| -> Vec<Vec<u32>> {
        (0..RECORD_BYTES / 4)
            .filter(|index| !EXIF_LINKS.contains(&(4 * index)))
            .map(|index| vec![4 * index as u32, u32::from_le_bytes(bytes[4 * index..][..4].try_into().unwrap())])
            .collect()
    };
    let before_words = words(&before);
    let changed = |after: Vec<Vec<u32>>| after.into_iter().zip(&before_words).filter(|(after, before)| after != *before).map(|(after, _)| after).collect::<Vec<_>>();

    let run = || {
        stock.write(RECORD, &before);
        stock.write_words(PAGE_CHOICES, &[CHOICES]);
        stock.write_words(CHOICES, &choices);
        stock.call(0x0125_46a8, &[])?;
        stock.write(EXIF, &exif);
        stock.write_words(SOURCE, &[0; 8]);
        stock.write_words(SOURCE + 0x20, &[EXIF]);
        stock.call(0x00eb_f880, &[RECORD, PAGE_WORDS, SOURCE])?;
        Ok(changed(words(&stock.bytes(RECORD, RECORD_BYTES))))
    };
    Case { input: format!("{ours:?} choices {choices:x?}"), owned: Ok(changed(words(&record[..]))), stock: run() }
}

fn main() -> ExitCode {
    stock_compare::run(&CHECKS, prepare)
}
