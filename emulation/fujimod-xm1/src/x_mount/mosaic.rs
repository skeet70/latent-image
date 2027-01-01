//! What stands before the sensor, as photosites: a camera's RAF or grey bars. The sensor's samples, the live picture and the
//! statistics block's cells are all made from it.

use super::DataFile;
use super::profile::FNumber;
use crate::bridge::sha256;
use fujimod_emulator_imaging::analysis::ImageLayout;
use fujimod_emulator_imaging::raw::{Packing, RawView};
use serde::{Deserialize, Serialize};
use std::num::{NonZeroU16, NonZeroU32};

/// Photosites of a RAF.
const WIDTH: usize = 5120;
const HEIGHT: usize = 3288;
const ACTIVE_ORIGIN: [usize; 2] = [28, 12];
const ACTIVE_EXTENT: [usize; 2] = [4896, 3264];
/// The RAF's first photosite on the sensor's raster.
const ORIGIN: [usize; 2] = [0, 60];
const FULL_SCALE: u16 = 4095;
const RAF_BLACK: u16 = 256;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct BlackLevel(u16);

impl BlackLevel {
    pub(crate) fn from_sensor(value: u64) -> Result<Self, String> {
        u16::try_from(value).ok().filter(|&level| level < FULL_SCALE).map(Self).ok_or_else(|| "the scene requires a 12-bit sensor black level below clipping".into())
    }
}
/// CFA phase at the start of the packed X-M1 raster, red 0, green 1, blue 2.
const COLOURS: [[usize; 6]; 6] = [
    [1, 1, 0, 1, 1, 2], [1, 1, 2, 1, 1, 0], [2, 0, 1, 0, 2, 1],
    [1, 1, 2, 1, 1, 0], [1, 1, 0, 1, 1, 2], [0, 2, 1, 2, 0, 1],
];
const GREEN: usize = 1;

/// Photosites of one bar.
const BAR: usize = 280;
/// Photosite rows of bars, each row moved against the one above it.
const BAND: usize = 274;
const MOVED: usize = 70;
/// Green samples of the two bars. Their mean is the one stock's live view aims for.
const BARS: [u16; 2] = [100, 480];
/// R/G and B/G of a neutral target with the still processor's daylight gains.
const BARS_BALANCE: [[u16; 2]; 3] = [[302, 568], [1, 1], [302, 554]];

const SIDE: usize = 16;
const CELLS: usize = SIDE * SIDE;
/// Ninths of a window's photosites that are red, green and blue. Stock counts so, `0xf7448c`.
const SHARES: [u64; 3] = [2, 5, 2];
/// Live pixels between two that count for a cell.
const CELL_STEP: usize = 2;

/// The statistics block's 16 by 16 cells, from `0xfff18200`, `+4` and `+0x58`, and its window over dark rows, from
/// `0xfff18400` and `+4`.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Windows { across: u32, down: u32, gaps: u32, dark_across: u32, dark_down: u32, whole: [u32; 2] }

/// Cells along one side, each `length` long and `step` after the one before it.
struct Row { first: u32, length: u32, step: u32, count: u32 }

impl Windows {
    pub(crate) fn store(&mut self, offset: u64, value: u32) {
        let register = match offset { 0x200 => &mut self.across, 0x204 => &mut self.down, 0x258 => &mut self.gaps, 0x400 => &mut self.dark_across, 0x404 => &mut self.dark_down, _ => return };
        *register = value;
        // Sixteen cells lie in the middle of the frame. A single window keeps the frame they gave.
        for (whole, row) in [self.columns(), self.rows()].into_iter().enumerate() {
            if row.count == SIDE as u32 { self.whole[whole] = 2 * row.first + row.count * row.step; }
        }
    }

    fn row(register: u32, gap: u32) -> Row {
        let length = (register & 0x1ff) + 1;
        Row { first: register >> 16 & 0x1fff, length, step: length + gap, count: (register >> 12 & 15) + 1 }
    }
    fn columns(&self) -> Row { Self::row(self.across, self.gaps >> 16 & 0x1ff) }
    fn rows(&self) -> Row { Self::row(self.down, self.gaps & 0x1ff) }

