//! `raw-conversion-compare MEMORY SEED [CHECK=COUNT ...]`: the changed settings over a record, by stock and by ours.
//!
//! Stock's page turns the menu's choices into thirteen words, `0x12546a8`, and `0xebf880` lays them over the record. Both run here.
//! Then `0xe55918` collects from the record what selects the development's coefficients, and ours goes through `picture`.
//! And `0xea1838` starts a whole conversion, as `begin` does.
//! `RAW_RECORDS` names a file of restored records, `RECORD_BYTES` each; without it they are drawn.

use std::{process::ExitCode, sync::LazyLock};

use stock_compare::{Check, Random, Stock};
use xm1_develop_settings::settings::{Color, DynamicRange, FilmSimulation, HighlightTone, NoiseReduction, PictureSettings, ShadowTone, Sharpness, Step};
use xm1_develop_settings::{record::{LightRow, Record, StockData}, shot::{Pass, Reduction}};
use xm1_raw_conversion::{begin::{Callbacks, Conversion, Order, Station, RECORD as FRAME}, frame::{Places, FRAME_BYTES}, picture, Changes, ColorSpace, Push, Shift, Temperature, WhiteBalance};
use xm1_record_pool::{KernelError, Machine, RecordSlot, Semaphore};
use xm1_raw_file::{taken::{Hundredths, Orientation, Taken}, Saved, COEFFICIENT_BLOCK_BYTES, RECORD_BYTES, TAG_BLOCK_BYTES};

type Case = stock_compare::Case<()>;

const CHECKS: [Check<()>; 3] = [("changes", changes, 3000), ("development", development, 3000), ("start", start, 1000)];

const RECORD: u32 = 0x7002_0000;
const WHOLE_RECORD: usize = 0x3280;
/// The page's words, their way into the record, and the collector.
const REPLACED: [(u32, u32); 5] = [START, (0x00e4_e830, 0x00e4_eca8), (0x0125_46a8, 0x0125_4f78), (0x00eb_f880, 0x00eb_fd78), (0x00e5_5918, 0x00e5_5dc8)];
const CHOICES: u32 = 0x7003_0000;
const SOURCE: u32 = 0x7003_1000;
const EXIF: u32 = 0x7003_2000;
const PAGE_CHOICES: u32 = 0x014e_a86c;
const PAGE_WORDS: u32 = 0x0151_4218;
/// A word of the Exif block and its address, which only stock's own Exif code reads.
const EXIF_LINKS: [usize; 2] = [0x19a8, 0x19b0];
const START: (u32, u32) = (0x00ea_1838, 0x00ea_1c08);

fn prepare(stock: &mut Stock) {
    // The time of the conversion.
    stock.answer(0x00ea_a7b0, 0);
    for call in KERNEL {
        stock.answer(call, 0);
    }
    // A message is a word, a length and an address: keeps the sixteen words there.
    stock.write_words(0x0072_503c, &[0xe591_1008, 0xe59f_2018, 0xe3a0_3010, 0xe491_0004, 0xe482_0004, 0xe253_3001, 0x1aff_fffb, 0xe3a0_0000, 0xe12f_ff1e, ORDER]);
    stock.map(FRAME & !0xfff, 0x5000);
    for (from, to) in REPLACED {
        stock.cover(from, to);
    }
}

/// The current task, critical sections, a semaphore's making, removal, wait and release, the cache's write-back and diagnostic
/// text.
const KERNEL: [u32; 9] = [0x0072_3cb8, 0x0072_35d8, 0x0072_36b0, 0x0072_47ac, 0x0072_4974, 0x0072_4b68, 0x0072_4c00, 0x00eb_0d04, 0x0072_6658];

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

