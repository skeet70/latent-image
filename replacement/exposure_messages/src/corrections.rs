//! What stock adds to a scene's level before it exposes for it: for the picture's contrast, for coloured cells, for an area
//! against its surroundings, for cells about to be full, for the program, and what bright cells take back.
use crate::{levels::{highest, hundredth, Grid, Scale, Sum, Table, CELLS}, settings::{between, ramp, Setting, Settings}};

/// The corrections and what they came from.
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct Corrections {
    pub contrast: i16,
    pub colour: i16,
    pub area: i16,
    pub full: i16,
    pub program: i16,
    /// The five together within their bounds, and without.
    pub sum: i16,
    unbounded: i16,
    pub bright: i16,
    unbounded_bright: i16,
    rounds: u16,
    mean: i16,
    /// The contrast's correction of each brightness target against the first.
    pub targets: [i16; 4],
    coloured: [u16; 3],
    by_colour: [i16; 3],
    _2a: u16,
    area_percent: i32,
    area_step: i16,
    _32: u16,
    area_applies: u32,
    area_cells: u16,
    bright_cells: u16,
    bright_weight: u32,
    bright_percent: u32,
    bright_level: i16,
    _46: u16,
    bright_share: u32,
}

const _: () = assert!(size_of::<Corrections>() == 0x4c && core::mem::offset_of!(Corrections, targets) == 0x16 && core::mem::offset_of!(Corrections, area_percent) == 0x2c && core::mem::offset_of!(Corrections, bright_share) == 0x48);

/// Of the pictures stock compares a frame with: what a scale's amount gives, and the level of a mean.
#[derive(Clone, Copy)]
struct Look { tone: Table, mean: Table }

impl Look {
    const fn numbered(tone: u32, mean: u32, target: u32) -> Self { Self { tone: Table(tone + 0x1000 * target), mean: Table(mean + 0x200 * target) } }
}

/// By the wanted mean, how far an amount is scaled.
const SCALES: Table = Table(0xf5_7c10);
const TONE: Table = Table(0xf5_b220);
/// The table's last tone; the tables of the next targets follow it.
const LAST_TONE: u32 = 0xfff;
/// How far the mean may lie above the level for each target.
const TARGETS: Setting = Setting(0x4a24);
const TARGET_COUNT: Setting = Setting(0x4a23);
const MOST_TARGETS: usize = 3;

/// Which of stock's looks the contrast is measured against.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Against { Standard, Second, Third }

/// The wanted mean and the most rounds.
#[derive(Clone, Copy)]
struct Wanted { mean: Setting, rounds: Setting }

/// Live view has its own.
fn wanted_mean(live: bool) -> Setting { if live { Setting(0x6538) } else { Setting(0x6535) } }

/// `0xf53498`.
#[inline(never)]
fn measure_contrast(level: i16, grid: &Grid, one_target: bool, live: bool, against: Against, corrections: &mut Corrections, scale: &impl Scale) {
    let one = one_target || against == Against::Third || (against == Against::Standard && !live);
    let last = if one { 0 } else { usize::from(scale.setting(TARGET_COUNT)).min(MOST_TARGETS - 1) };
    let mean = wanted_mean(live);
    let wanted = Wanted { mean, rounds: mean.plus(2) };
    let index = u32::from(scale.word(wanted.mean));
    let most = scale.setting(wanted.rounds).max(1);
    let factor = u32::from(scale.half(SCALES, index));
    let mut shifts = [0i16; MOST_TARGETS];
    for (target, shift) in shifts.iter_mut().enumerate().take(last + 1) {
        let own = || scale.unsigned_tenths(TARGETS.plus(target as u32));
        let (offset, look) = match against {
            Against::Standard => (own(), Look::numbered(TONE.0, SCALES.0, target as u32)),
            Against::Second => (own() + i32::from(scale.word(Setting(0x656d)) as i16), Look::numbered(0xf5_8210, 0xf5_6280, target as u32)),
            Against::Third => (i32::from(scale.word(Setting(0x656f)) as i16), Look::numbered(0xf5_6c10, 0xf5_6a10, 0)),
        };
        let mut start = level.wrapping_add(offset as i16);
        let mut rounds = 0;
        let mut found = 0;
        while rounds != most {
            let sum: u32 = grid.iter().map(|cell| {
                let amount = hundredth(factor.wrapping_mul(scale.amount(cell.wrapping_sub(start))));
                u32::from(scale.byte(look.tone, amount.min(LAST_TONE)))
            }).sum();
            found = (sum >> 8) as i16;
            let step = scale.between(u32::from(scale.half(look.mean, index)), u32::from(scale.half(look.mean, sum >> 8)));
            if step == 0 { break; }
            *shift = shift.wrapping_add(step);
            start = start.wrapping_sub(step);
            rounds += 1;
        }
        if target == 0 { (corrections.mean, corrections.rounds) = (found, u16::from(rounds)); }
    }
    let [first, second, third] = shifts;
    corrections.contrast = first.wrapping_neg();
    let [_, .., fourth] = corrections.targets;
    corrections.targets = [0, second.wrapping_sub(first), third.wrapping_sub(first), fourth];
}

