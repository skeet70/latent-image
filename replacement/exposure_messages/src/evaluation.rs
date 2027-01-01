//! Message `0x3c00`, a half press's evaluation of one exposed frame: the level of each of its 16 by 16 cells and of up to
//! ten faces, in brightness and in each colour. A frame of another exposure replaces only the cells the first one left too
//! bright or too dark. Levels are hundredths of a stop.
use crate::colour::{self, Colours, Weights};

pub const CELLS: usize = 256;
pub const FACES: usize = 10;

/// The request without its callback.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct Request {
    pub row: u32,
    /// A cell's width and height.
    pub cell: [u16; 2],
    /// 16 by 16.
    pub grid: [u16; 2],
    pub _0c: [u16; 2],
    pub statistics: u32,
    pub _14: u32,
    pub _18: [u16; 2],
    /// For the brightness, then for red, green and blue.
    pub rates: [u32; 4],
    pub after_reference: u32,
    /// The frame's exposure as a level.
    pub exposure: i16,
    pub lower_exposure: i16,
    /// The bounds within which a cell counts as measured.
    pub highest: i16,
    pub lowest: i16,
    pub ceiling: i16,
    pub floor: i16,
    pub pass: u32,
    /// Whether to subtract the dark level, which is 0 in stock too.
    pub _40: u32,
    pub _44: [u16; 4],
    pub faces: u32,
    pub face_sizes: u32,
    pub face_sums: u32,
    pub weights: Weights,
    pub _5e: u16,
    pub feature: u32,
}

const _: () = assert!(size_of::<Request>() == 0x64 && core::mem::offset_of!(Request, exposure) == 0x30 && core::mem::offset_of!(Request, weights) == 0x58);

/// How the cell's last level compares with the bounds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(transparent)]
pub struct Class(u8);

impl Class {
    pub const MEASURED: Self = Self(0);
    pub const BRIGHT: Self = Self(1);
    pub const DARK: Self = Self(2);

    fn of(level: i16, request: &Request) -> Self {
        if level < request.lowest { Self::DARK } else if level > request.highest { Self::BRIGHT } else { Self::MEASURED }
    }
}

/// Which cells the frame measures.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    First,
    /// Less exposure: the bright ones.
    Shorter,
    /// More exposure: the dark ones.
    Longer,
    /// The last frame for the bright ones, or for the dark ones: their class stays.
    LastShorter,
    LastLonger,
}

impl Pass {
    fn of(word: u32) -> Self {
        match word { 1 => Self::Shorter, 2 => Self::Longer, 3 => Self::LastShorter, 4 => Self::LastLonger, _ => Self::First }
    }

    fn measures(self, class: Class) -> bool {
        match self {
            Self::First => true,
            Self::Shorter | Self::LastShorter => class == Class::BRIGHT,
            Self::Longer | Self::LastLonger => class == Class::DARK,
        }
    }

    fn is_last(self) -> bool { matches!(self, Self::LastShorter | Self::LastLonger) }
}

/// The four levels by cell or face, and their classes.
pub struct Map<'a, const N: usize> { pub levels: [&'a mut [i16; N]; 4], pub classes: &'a mut [Class; N] }

/// One cell or face of a map.
struct Place<'a> { levels: [&'a mut i16; 4], class: &'a mut Class }

impl<const N: usize> Map<'_, N> {
    #[inline(always)]
    fn at(&mut self, at: usize) -> Place<'_> {
        Place { levels: self.levels.each_mut().map(|levels| &mut levels[at]), class: &mut self.classes[at] }
    }
}

/// What the callback receives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Answer { row: u32, _4: u32, cells: Outside, faces: Outside }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
struct Outside { dark: u16, bright: u16 }

pub trait Stock: colour::Stock {
    /// Red, green, blue and green.
    fn cell(&self, cell: usize) -> [u32; 4];
    fn face_size(&self, face: usize) -> [u32; 2];
    fn face(&self, face: usize) -> [u64; 4];
}

impl Request {
    /// The number of faces, at most ten.
    fn listed(&self) -> usize { (self.faces as usize & 0xffff).min(FACES) }
}