    /// The sums of four colours over the dark rows, each of a quarter of the window, in 14 bits.
    pub(crate) fn dark_sums(&self, black: BlackLevel) -> Vec<u8> {
        let photosites = ((self.dark_across & 0x1fff) + 1) * ((self.dark_down & 0x1fff) + 1);
        (photosites / 4 * 4 * u32::from(black.0)).to_le_bytes().repeat(4)
    }
}

/// The exposure at which the samples are as the file, or the bars, have them.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reference { microseconds: NonZeroU32, f_number: FNumber, iso: NonZeroU16 }

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum Scene { Raf { file: DataFile, exposed: Reference }, Bars { exposed: Reference } }

impl Scene {
    pub(crate) fn read(&self) -> Result<Mosaic, String> {
        match self {
            Self::Bars { .. } => Ok(Mosaic::bars()),
            Self::Raf { file, .. } => {
                let bytes = std::fs::read(&file.path).map_err(|error| format!("{}: {error}", file.path.display()))?;
                if sha256(&bytes) != file.sha256 { return Err("the scene's RAF differs from its digest".into()); }
                Mosaic::parse(&bytes)
            }
        }
    }
    pub(crate) fn reference(&self) -> Reference { match self { Self::Raf { exposed, .. } | Self::Bars { exposed } => *exposed } }
}

impl Reference {
    pub(crate) fn seconds(self) -> f64 { f64::from(self.microseconds.get()) / 1e6 }
    pub(crate) fn f_number(self) -> FNumber { self.f_number }
    pub(crate) fn iso(self) -> f64 { self.iso.get().into() }
}

/// How many times the reference's light the samples hold.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
pub(crate) struct Brightness(pub(crate) f64);

#[derive(Clone, Copy)]
pub(crate) struct Raster { pub(crate) width: usize, pub(crate) height: usize }

pub(crate) struct Mosaic {
    /// Above black.
    samples: Vec<u16>,
    /// Red, green and blue.
    white_balance: [f64; 3],
}

impl Mosaic {
    fn parse(file: &[u8]) -> Result<Self, String> {
        let broken = || String::from("the scene's RAF has no packed samples of 12 bits");
        let at = |offset: usize, big: bool| {
            let word = file.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
            Some(if big { u32::from_be_bytes(word) } else { u32::from_le_bytes(word) } as usize)
        };
        if !file.starts_with(b"FUJIFILMCCD-RAW ") { return Err(broken()); }
        let base = at(100, true).ok_or_else(broken)?;
        let bytes = at(104, true).ok_or_else(broken)?;
        let payload = file.get(base..base.checked_add(bytes).ok_or_else(broken)?).ok_or_else(broken)?;
        if !payload.starts_with(b"II*\0") { return Err(broken()); }
        let word = |offset: usize| {
            let bytes = payload.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
            Some(u32::from_le_bytes(bytes) as usize)
        };
        let tags = |directory: usize| {
            let count = word(directory)? & 0xffff;
            (0..count).map(|index| directory + 2 + 12 * index).map(|entry| Some((word(entry)? & 0xffff, word(entry + 8)?))).collect::<Option<Vec<_>>>()
        };
        let outer = tags(word(4).ok_or_else(broken)?).ok_or_else(broken)?;
        let inner = tags(outer.iter().find(|tag| tag.0 == 0xf000).ok_or_else(broken)?.1).ok_or_else(broken)?;
        let tag = |name: usize| inner.iter().find(|tag| tag.0 == name).map(|tag| tag.1).ok_or_else(broken);
        let pitch = Packing::Packed12.row_bytes(WIDTH);
        if [tag(0xf001)?, tag(0xf002)?, tag(0xf003)?, tag(0xf008)?] != [WIDTH, HEIGHT, 12, pitch * HEIGHT] { return Err(broken()); }
        let level = tag(0xf00a)?;
        if !(0..36).all(|site| word(level + 4 * site) == Some(RAF_BLACK.into())) { return Err("the scene's RAF has another black level".into()); }
        let gains = tag(0xf00d)?;
        let [green, red, blue] = [0, 4, 8].map(|offset| word(gains + offset).unwrap_or(0) as f64);
        if [green, red, blue].contains(&0.0) { return Err(broken()); }
        let start = tag(0xf007)?;
        let view = RawView { bytes: payload.get(start..start + pitch * HEIGHT).ok_or_else(broken)?, width: WIDTH, height: HEIGHT, pitch, packing: Packing::Packed12 };
        view.validate()?;
        let samples = (0..HEIGHT).flat_map(|y| (0..WIDTH).map(move |x| (x, y))).map(|(x, y)| view.sample(x, y).saturating_sub(RAF_BLACK)).collect();
        Ok(Self { samples, white_balance: [red / green, 1.0, blue / green] })
    }