/// What the contrast's correction is asked for.
#[derive(Clone, Copy)]
pub struct ContrastQuestion { pub one_target: bool, pub live: bool, pub third_look: bool, pub movie: bool }

/// `0xf557f0`.
#[inline(never)]
pub fn contrast(level: i16, grid: &Grid, question: ContrastQuestion, corrections: &mut Corrections, scale: &impl Scale) {
    let measure = |against, corrections: &mut Corrections| measure_contrast(level, grid, question.one_target, question.live, against, corrections, scale);
    if question.movie || question.live {
        measure(Against::Standard, corrections);
        if question.movie { corrections.targets[3] = 0; }
        return;
    }
    let (mut own, mut standard) = (Corrections::default(), Corrections::default());
    measure(if question.third_look { Against::Third } else { Against::Second }, &mut own);
    measure(Against::Standard, &mut standard);
    (corrections.mean, corrections.rounds) = (own.mean, own.rounds);
    let shift = standard.contrast.wrapping_sub(own.contrast);
    let [first, second, third, _] = own.targets.map(|target| target.wrapping_add(shift));
    corrections.targets = [first, second, third, 0];
    corrections.contrast = standard.contrast;
}

/// Above the first, up to the second.
#[derive(Clone, Copy)]
struct Within { above: i32, to: i32 }

impl Within {
    fn holds(self, value: i32) -> bool { self.above < value && value <= self.to }
}

/// `share * 100 / 255`; like `hundredth`, without the division routine.
const fn percent(share: u8) -> i32 { ((share as u32 * 100 * 0x8081) >> 23) as i32 }
const _: () = { let mut share = 0; while share < 256 { assert!(percent(share as u8) == share * 100 / 255); share += 1; } };

/// A colour in degrees and percent.
struct Hue { hue: i32, saturation: i32, value: i32 }

impl Hue {
    /// `0xf55928`.
    fn of([red, green, blue]: [u8; 3]) -> Self {
        let [red, green, blue] = [red, green, blue].map(percent);
        let most = red.max(green).max(blue);
        let span = most - red.min(green).min(blue);
        let part = |difference: i32| (difference * 60).checked_div(span).unwrap_or(0);
        let hue = if span == 0 { 0 } else if red == most { part(green - blue) } else if green == most { part(blue - red) + 120 } else { part(red - green) + 240 };
        Self { hue: if hue < 0 { hue + 360 } else { hue }, saturation: (span * 100).checked_div(most).unwrap_or(0), value: most }
    }
}

/// Bounds of a kind of cell: how many of them start and complete its correction, and that at both.
fn by_count(cells: u16, first: Setting, settings: &impl Settings) -> i16 {
    let [start, complete] = [0, 1].map(|at| i32::from(settings.setting(first.plus(at))));
    let [from, to] = [2, 3].map(|at| settings.tenths(first.plus(at)));
    ramp(i32::from(cells), (start, from), (complete, to)) as i16
}

/// `0xf55aec`.
#[inline(never)]
pub fn colour(level: i16, planes: [&Grid; 3], live: bool, corrections: &mut Corrections, scale: &impl Scale) {
    let byte = |setting| i32::from(scale.setting(Setting(setting)));
    let word = |setting| i32::from(scale.word(Setting(setting)));
    let within = |to: i32, above: i32| Within { above, to };
    let first = [within(byte(0x653b), byte(0x653c)), within(byte(0x653d), byte(0x653e))];
    let second = [within(byte(0x6543), byte(0x6544)), within(byte(0x6545), byte(0x6546))];
    let third = [within(word(0x654b), word(0x654d)), within(byte(0x654f), byte(0x6550))];
    let factor = u32::from(scale.half(SCALES, u32::from(scale.word(wanted_mean(live)))));
    let mut cells = [0u16; 3];
    for cell in 0..CELLS {
        let Hue { hue, saturation, value } = Hue::of(planes.map(|plane| {
            let amount = hundredth(factor.wrapping_mul(scale.amount(plane[cell].wrapping_sub(level))));
            scale.byte(TONE, amount.min(LAST_TONE))
        }));
        let kind = if first[1].holds(saturation) && first[0].holds(value) {
            &mut cells[0]
        } else if second[1].holds(saturation) && second[0].holds(value) {
            &mut cells[1]
        } else if third[0].holds(hue) && third[1].holds(value) {
            &mut cells[2]
        } else {
            continue;
        };
        *kind += 1;
    }
    let [a, b, c] = cells;
    corrections.coloured = cells;
    corrections.by_colour = [by_count(a, Setting(0x653f), scale), by_count(b, Setting(0x6547), scale), by_count(c, Setting(0x6551), scale)];
    corrections.colour = corrections.by_colour.iter().fold(0, |sum, step| sum.wrapping_add(*step));
}

