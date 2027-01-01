//! How much less a frame has to be exposed for its bright cells to stay within the sensor's range, in steps.
use crate::{levels::{highest, Grid, Scale, CELLS}, settings::Setting};

/// What the steps came from.
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct Range {
    /// Steps as stock's settings number them, from 1.
    pub number: u32,
    pub highest: Highest,
    by_spread: i16,
    spread: i16,
    steps: i16,
    _12: u16,
}

#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct Highest { steps: i16, level: i16, above: i16, cells: u16 }

const _: () = assert!(size_of::<Range>() == 0x14);

impl Range {
    /// Live view keeps a value of its own in the last two bytes.
    pub fn update(&mut self, range: Self) { *self = Self { _12: self._12, ..range }; }
}

const MOST_STEPS: Setting = Setting(0x4a23);

/// `0xf54c2c`; the first plane is the brightness.
#[inline(never)]
pub fn range(level: i16, planes: [&Grid; 4], scale: &impl Scale) -> Range {
    let most = i16::from(scale.setting(MOST_STEPS));
    let mut range = Range { highest: by_highest(level, planes, scale), ..Range::default() };
    let [brightness, ..] = planes;
    let [dark, bright] = [0x4a37, 0x4a36].map(|setting| usize::from(scale.setting(Setting(setting))));
    range.spread = if bright + dark < CELLS { spread(brightness, dark, CELLS - 1 - bright) } else { 0 };
    while range.by_spread < most && i32::from(range.spread) > scale.unsigned_tenths(Setting(0x4a38).plus(range.by_spread as u32)) { range.by_spread += 1; }
    let (first, second) = (range.highest.steps, range.by_spread);
    range.steps = match scale.setting(Setting(0x4a21)) { 1 => second, 2 => first.max(second), 3 => first.min(second), 4 => (first + second) / 2, 5 => (first + second + 1) / 2, _ => first };
    range.number = if (1..=4).contains(&range.steps) { range.steps as u32 + 1 } else { 1 };
    range
}

/// `0xf549d8`.
#[inline(never)]
pub fn by_highest(level: i16, planes: [&Grid; 4], scale: &impl Scale) -> Highest {
    let most = i16::from(scale.setting(MOST_STEPS));
    let bound = i16::from(scale.setting(Setting(0x4a22))).wrapping_add(level);
    let bright = {
        let [brightness, red, green, blue] = planes;
        brightness.iter().zip(red).zip(green.iter().zip(blue)).filter(|((a, b), (c, d))| [a, b, c, d].iter().any(|level| bound < ***level)).count() as u16
    };
    let highest = planes.iter().map(|plane| highest(&plane[..])).fold(i16::MIN, i16::max);
    let above = highest.wrapping_sub(bound);
    let mut steps = 0;
    while steps < most && i32::from(above) > scale.unsigned_tenths(Setting(0x4a24).plus(steps as u32)) { steps += 1; }
    let mut class = 0;
    while class < 4 && bright > u16::from(scale.setting(Setting(0x4a2c).plus(class))) { class += 1; }
    let steps = (steps + scale.signed(Setting(0x4a31).plus(class)) as i16).max(0).min(most);
    Highest { steps, level: highest, above, cells: bright }
}

/// The difference of the cells with these numbers when they stand in order.
fn spread(brightness: &Grid, low: usize, high: usize) -> i16 {
    let at = |rank: usize| {
        let (mut least, mut most) = (i32::from(i16::MIN), i32::from(i16::MAX));
        while least < most {
            let middle = (least + most) >> 1;
            if brightness.iter().filter(|level| i32::from(**level) <= middle).count() > rank { most = middle } else { least = middle + 1 }
        }
        least as i16
    };
    at(high).wrapping_sub(at(low))
}