    fn bars() -> Self {
        let samples = (0..HEIGHT).flat_map(|y| (0..WIDTH).map(move |x| {
            let [numerator, denominator] = BARS_BALANCE[COLOURS[y % 6][x % 6]];
            (u32::from(BARS[(x + y / BAND * MOVED) / BAR % 2]) * u32::from(numerator) / u32::from(denominator)) as u16
        })).collect();
        Self { samples, white_balance: BARS_BALANCE.map(|[numerator, denominator]| f64::from(denominator) / f64::from(numerator)) }
    }

    /// `radius` photosites of blur to each side.
    pub(crate) fn expose(&self, raster: Raster, brightness: Brightness, radius: usize, black: BlackLevel) -> Vec<u16> {
        let mut out = vec![black.0; raster.width * raster.height];
        let mut sums = [vec![0u32; WIDTH + 1], vec![0; WIDTH + 1], vec![0; WIDTH + 1]];
        let mut counts = sums.clone();
        for ((y, row), target) in self.samples.chunks_exact(WIDTH).enumerate().zip(out.chunks_exact_mut(raster.width).skip(ORIGIN[1])) {
            let colours = COLOURS[y % 6];
            if radius > 0 {
                for colour in 0..3 {
                    let (mut sum, mut count) = (0, 0);
                    for (x, sample) in row.iter().enumerate() {
                        if colours[x % 6] == colour { (sum, count) = (sum + u32::from(*sample), count + 1); }
                        (sums[colour][x + 1], counts[colour][x + 1]) = (sum, count);
                    }
                }
            }
            for (x, target) in target.iter_mut().skip(ORIGIN[0]).enumerate().take(WIDTH) {
                let sample = if radius == 0 { row[x].into() } else {
                    let (first, end, colour) = (x.saturating_sub(radius), (x + radius + 1).min(WIDTH), colours[x % 6]);
                    f64::from(sums[colour][end] - sums[colour][first]) / f64::from(counts[colour][end] - counts[colour][first])
                };
                *target = black.0.saturating_add((sample * brightness.0) as u16).min(FULL_SCALE);
            }
        }
        out
    }

    /// Red, green and blue above black of each live pixel, in 14 bits, each the mean of 4 by 4 photosites.
    pub(crate) fn live(&self, layout: ImageLayout) -> Live {
        let place = |axis: usize, index: usize, count: usize| ACTIVE_ORIGIN[axis] + (index * ACTIVE_EXTENT[axis] / count).min(ACTIVE_EXTENT[axis] - 4);
        let pixels = (0..layout.height).flat_map(|y| (0..layout.width).map(move |x| (x, y))).map(|(x, y)| {
            let (left, top) = (place(0, x, layout.width), place(1, y, layout.height));
            let mut means = [(0u32, 0u32); 3];
            for y in top..top + 4 {
                for x in left..left + 4 {
                    let mean = &mut means[COLOURS[y % 6][x % 6]];
                    *mean = (mean.0 + u32::from(self.samples[y * WIDTH + x]), mean.1 + 1);
                }
            }
            means.map(|(sum, count)| (4 * sum / count) as u16)
        }).collect();
        Live { layout, pixels, white_balance: self.white_balance }
    }
}

pub(crate) struct Live { layout: ImageLayout, pixels: Vec<[u16; 3]>, white_balance: [f64; 3] }

/// Above it the samples of 14 bits are full.
const FULL: usize = 4 * FULL_SCALE as usize;
/// The mean sample of 14 bits that stock's live view aims for, `0xf5eba0`.
const AIMED: f64 = 1160.0;
const GREY_CARD: f64 = 0.18;