/// `0xf62f38` for the cells, `0xf628a0` for the faces.
pub fn evaluate(request: &Request, cells: &mut Map<'_, CELLS>, faces: &mut Map<'_, FACES>, stock: &impl Stock) -> Answer {
    let gains = stock.gains(request.feature);
    let white = stock.white_balance();
    let size = stock.cell_size(u32::from(request.cell[0]).wrapping_mul(u32::from(request.cell[1])));
    let full = colour::full_scale(size, gains);
    let divisor = colour::divisor(&full, &request.weights, stock).max(colour::divisor(&full, &white, stock));
    let references = request.rates.map(|rate| (u64::from(rate) * u64::from(size) / u64::from(divisor.get())) as u32);
    for cell in 0..CELLS {
        if !request.measures(cells.classes[cell]) { continue; }
        let [red, green, blue, other_green] = stock.cell(cell);
        let [red, blue] = [(red, gains[0]), (blue, gains[1])].map(|(sum, gain)| (u64::from(stock.scaled(u64::from(sum)) as u32) * u64::from(gain) >> 7) as u32);
        let sums = Colours { red, green: green.wrapping_add(other_green), blue }.zip(full, |sum, full| sum.min(full) / divisor);
        let own = sums.weighted(&request.weights);
        let values = [sums.brightness(&white), own.red, own.green, own.blue];
        let levels = core::array::from_fn(|value| request.limited(stock.level(values[value], references[value])));
        request.record(cells.at(cell), levels);
    }
    let listed = request.listed();
    for face in 0..FACES {
        if face == listed { break; }
        if !request.measures(faces.classes[face]) { continue; }
        let [width, height] = stock.face_size(face);
        let size = stock.cell_size(width.wrapping_mul(height));
        let [red, green, blue, other_green] = stock.face(face);
        let [red, blue] = [(red, gains[0]), (blue, gains[1])].map(|(sum, gain)| stock.scaled(sum).wrapping_mul(u64::from(gain)) >> 7);
        let values = Colours { red, green: green.wrapping_add(other_green), blue }.weighted(&white);
        let levels = core::array::from_fn(|value| request.limited(stock.long_level(values[value], u64::from(request.rates[value]) * u64::from(size))));
        request.record(faces.at(face), levels);
    }
    Answer { row: request.row, _4: 0, cells: Outside::count(cells.classes.iter()), faces: Outside::count(faces.classes.iter().take(listed)) }
}

impl Request {
    fn measures(&self, class: Class) -> bool { self.after_reference != 0 || Pass::of(self.pass).measures(class) }

    /// With the difference of two levels: `0xf627d0`, `0xf62830`.
    fn limited(&self, level: i32) -> i16 {
        if level > i32::from(self.ceiling) { self.ceiling } else { level.max(i32::from(self.floor)) as i16 }
    }

    /// Takes a cell's levels in this frame, unless a shorter exposure shows that the longer one was within its bounds:
    /// then the cell gets the level at which the longer one was full.
    #[inline(never)]
    fn record(&self, place: Place<'_>, levels: [i16; 4]) {
        let pass = Pass::of(self.pass);
        let [level, ..] = levels;
        let bound = i32::from(self.highest) + i32::from(self.lower_exposure);
        let below = pass == Pass::Shorter && i32::from(self.exposure) + i32::from(level) < bound;
        if below && self.after_reference != 0 && *place.class != Class::BRIGHT { return; }
        if !pass.is_last() { *place.class = Class::of(level, self); }
        let bound = bound as i16;
        let bound = (below && bound != i16::MIN).then_some(bound);
        for (held, level) in place.levels.into_iter().zip(levels) { *held = bound.unwrap_or(level.wrapping_add(self.exposure)); }
    }
}

impl Outside {
    fn count<'a>(classes: impl Iterator<Item = &'a Class>) -> Self {
        classes.fold(Self::default(), |Self { dark, bright }, class| Self { dark: dark + u16::from(*class == Class::DARK), bright: bright + u16::from(*class == Class::BRIGHT) })
    }
}
