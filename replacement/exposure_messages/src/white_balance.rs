//! Message `0x3c0f`: the white balance measured from the middle of a frame, for the custom white balance.
use crate::{colour::Weights, settings::{Setting, Settings}};
use core::num::NonZeroU32;

/// The request without its callback.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct Request {
    pub _00: u32,
    pub statistics: u32,
    /// Whose weights stand in for a frame that cannot be measured.
    pub variant: i16,
    pub _0a: u16,
    /// Of a cell.
    pub size: [u32; 2],
    pub _14: [u32; 5],
}

const _: () = assert!(size_of::<Request>() == 0x28);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Outcome { Measured = 0, TooBright = 1, TooDark = 2 }

/// What the callback receives.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct Answer { weights: Weights, _6: u16, outcome: Outcome }

/// Red, green, blue and green.
#[derive(Clone, Copy)]
pub struct Plane(pub u32);

pub trait Stock: Settings {
    fn amount(&self, plane: Plane, cell: u32) -> u32;
    fn white_balance(&self, variant: i16) -> Weights;
}

/// The least levels of red, green and blue, then the most.
const LEAST: Setting = Setting(0x7ca8);
const MOST: Setting = Setting(0x7cae);
#[derive(Clone, Copy)]
struct Bounds { least: Setting, most: Setting }

/// Green's weight, and what the others are measured against.
const BASE: Setting = Setting(0x7cb6);
const RED_WEIGHTS: Bounds = Bounds { least: Setting(0x7cb4), most: Setting(0x7cba) };
const BLUE_WEIGHTS: Bounds = Bounds { least: Setting(0x7cb8), most: Setting(0x7cbe) };

/// `0xfe7300`.
pub fn measure(request: &Request, stock: &impl Stock) -> Answer {
    let quarter = NonZeroU32::new(request.size[0].wrapping_mul(request.size[1]) / 4).unwrap_or(NonZeroU32::MIN);
    let mut outcome = Outcome::Measured;
    let mut level = |plane: Plane| {
        let level = middle(plane, quarter, stock);
        let colour = 2 * (plane.0 & 1) + 4 * (plane.0 >> 1 & !plane.0 & 1);
        if level < u32::from(stock.word(LEAST.plus(colour))) {
            outcome = Outcome::TooDark;
        } else if level > u32::from(stock.word(MOST.plus(colour))) && outcome == Outcome::Measured {
            outcome = Outcome::TooBright;
        }
        level
    };
    let (red, green, blue, other_green) = (level(Plane(0)), level(Plane(1)), level(Plane(2)), level(Plane(3)));
    let weights = if outcome == Outcome::Measured {
        let base = stock.word(BASE);
        let wanted = u32::from(base).wrapping_mul(green.wrapping_add(other_green) >> 1).wrapping_mul(10);
        Weights { green: base, red: weight(wanted, red), blue: weight(wanted, blue) }
    } else {
        stock.white_balance(request.variant)
    };
    Answer { weights: bounded(weights, stock), _6: 0, outcome }
}

/// The level of the four rows and columns in the middle.
#[inline(never)]
fn middle(plane: Plane, quarter: NonZeroU32, stock: &impl Stock) -> u32 {
    let (mut sum, mut at) = (0u64, 0);
    while at < 16 {
        sum += u64::from(stock.amount(plane, 6 * 16 + 6 + (at & 3) + (at >> 2) * 16));
        at += 1;
    }
    (sum / u64::from(quarter.get()) >> 4) as u32
}

/// `wanted` holds tenths, which are rounded.
#[inline(never)]
fn weight(wanted: u32, level: u32) -> u16 {
    match wanted.checked_div(level) { Some(tenths) if tenths < 0x9_fffb => ((tenths + 5) / 10) as u16, _ => u16::MAX }
}

#[inline(never)]
fn within(weight: u16, bounds: Bounds, settings: &impl Settings) -> u16 {
    let most = settings.word(bounds.most);
    if weight > most { most } else { weight.max(settings.word(bounds.least)) }
}

/// `0xef4600` for a measured white balance.
fn bounded(weights: Weights, settings: &impl Settings) -> Weights {
    Weights { green: weights.green.clamp(0x100, 0x7fff), red: within(weights.red, RED_WEIGHTS, settings), blue: within(weights.blue, BLUE_WEIGHTS, settings) }
}