/// From the block that stock's playback parses the preview's Exif data into.
fn taken(exif: &[u8]) -> Taken {
    let word = |at: usize| u32::from_le_bytes(exif[at..at + 4].try_into().unwrap());
    let half = |at: usize| u16::from_le_bytes([exif[at], exif[at + 1]]);
    Taken {
        orientation: Orientation::from_exif(half(0x3c)),
        dates: [exif[0x2a8..0x2bc].try_into().unwrap(), exif[0x2bc..0x2d0].try_into().unwrap()],
        largest_aperture: Hundredths(word(0x2e4)),
        stabilized: half(0x542) == 1,
        rating: word(0x5f8),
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
    let taken = taken(&exif);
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

const PACKET: u32 = 0x7004_0000;
const PARAMETERS: u32 = 0x7004_1000;
const PARAMETER_BYTES: usize = 0x244;
/// The camera's adjustment data, and the word that names it.
const ADJUSTMENT: u32 = 0x41ac_d800;
const ADJUSTMENT_WORD: u32 = 0x0096_ca50;
const LIGHT_SOURCES: u32 = 0x00d7_97a4;
/// The operation of a filtered picture. Another one is not filtered.
const FILTERED: u32 = 14;
/// The mode of a conversion, and where the reader leaves the end of the file's block.
const CONVERSION: u8 = 11;
const BLOCK: u32 = 0x7004_2000;
const BLOCK_END: usize = 0x1884;
const SR_PLUS: u32 = 1;
const DIAL: [u32; 6] = [0x1f, 0x21, 0x22, 0x23, 0x24, 0x25];

static RECORDS: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| {
    let bytes = std::env::var_os("RAW_RECORDS").map_or_else(Vec::new, |path| std::fs::read(path).expect("RAW_RECORDS is readable"));
    bytes.chunks_exact(RECORD_BYTES).map(<[u8]>::to_vec).collect()
});

struct Camera<'a>(&'a Stock);
impl StockData for Camera<'_> {
    fn configured(&self, key: u32) -> u8 {
        self.0.bytes(ADJUSTMENT + key, 1)[0]
    }
    fn light_source(&self, row: LightRow) -> [u16; 2] {
        self.0.halves(LIGHT_SOURCES + 4 * row.index(), 2).try_into().unwrap()
    }
}

