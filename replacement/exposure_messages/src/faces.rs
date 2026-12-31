//! How far a scene's level goes towards that of its faces.
use crate::{levels::{Grid, Scale}, settings::{between, ramp, Setting}};

pub const FACES: usize = 10;

/// A face's width and height, and its level.
#[derive(Clone, Copy, Default)]
pub struct Face { pub size: [u32; 2], pub level: i16 }

/// The level between the scene's and the faces', theirs, and how much they count in percent.
#[derive(Clone, Copy)]
pub struct Followed { pub level: i16, pub faces: i16, pub percent: i16 }

/// Which end counts when the scene lies outside the faces' levels.
const OUTSIDE: Setting = Setting(0x74a5);

/// `0xf54430`. `frame` is the area the faces' sizes refer to.
#[inline(never)]
pub fn follow(level: i16, faces: &[Face], frame: [u32; 2], grid: &Grid, scale: &impl Scale) -> Followed {
    let (own, share) = together(level, faces.first().map_or(level, |face| face.level), faces, frame, scale);
    let Drawn { level, percent, .. } = draw(level, own, share, grid, scale);
    Followed { level, faces: own, percent }
}

/// The level drawn towards the faces', and what decided how far.
pub struct Drawn { pub level: i16, pub percent: i16, pub by_distance: i16, pub by_share: i16, pub by_highlights: i16, pub highlights: u32 }

/// `share` is that of the faces in the frame, in percent.
#[inline(never)]
pub fn draw(level: i16, own: i16, share: u16, grid: &Grid, scale: &impl Scale) -> Drawn {
    let highlights = highlights(own, grid, scale);
    let (by_distance, by_share, by_highlights) = (by_distance(level.wrapping_sub(own), scale), by_share(share, scale), by_highlights(highlights, scale));
    let percent = by_distance.wrapping_add(by_share).wrapping_add(by_highlights).clamp(0, 100);
    let weight = percent as u32;
    // `0xf543b8`.
    let mixed = scale.short_level(weight.wrapping_mul(scale.amount(own)).wrapping_add((100 - weight).wrapping_mul(scale.amount(level))) / 100);
    Drawn { level: step(level, mixed, scale), percent, by_distance, by_share, by_highlights, highlights }
}

/// The faces' level and their share of the frame in percent: `0xf53d90`. `first` is the first entry of the table of levels, which
/// counts as a bound where the list is empty too.
#[inline(never)]
pub fn together(level: i16, first: i16, faces: &[Face], frame: [u32; 2], scale: &impl Scale) -> (i16, u16) {
    let (mut sum, mut area) = (0i64, 0u32);
    let (mut least, mut most) = (first, first);
    for Face { size: [width, height], level } in faces.iter().copied() {
        area = area.wrapping_add(width.wrapping_mul(height));
        sum = sum.wrapping_add((i64::from(height) * i64::from(level)).wrapping_mul(i64::from(width)));
        (least, most) = (least.min(level), most.max(level));
    }
    let outside = scale.setting(OUTSIDE);
    let own = if outside & 1 != 0 && level > most { most } else if outside & 2 != 0 && level < least { least } else { sum.checked_div(i64::from(area)).map_or(level, |own| own as i16) };
    let share = area.wrapping_mul(100).checked_div(frame[0].wrapping_mul(frame[1])).unwrap_or(0) as u16;
    (own, share)
}

/// By how much the cells lie above the faces, within bounds, in whole stops: `0xf53f4c`.
fn highlights(own: i16, grid: &Grid, scale: &impl Scale) -> u32 {
    let [least, most] = [0x749f, 0x74a0].map(|setting| (i32::from(scale.setting(Setting(setting))) * 25 & 0x3fff) * 4);
    grid.iter().map(|cell| {
        let above = i32::from(((i32::from(*cell) - i32::from(own)) / 100 * 100) as i16);
        if least <= above { above.min(most).wrapping_sub(least) as u32 } else { 0 }
    }).fold(0, u32::wrapping_add)
}

/// `0xf54078`.
fn by_distance(distance: i16, scale: &impl Scale) -> i16 {
    let [first, second, third, fourth] = [0, 1, 2, 3].map(|at| (scale.tenths(Setting(0x7497 + at)), scale.signed(Setting(0x7493 + at))));
    let distance = i32::from(distance);
    let value = if distance >= fourth.0 {
        fourth.1
    } else if distance >= third.0 {
        between(distance, third, fourth)
    } else if distance >= second.0 {
        between(distance, second, third)
    } else if distance >= first.0 {
        between(distance, first, second)
    } else {
        first.1
    };
    value as i16
}

/// The end's value counts where start and end fall together.
fn up_to(place: i32, start: (i32, i32), end: (i32, i32)) -> i16 { (if place >= end.0 { end.1 } else { ramp(place, start, end) }) as i16 }

/// `0xf54288`.
fn by_share(share: u16, scale: &impl Scale) -> i16 {
    let [start, end] = [0x749d, 0x749e].map(|setting| i32::from(scale.setting(Setting(setting))));
    up_to(i32::from(share), (start, scale.signed(Setting(0x749b))), (end, scale.signed(Setting(0x749c))))
}

/// `0xf54310`.
fn by_highlights(highlights: u32, scale: &impl Scale) -> i16 {
    let [start, end] = [0x74a3, 0x74a4].map(|setting| u32::from(scale.setting(Setting(setting))) * 1000);
    let [from, to] = [0x74a1, 0x74a2].map(|setting| scale.signed(Setting(setting)));
    if highlights >= end { return to as i16; }
    if highlights <= start { return from as i16; }
    // Stock divides without a sign.
    let rise = ((to - from) as u32).wrapping_mul(highlights - start).checked_div(end - start).unwrap_or(0);
    (rise as i32).wrapping_add(from) as i16
}

/// Part of the way from `level` to `wanted`, up to a limit: `0xf53424`.
fn step(level: i16, wanted: i16, scale: &impl Scale) -> i16 {
    let most = scale.word(Setting(0x7401)) as i16;
    let step = (i32::from(scale.setting(Setting(0x7406))) * (i32::from(wanted) - i32::from(level)) / 100) as i16;
    let step = if i32::from(most) < i32::from(step).abs() { if step < 0 { most.wrapping_neg() } else { most } } else { step };
    step.wrapping_add(level)
}