impl Live {
    /// `Y0, Y1, Cb, Cr`. Declared: the white balance of the file and the sRGB curve, in place of what stock sets for the
    /// live picture.
    pub(crate) fn developed(&self, brightness: Brightness) -> Vec<u8> {
        let curves = self.white_balance.map(|gain| (0..=u16::MAX >> 2).map(|sample| {
            let full = (f64::from(sample) * brightness.0).min(FULL as f64);
            let linear = (full * gain / AIMED * GREY_CARD).min(1.0);
            (255.0 * if linear <= 0.003_130_8 { 12.92 * linear } else { 1.055 * linear.powf(1.0 / 2.4) - 0.055 }) as f32
        }).collect::<Vec<f32>>());
        let mut out = vec![0; self.layout.stride * self.layout.height];
        for (row, pixels) in out.chunks_exact_mut(self.layout.stride).zip(self.pixels.chunks_exact(self.layout.width)) {
            for (bytes, pair) in row.chunks_exact_mut(4).zip(pixels.chunks_exact(2)) {
                let [first, second] = [pair[0], pair[1]].map(|pixel| [0, 1, 2].map(|colour| curves[colour][usize::from(pixel[colour])]));
                let luma = |[red, green, blue]: [f32; 3]| 0.299 * red + 0.587 * green + 0.114 * blue;
                let (y0, y1) = (luma(first), luma(second));
                let (y, red, blue) = ((y0 + y1) / 2.0, (first[0] + second[0]) / 2.0, (first[2] + second[2]) / 2.0);
                bytes.copy_from_slice(&[y0, y1, 128.0 + 0.564 * (blue - y), 128.0 + 0.713 * (red - y)].map(|value| (value + 0.5) as u8));
            }
        }
        out
    }