/// A record from a file or a drawn one that holds values a picture can have, with other settings laid over it.
fn development(random: &mut Random, stock: &Stock) -> Case {
    let mut whole: Vec<u8> = (0..WHOLE_RECORD).map(|_| random.below(256) as u8).collect();
    let drawn = RECORDS.is_empty() || random.one_in(4);
    if drawn {
        let mut set = |at: usize, value: u32| whole[at..at + 4].copy_from_slice(&value.to_le_bytes());
        for (at, value) in [
            (0x4bc, random.pick(&[0, 1, 4, 8, 10, 11, 17, 25, 27, 28])), (0x668, random.below(1200)), (0x664, random.below(1200)), (0x62c, random.below(2)), (0x548, random.below(3)),
            (0x448, random.below(9000)), (0x44c, random.below(9000)), (0x2708, random.below(2)), (0x6c0, random.below(2) << 16 | random.below(0x10000)), (0x4a8, 0), (0x530, 0),
        ] {
            set(at, value);
        }
        whole[0x1b74] = random.below(5) as u8;
        for face in 0..5 {
            whole[0x1b74 + 44 * face + 31] = random.below(12) as u8;
        }
        whole[0x2245] = random.below(6) as u8;
        whole[0x224d] = random.below(6) as u8;
    } else {
        let picked = random.below(RECORDS.len() as u32) as usize;
        whole[..RECORD_BYTES].copy_from_slice(&RECORDS[picked]);
        // What the file does not hold, both sides may only ignore.
        for hole in [0..0x424, 0x220c..0x2210, 0x2714..0x2718] {
            for byte in &mut whole[hole] {
                *byte = random.below(256) as u8;
            }
        }
    }
    let converted = random.one_in(2);
    whole[0x78..0x7c].copy_from_slice(&u32::from(if converted { CONVERSION } else { 0 }).to_le_bytes());
    whole[BLOCK_END..BLOCK_END + 4].copy_from_slice(&BLOCK.to_le_bytes());
    let block: [u8; COEFFICIENT_BLOCK_BYTES] = core::array::from_fn(|_| random.below(256) as u8);
    let changed = !random.one_in(8) || drawn;
    if changed {
        let film = random.pick(&FilmSimulation::ALL);
        let mut step = || Step::ALL[random.below(5) as usize];
        let settings = PictureSettings {
            film, dynamic_range: DynamicRange::Percent100, highlight: HighlightTone(step()), shadow: ShadowTone(step()), color: Color(step()), sharpness: Sharpness(step()),
            noise_reduction: NoiseReduction(step()),
        };
        let kelvin = random.pick(&Temperature::KELVIN);
        let white_balance = random.pick(&[
            WhiteBalance::Auto, WhiteBalance::Daylight, WhiteBalance::Shade, WhiteBalance::Fluorescent1, WhiteBalance::Fluorescent2, WhiteBalance::Fluorescent3, WhiteBalance::Incandescent,
            WhiteBalance::Underwater, WhiteBalance::Custom, WhiteBalance::Temperature(Temperature::new(kelvin).unwrap()),
        ]);
        let changes = Changes {
            push: Push::new(random.below(13) as i8 - 3).unwrap(), settings: PictureSettings { dynamic_range: random.pick(&DynamicRange::ALL), ..settings }, white_balance,
            shift: [Shift::NONE; 2], color_space: ColorSpace::Srgb,
        };
        let record: &mut [u8; RECORD_BYTES] = (&mut whole[..RECORD_BYTES]).try_into().unwrap();
        changes.apply(&Taken { orientation: Orientation::Level, dates: [[0; 20]; 2], largest_aperture: Hundredths(0), stabilized: false, rating: 0 }, record);
    } else {
        whole[0x1d3c..0x1d40].fill(0);
    }
    let dial = match random.below(4) {
        0 => random.pick(&DIAL),
        1 => random.below(0x68),
        _ => SR_PLUS,
    };
    let recognised = random.below(0x68);
    let marks = random.below(0x1_0000) & if random.one_in(8) { 0xffff } else { 0xfbff };
    for (at, value) in [(0x4b4, dial), (0x638, recognised), (0x710, marks)] {
        whole[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    let quarters = random.below(41);
    let filtered = random.one_in(2);
    stock.write_words(ADJUSTMENT_WORD, &[ADJUSTMENT]);
    let record: &[u8; RECORD_BYTES] = (&whole[..RECORD_BYTES]).try_into().unwrap();
    let owned = picture::settings(record).and_then(|settings| {
        let shot = picture::shot(record)?;
        let pass = Pass { noise_reduction: filtered, reduction: Reduction(quarters << 10) };
        let mut parameters = Record::new(&settings, &shot, &pass, &Camera(stock));
        if converted {
            parameters = parameters.converted(&picture::conversion(record, &block)?);
        }
        // SAFETY: `Record` is `repr(C)`, 0x244 bytes, without padding.
        Ok(unsafe { core::mem::transmute::<Record, [u32; PARAMETER_BYTES / 4]>(parameters) }.to_vec())
    });
    let run = || {
        stock.write(RECORD, &whole);
        stock.write(BLOCK + 0x14c, &block);
        stock.write_words(PARAMETERS, &[0; PARAMETER_BYTES / 4]);
        stock.write_words(PACKET, &[0; 0x61]);
        stock.call(0x00e5_5918, &[RECORD, PARAMETERS, PACKET, if filtered { FILTERED } else { 8 }, 0])?;
        stock.write_words(PARAMETERS + 0xf0, &[quarters]);
        stock.write_words(PARAMETERS + 0x140, &[0]);
        stock.call(0x00e5_43b0, &[RECORD, if filtered { FILTERED } else { 8 }])?;
        Ok(vec![stock.words(PARAMETERS, PARAMETER_BYTES / 4)])
    };
    let source = if drawn { "drawn" } else { "from a file" };
    match owned {
        Ok(words) => Case { input: format!("{source}, dial {dial:#x}, recognised {recognised:#x}, marks {marks:#x}, converted {converted}, changed {changed}, filtered {filtered}"), owned: Ok(vec![words]), stock: run() },
        Err(unknown) => Case { input: format!("{source}, dial {dial:#x}, recognised {recognised:#x}, marks {marks:#x}: {unknown:x?}"), owned: Err(()), stock: run() },
    }
}

const TAGS: u32 = 0x7005_0000;
const ANSWER: u32 = 0x7006_0000;
const FINISHED: u32 = 0x7006_1000;
/// What stock leaves in the record as it was, and its link to the parsed Exif data.
/// The recording task's module, without the text of stock's log; the pool; the word of the slots' area.
const MODULE: [(u32, usize); 4] = [(0x015b_0d80, 0x4548), (0x015b_52e8, 0x98), (0x0154_80b8, 0x4300), (0x015b_73b8, 4)];
const STEPPED: u32 = 0x00e9_1970;
const ORDER: u32 = 0x7006_2000;
/// The last two words of stock's order are leftovers, and the task does not copy them.
const ORDER_WORDS: usize = 14;

struct Desk<'a> {
    stock: &'a Stock,
    order: Vec<u32>,
}
impl Machine for Desk<'_> {
    fn word(&self, at: u32) -> u32 { self.stock.words(at, 1)[0] }
    fn half(&self, at: u32) -> u16 { self.stock.halves(at, 1)[0] }
    fn put_word(&mut self, at: u32, value: u32) { self.stock.write_words(at, &[value]); }
    fn put_half(&mut self, at: u32, value: u16) { self.stock.write_halves(at, &[value]); }
    fn clear(&mut self, at: u32, bytes: u32) { self.stock.write(at, &vec![0; bytes as usize]); }
    fn make(&mut self, _: Semaphore, _: u16) -> Result<(), KernelError> { Ok(()) }
    fn remove(&mut self, _: Semaphore) -> Result<(), KernelError> { Ok(()) }
}
/// Stock's own lookups answer for the pool.
impl Station for Desk<'_> {
    fn write_back_cache(&mut self) {}
    fn lock(&mut self) {}
    fn unlock(&mut self) {}
    fn take_record_slot(&mut self) -> Result<RecordSlot, KernelError> {
        self.stock.call(0x00e4_6808, &[0, 0, 0, 0, ORDER, 0, 0]).map_err(|_| KernelError(-1))?;
        Ok(RecordSlot(self.stock.halves(ORDER, 1)[0]))
    }
    fn open_raw_frame(&mut self, context: u32) -> Result<(), KernelError> {
        self.stock.call(0x00e9_2d68, &[context, 0x14, 1, 1]).map(drop).map_err(|_| KernelError(-1))
    }
    fn store_record(&mut self, at: u32, record: &[u8; FRAME_BYTES]) { self.stock.write(at, record); }
    fn post(&mut self, order: &Order) {
        // SAFETY: `Order` is `repr(C)`, sixteen words.
        self.order = unsafe { core::mem::transmute::<Order, [u32; 16]>(*order) }[..ORDER_WORDS].to_vec();
    }
}