/// Cells of the 16 by 16 grid, one byte each.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Mask(pub Table);

impl Mask {
    pub const AROUND_SPOT: Self = Self(Table(0xf5_68c0));
    pub const AROUND_CENTRE: Self = Self(Table(0xf5_e320));

    pub fn holds(self, cell: usize, scale: &impl Scale) -> bool { scale.byte(self.0, cell as u32) != 0 }
}

/// The level of the mask's cells: `0xf53a50`.
#[inline(never)]
pub fn masked(grid: &Grid, mask: Mask, scale: &impl Scale) -> i16 {
    Sum::of(grid.iter().enumerate().filter(|(cell, _)| mask.holds(*cell, scale)).map(|(_, level)| *level), scale).mean(scale)
}

/// How many cells of the mask lie more than `threshold` above `origin`, and their level: `0xf53abc`.
#[inline(never)]
pub fn brighter(grid: &Grid, origin: i16, threshold: i32, mask: Option<Mask>, scale: &impl Scale) -> (u16, i16) {
    let mut sum = Sum::default();
    for (cell, level) in grid.iter().enumerate() {
        if mask.is_none_or(|mask| mask.holds(cell, scale)) && threshold < i32::from(level.wrapping_sub(origin)) { sum.add(scale.amount(*level), 1); }
    }
    (sum.weight as u16, sum.mean(scale))
}

/// The levels an area is compared with.
#[derive(Clone, Copy)]
pub struct Areas { pub centre: i16, pub spot: i16, pub border: i16, pub around_spot: i16 }

/// `0xf55e98`.
#[inline(never)]
pub fn area(areas: Areas, grid: &Grid, corrections: &mut Corrections, scale: &impl Scale) {
    let least = u16::from(scale.setting(Setting(0x6556)));
    let (origin, mask, otherwise) = if scale.setting(Setting(0x6567)) == 1 { (areas.spot, Mask::AROUND_SPOT, areas.around_spot) } else { (areas.centre, Mask::AROUND_CENTRE, areas.border) };
    let (cells, level) = brighter(grid, origin, scale.unsigned_tenths(Setting(0x6555)), Some(mask), scale);
    let level = if cells < least { otherwise } else { level };
    let percent = ramp(i32::from(level.wrapping_sub(origin)), (scale.unsigned_tenths(Setting(0x657f)), 0), (scale.unsigned_tenths(Setting(0x657e)), 100));
    let step = by_count(cells, Setting(0x6557), scale).wrapping_neg();
    corrections.area = if percent < 1 { 0 } else { (percent * i32::from(step) / 100) as i16 };
    (corrections.area_cells, corrections.area_percent, corrections.area_step, corrections.area_applies) = (cells, percent, step, u32::from(percent >= 1));
}

/// What a plane has near the level at which a pixel is full.
struct NearlyFull { near: i32, far: i32, full: u32, peak: i16 }

/// `level` is the scene's with the corrections before it, `percent` how much of the correction counts.
pub fn nearly_full(level: i16, floor: i32, planes: [&Grid; 4], percent: u16, corrections: &mut Corrections, scale: &impl Scale) {
    if let Some(full) = nearly_full_correction(level, floor, planes, percent, corrections, scale) { corrections.full = full; } else { corrections.full = 0; }
}