    /// The planes red, green and blue of 16 by 16 sums, little-endian.
    pub(crate) fn cells(&self, brightness: Brightness, windows: &Windows) -> Vec<u8> {
        let mut planes = vec![0u32; 3 * CELLS];
        let (columns, rows) = (windows.columns(), windows.rows());
        let [across, down] = windows.whole.map(|whole| whole.max(1) as usize);
        let within = |row: &Row, index: u32, whole: usize, count: usize| {
            let first = (row.first + index * row.step) as usize;
            (first * count / whole).min(count)..((first + row.length as usize) * count / whole).min(count)
        };
        for (down_index, across_index) in (0..rows.count).flat_map(|down| (0..columns.count).map(move |across| (down, across))) {
            let (mut sums, mut count) = ([0u64; 3], 0);
            for y in within(&rows, down_index, down, self.layout.height).step_by(CELL_STEP) {
                for x in within(&columns, across_index, across, self.layout.width).step_by(CELL_STEP) {
                    let pixel = self.pixels[y * self.layout.width + x];
                    for (sum, sample) in sums.iter_mut().zip(pixel) { *sum += ((f64::from(sample) * brightness.0) as u64).min(FULL as u64); }
                    count += 9;
                }
            }
            for (colour, sum) in sums.into_iter().enumerate() {
                let photosites = u64::from(columns.length * rows.length);
                planes[CELLS * colour + SIDE * down_index as usize + across_index as usize] = (sum * photosites * SHARES[colour] / count.max(1)) as u32;
            }
        }
        planes.into_iter().flat_map(u32::to_le_bytes).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> ImageLayout { ImageLayout { width: 2496, height: 1664, stride: 4992 } }
    fn green(cells: &[u8]) -> Vec<u32> { cells[1024 * GREEN..][..1024].chunks_exact(4).map(|sum| u32::from_le_bytes(sum.try_into().unwrap())).collect() }

    #[test]
    fn twice_the_light_gives_twice_the_sums_until_the_samples_are_full() {
        let live = Mosaic::bars().live(layout());
        let mut windows = Windows::default();
        for (offset, value) in [(0x200, 0xe_f098), (0x204, 0x26_f02f), (0x258, 1)] { windows.store(offset, value); }
        let [one, two, flooded] = [1.0, 2.0, 1000.0].map(|light| green(&live.cells(Brightness(light), &windows)));
        assert!(one.iter().zip(&two).all(|(one, two)| two.abs_diff(2 * one) <= 2 * 4080));
        assert!(one.iter().sum::<u32>() / 256 > 4_500_000 && one.iter().sum::<u32>() / 256 < 5_000_000);
        assert!(flooded.iter().all(|sum| *sum == FULL as u32 * 4080));
        // A single window of stock's in the search for focus.
        for (offset, value) in [(0x200, 0x45c_00f2), (0x204, 0xc6_0026), (0x258, 0)] { windows.store(offset, value); }
        let single = green(&live.cells(Brightness(1000.0), &windows));
        assert_eq!((single[0], single[1]), (FULL as u32 * 5265, 0));
    }

    #[test]
    fn blur_keeps_the_light_and_lowers_the_steps() {
        let bars = Mosaic::bars();
        let raster = Raster { width: 5120, height: 3348 };
        let [sharp, soft] = [0, 60].map(|radius| bars.expose(raster, Brightness(1.0), radius, BlackLevel(RAF_BLACK)));
        let row = |samples: &[u16]| samples[100 * raster.width + 1000..][..2240].iter().copied().enumerate()
            .filter_map(|(x, sample)| (COLOURS[(100 - ORIGIN[1]) % 6][(x + 1000) % 6] == 1).then_some(sample)).collect::<Vec<_>>();
        let steepest = |row: &[u16]| row.windows(2).map(|pair| pair[0].abs_diff(pair[1])).max().unwrap();
        let total = |row: &[u16]| row.iter().map(|sample| u32::from(*sample)).sum::<u32>();
        assert_eq!(steepest(&row(&sharp)), BARS[1] - BARS[0]);
        assert!(steepest(&row(&soft)) < 25);
        assert!(total(&row(&sharp)).abs_diff(total(&row(&soft))) < total(&row(&sharp)) / 50);
        assert_eq!(sharp[0], RAF_BLACK);
    }

    #[test]
    fn a_raf_keeps_its_samples_at_its_own_exposure() {
        let mut file = vec![0; 2048 + WIDTH * HEIGHT * 3 / 2 + 256];
        file[..16].copy_from_slice(b"FUJIFILMCCD-RAW ");
        file[100..104].copy_from_slice(&256u32.to_be_bytes());
        let payload = file.len() as u32 - 256;
        file[104..108].copy_from_slice(&payload.to_be_bytes());
        let mut put = |offset: usize, bytes: &[u8]| file[256 + offset..][..bytes.len()].copy_from_slice(bytes);
        put(0, b"II*\0");
        put(4, &8u32.to_le_bytes());
        let directory = |tags: &[(u16, u32)]| {
            let mut bytes = (tags.len() as u16).to_le_bytes().to_vec();
            for (tag, value) in tags { bytes.extend([tag.to_le_bytes(), 4u16.to_le_bytes()].concat()); bytes.extend([1u32.to_le_bytes(), value.to_le_bytes()].concat()); }
            bytes
        };
        put(8, &directory(&[(0xf000, 32)]));
        put(32, &directory(&[(0xf001, 5120), (0xf002, 3288), (0xf003, 12), (0xf007, 1792), (0xf008, 25_251_840), (0xf00a, 200), (0xf00d, 344)]));
        for site in 0..36 { put(200 + 4 * site, &256u32.to_le_bytes()); }
        for (offset, word) in [(344, 300u32), (348, 600), (352, 450)] { put(offset, &word.to_le_bytes()); }
        // The first two photosites: 0x321 and 0x654.
        put(1792, &[0x21, 0x43, 0x65]);
        let mosaic = Mosaic::parse(&file).unwrap();
        assert_eq!(mosaic.white_balance, [2.0, 1.0, 1.5]);
        let raster = Raster { width: 5120, height: 3348 };
        let first = ORIGIN[1] * raster.width + ORIGIN[0];
        let samples = mosaic.expose(raster, Brightness(1.0), 0, BlackLevel(RAF_BLACK));
        assert_eq!(samples[first..][..3], [0x321, 0x654, RAF_BLACK]);
        let samples = mosaic.expose(raster, Brightness(2.0), 0, BlackLevel(0));
        assert_eq!(samples[first..][..3], [0x442, 0xaa8, 0]);
        file[256 + 32 + 2 + 2 * 12 + 8] = 14;
        assert!(Mosaic::parse(&file).is_err());
    }
}