const LEFT: [(usize, usize); 14] = [
    (0x130, 0x184), (0x1a0, 0x1d8), (0x1f4, 0x210), (0x29c, 0x424), (0x19b0, 0x19b4), (0x27d0, 0x2fa4), (0x2fc0, 0x3094), (0x3098, 0x309c), (0x30a0, 0x30dc), (0x3150, 0x3154), (0x3214, 0x3220), (0x3240, 0x3254),
    (0x325c, 0x3260), (0x326c, FRAME_BYTES),
];

fn start(random: &mut Random, stock: &Stock) -> Case {
    let mut tags: Vec<u8> = (0..TAG_BLOCK_BYTES).map(|_| random.below(256) as u8).collect();
    tags[..4].copy_from_slice(&10u32.to_be_bytes());
    let mut at = 4;
    for (tag, length) in [(0x100u16, 4u16), (0x110, 4), (0x111, 4), (0x112, 4), (0x113, 4), (0x130, 4), (0x131, 36), (0x141, 4), (0x9650, 4), (0xc000, 21_952)] {
        tags[at..at + 2].copy_from_slice(&tag.to_be_bytes());
        tags[at + 2..at + 4].copy_from_slice(&length.to_be_bytes());
        at += 4 + usize::from(length);
    }
    let value = TAG_BLOCK_BYTES - 21_952;
    tags[value + 3] = 1;
    // By the pieces' places in the file: the length, the crop, the packing and the exposures.
    let lines = random.below(3289);
    let pixels = random.below(5121) & !1;
    for (at, word) in [
        (0x2f0 + 0x1298, 0x23a8), (4, lines), (8, pixels), (0x78, 0x11), (0x214 + 4, random.below(4)), (0x214 + 0x90, random.below(5)), (0x214 + 0x10, random.below(2)), (0x214 + 0x14, random.below(2)),
        (0x84 + 0xc, random.pick(&[0, 0x21, 0x24])),
    ] {
        tags[value + 4 + at..][..4].copy_from_slice(&u32::to_le_bytes(word));
    }
    let mut exif: Vec<u8> = (0..0x600).map(|_| random.below(256) as u8).collect();
    exif[0x3c..0x3e].copy_from_slice(&(random.below(10) as u16).to_le_bytes());
    exif[0x542..0x544].copy_from_slice(&(random.below(3) as u16).to_le_bytes());
    let mut step = || step(random);
    let [highlight, shadow, color, sharpness, noise_reduction] = [(); 5].map(|()| step());
    let changes = Changes {
        push: Push::new(random.below(13) as i8 - 3).unwrap(),
        settings: PictureSettings {
            film: random.pick(&FilmSimulation::ALL), dynamic_range: random.pick(&DynamicRange::ALL), highlight: HighlightTone(highlight), shadow: ShadowTone(shadow), color: Color(color),
            sharpness: Sharpness(sharpness), noise_reduction: NoiseReduction(noise_reduction),
        },
        white_balance: WhiteBalance::Daylight,
        shift: [(); 2].map(|()| Shift::new(random.below(19) as i8 - 9).unwrap()),
        color_space: random.pick(&[ColorSpace::Srgb, ColorSpace::AdobeRgb]),
    };
    let saved = Saved::find(tags[..].try_into().unwrap()).unwrap();
    let mut from_file = Box::new([0; RECORD_BYTES]);
    saved.restore(&mut from_file);
    let converted_at = from_file[0x1684..0x1698].try_into().unwrap();
    let places = Places { raw_frame: 0x460c_9c00, coefficient_block: TAGS + 0x546c, workspace: 0x4db4_3e20, matching: 0x5f9e_37e0 };
    let before: Vec<u8> = (0..FRAME_BYTES).map(|_| random.below(256) as u8).collect();
    let mut record: Box<[u8; FRAME_BYTES]> = before.clone().into_boxed_slice().try_into().unwrap();
    let compared = |bytes: &[u8]| {
        let kept = (0..FRAME_BYTES).step_by(4).filter(|&at| !LEFT.iter().any(|&(from, to)| from <= at && at < to));
        kept.map(|at| vec![at as u32, u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())]).collect::<Vec<_>>()
    };
    let module: Vec<(u32, Vec<u8>)> = MODULE.iter().map(|&(at, bytes)| (at, (0..bytes).map(|_| random.below(256) as u8).collect())).collect();
    // A mode that the pool can have.
    let mode = random.below(13);
    let reset = || {
        for (at, bytes) in &module {
            stock.write(*at, bytes);
        }
        stock.write_words(0x0154_80d4, &[mode]);
        stock.write(ANSWER, &[0x5a; 0x1c]);
    };
    let left = |order: Vec<u32>| {
        let mut left = vec![order, stock.words(ANSWER, 7)];
        for &(at, bytes) in &MODULE {
            left.extend(stock.words(at, bytes / 4).into_iter().enumerate().map(|(index, word)| vec![at + 4 * index as u32, word]));
        }
        left
    };
    reset();
    let mut desk = Desk { stock, order: Vec::new() };
    let conversion = Conversion {
        saved, changes, taken: taken(&exif), at: converted_at, places, answer: ANSWER, callbacks: Callbacks { stepped: STEPPED, finished: FINISHED },
    };
    let owned = conversion.begin(&mut desk, &mut record).map(|()| [compared(&stock.bytes(FRAME, FRAME_BYTES)), left(desk.order)].concat());
    let mut laid_over = from_file.clone();
    changes.apply(&taken(&exif), &mut laid_over);
    let words: Vec<u32> = [0x1d3c, 0x520, 0x508, 0x4f4, 0x5fc, 0x4f8, 0x4fc, 0x504, 0x500, 0x524, 0x5f4, 0x5f8, 0x5f0]
        .map(|at: usize| u32::from_le_bytes(laid_over[at..at + 4].try_into().unwrap())).to_vec();

    let run = || {
        reset();
        stock.write(FRAME, &before);
        stock.write(TAGS, &tags);
        stock.write(EXIF, &exif);
        stock.write_words(CHOICES, &words);
        stock.write_words(SOURCE, &[TAGS, TAG_BLOCK_BYTES as u32, 0, 0, 0, 0, 0, 0, EXIF]);
        stock.write_words(FINISHED, &[0xe12f_ff1e]);
        stock.call(0x00ea_1838, &[CHOICES, SOURCE, ANSWER, FINISHED])?;
        let after = stock.bytes(FRAME, FRAME_BYTES);
        for &(from, to) in LEFT.iter().filter(|(from, _)| *from != 0x19b0) {
            assert_eq!(after[from..to], before[from..to], "stock writes {from:#x} to {to:#x}");
        }
        Ok([compared(&after), left(stock.words(ORDER, ORDER_WORDS))].concat())
    };
    Case { input: format!("{changes:?}, {lines} lines of {pixels}, from mode {mode}"), owned: owned.map_err(drop), stock: run() }
}

fn main() -> ExitCode {
    stock_compare::run(&CHECKS, prepare)
}