/// `0xf54f0c`.
#[inline(never)]
fn nearly_full_correction(level: i16, floor: i32, planes: [&Grid; 4], percent: u16, corrections: &Corrections, scale: &impl Scale) -> Option<i16> {
    if scale.setting(Setting(0x6533)) != 0 && corrections.by_colour[2] > 0 { return None; }
    let cells = if scale.setting(Setting(0x6525)) == 0 { 64 } else { CELLS };
    let planes = planes.map(|plane| plane.split_at_checked(cells).map_or(&plane[..], |(cells, _)| cells));
    if floor <= i32::from(planes.iter().map(|plane| highest(plane)).fold(i16::MIN, i16::max)) { return None; }
    let bound = |setting| level.wrapping_add(scale.tenths(Setting(setting)) as i16);
    let (near, far, full) = (bound(0x65b2), bound(0x65b3), bound(0x65b4));
    if far < near { return None; }
    let lowest = planes[0].iter().copied().fold(i16::MAX, i16::min);
    let counts = planes.map(|plane| {
        let mut counts = NearlyFull { near: 0, far: 0, full: 0, peak: lowest };
        for cell in plane.iter().copied() {
            counts.near += i32::from(level <= cell && cell < near);
            counts.far += i32::from(near <= cell && cell < far);
            counts.full += u32::from(full <= cell);
            if counts.peak < cell { counts.peak = cell.min(full); }
        }
        counts
    });
    let (start, complete) = (scale.tenths(Setting(0x65b5)), scale.tenths(Setting(0x65b6)));
    if complete <= start { return None; }
    let balance = i32::from(counts.iter().map(|plane| plane.near - plane.far).sum::<i32>() as i16);
    let raised = ramp(balance, (start, scale.tenths(Setting(0x65b7))), (complete, scale.tenths(Setting(0x65b8)))) as i16;
    let [fewest, most] = [0x65b9, 0x65ba].map(|setting| i32::from(scale.setting(Setting(setting))));
    if most <= fewest { return None; }
    let full = counts.iter().map(|plane| plane.full).sum::<u32>() as i32;
    let peak = counts.iter().map(|plane| plane.peak).fold(i16::MIN, i16::max);
    let whole = (i32::from(level) - i32::from(peak) + i32::from(raised)).wrapping_mul(i32::from(percent)) / 100;
    let whole = i32::from(whole as i16);
    let lowered = if full < fewest { whole } else if full < most { whole - between(full, (fewest, 0), (most, whole)) } else { 0 };
    Some((lowered as i16).max(0).wrapping_neg())
}

/// Where the program's correction bends: four levels of the exposure and the correction at each.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Bends { values: [i16; 4], places: [i16; 4] }

/// A row of stock's table of programs.
#[derive(Clone, Copy)]
struct Row(u32);

const MOVIE: u32 = 23;
const BY_MOVIE: [u8; 11] = [23, 23, 23, 23, 23, 23, 24, 25, 26, 26, 26];
const BY_PROGRAM: [u8; 54] = [0, 1, 1, 17, 1, 2, 2, 2, 1, 1, 3, 5, 4, 4, 1, 1, 6, 7, 11, 1, 1, 10, 1, 1, 8, 9, 1, 1, 12, 15, 14, 13, 16, 6, 2, 1, 1, 2, 1, 1, 2, 1, 1, 0, 0, 0, 0, 0, 0, 18, 19, 20, 21, 22];
const BY_ADJUSTMENT: [u8; 15] = [0, 27, 28, 33, 29, 30, 31, 32, 32, 32, 32, 32, 32, 0, 34];

/// What the exposure is for.
#[derive(Clone, Copy)]
pub struct Program { pub movie: u32, pub number: u32, pub movie_kind: u32, pub adjustment: u32 }

impl Program {
    /// `0xf5ee68`.
    fn row(self) -> Row {
        let (rows, at): (&[u8], u32) = if self.movie == 1 { (&BY_MOVIE, self.movie_kind) } else if self.adjustment == 0 { (&BY_PROGRAM, self.number) } else { (&BY_ADJUSTMENT, self.adjustment) };
        Row(rows.get(at as usize).map_or(if self.movie == 1 { MOVIE } else { 0 }, |row| u32::from(*row)))
    }

    #[inline(never)]
    pub fn bends(self, settings: &impl Settings) -> Bends {
        if self.movie != 1 && self.adjustment == 0xd { Bends::read(Setting(0x1_787e), 9, settings) } else { Bends::read(Setting(0x6601 + 8 * self.row().0), 0x119, settings) }
    }

    /// Some programs correct a movie twice: `0xf5ed38`.
    pub fn second_bends(self, settings: &impl Settings) -> Option<Bends> {
        if self.movie != 1 { return None; }
        let first = match self.number { 1 | 4 | 0xe => 0x6833, 5 => 0x683b, 0xb => 0x6843, _ => return None };
        Some(Bends::read(Setting(first), 0x18, settings))
    }
}

impl Bends {
    /// The values lie at `values`, the places `places` further on.
    fn read(values: Setting, places: u32, settings: &impl Settings) -> Self {
        let tenths = |first: Setting| [0, 2, 4, 6].map(|at| (settings.word(first.plus(at)) as i16).wrapping_mul(10));
        Self { values: tenths(values), places: tenths(values.plus(places)) }
    }

    /// `0xf560a0`.
    fn at(&self, place: i16) -> i16 {
        let ([p0, p1, p2, p3], [v0, v1, v2, v3]) = (self.places.map(i32::from), self.values.map(i32::from));
        let place = i32::from(place);
        (if p3 < place { v3 } else if place <= p0 { v0 } else if place <= p1 { between(place, (p0, v0), (p1, v1)) } else if place <= p2 { between(place, (p1, v1), (p2, v2)) } else { between(place, (p2, v2), (p3, v3)) }) as i16
    }
}

/// The exposure's own part of the program's correction.
#[derive(Clone, Copy)]
pub struct Exposure { pub film: i16, pub time: i16 }

/// Not 1: the program corrects nothing.
const PROGRAM_OFF: Setting = Setting(0x3e_0009);

/// `0xf560a0`.
pub fn by_program(level: i16, bends: &Bends, film: i16, time: i16, settings: &impl Settings) -> i16 {
    if settings.setting(PROGRAM_OFF) == 1 { 0 } else { bends.at(time.wrapping_sub(film).wrapping_add(level)) }
}

/// The level with all corrections of `program`: `0xf635dc`.
pub fn corrected(program: Program, level: i16, grid: &Grid, exposure: Exposure, corrections: &mut Corrections, scale: &impl Scale) -> i16 {
    let by = |bends: Bends| by_program(level, &bends, exposure.film.wrapping_sub(scale.standard_film()), exposure.time, scale);
    corrections.program = by(program.bends(scale)).wrapping_add(program.second_bends(scale).map_or(0, by));
    bound(corrections, scale);
    if program.adjustment == 2 { corrections.bright = 0; } else { bright(level.wrapping_add(corrections.sum), grid, corrections, scale); }
    corrections.bright.wrapping_add(corrections.sum).wrapping_add(level)
}

/// `0xf561e0`.
pub fn bound(corrections: &mut Corrections, settings: &impl Settings) {
    let sum = [corrections.colour, corrections.contrast, corrections.area, corrections.full, corrections.program].iter().fold(0i16, |sum, step| sum.wrapping_add(*step));
    corrections.unbounded = sum;
    corrections.sum = if sum < 1 { sum.max(settings.tenths(Setting(0x655c)) as i16) } else { sum.min(settings.unsigned_tenths(Setting(0x655b)) as i16) };
}

/// By cell, the number of its weight.
const WEIGHTS_BY_CELL: Table = Table(0xf5_e220);
pub const WEIGHTS: Setting = Setting(0x64bc);

/// What bright cells take back: `0xf5553c`.
pub fn bright(level: i16, grid: &Grid, corrections: &mut Corrections, scale: &impl Scale) {
    let word = |setting| i32::from(scale.word(Setting(setting)));
    let above = scale.tenths(Setting(0x6864)) as i16;
    let start = level.wrapping_add(above);
    let mut sum = Sum::default();
    let mut cells = 0;
    for (cell, value) in grid.iter().enumerate() {
        if value.wrapping_sub(level) <= above { continue; }
        cells += 1;
        sum.add(scale.amount(value.wrapping_sub(start)), scale.setting(WEIGHTS.plus(u32::from(scale.byte(WEIGHTS_BY_CELL, cell as u32)))));
    }
    let found = sum.mean(scale);
    let percent = if cells == 0 { 0 } else { ramp(sum.weight as i32, (word(0x655d), 0), (word(0x655f), 100)) };
    let share = ramp(i32::from(found), (i32::from(word(0x6561) as i16), i32::from(scale.setting(Setting(0x656a)))), (i32::from(word(0x6563) as i16), i32::from(scale.setting(Setting(0x656b)))));
    let taken = share.wrapping_mul(percent).wrapping_mul(i32::from(found)) as u32 / 10_000;
    let most = scale.word(Setting(if corrections.area_applies == 1 { 0x6568 } else { 0x6565 })) as i16;
    (corrections.bright_cells, corrections.bright_weight, corrections.bright_level) = (cells, sum.weight, found);
    (corrections.bright_percent, corrections.bright_share) = (percent as u32, share as u32);
    corrections.unbounded_bright = taken as i16;
    corrections.bright = taken.min(i32::from(most) as u32) as i16;
}
