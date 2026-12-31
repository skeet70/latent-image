//! The generator of frame timing that stock uses, the first of two.
use crate::registers::{Device, Register};
use image_blocks::{Error, at_most, within};

pub(crate) fn clear_hold(device: &mut impl Device) { device.write(Register::GENERATOR_HOLD, 0); }
#[inline(never)]
pub fn start(device: &mut impl Device) {
    device.write(Register::GENERATOR_LOAD, 1);
    device.change(Register::GENERATOR_RUN, |others| others | 1);
}
#[inline(never)]
pub fn stop(device: &mut impl Device) { device.change(Register::GENERATOR_RUN, |others| others & !1); }
pub(crate) fn runs(device: &mut impl Device) -> bool { device.read(Register::GENERATOR_RUN) & 1 != 0 }

/// Two choices of three, and bit 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mode { upper: u32, lower: u32, bit0: bool }
impl Mode {
    /// Stock's request, of which it takes a word that is no choice for 0.
    pub const fn new(words: &[u32; 3]) -> Self {
        const fn choice(word: u32) -> u32 { if word <= 2 { word } else { 0 } }
        Self { upper: choice(words[0]), lower: choice(words[1]), bit0: words[2] == 1 }
    }
    pub fn write(self, device: &mut impl Device) { device.write(Register::GENERATOR_MODE, self.upper << 16 | self.lower << 1 | u32::from(self.bit0)); }
}

/// The current and the next setting of the generator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot { Current, Next }

/// Stock's request, of which `Slot::Next` does not take `bit31`.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct PeriodWords { counts: [u16; 4], bit31: u32, divider: u8 }

/// Clocks and lines of a frame: two pairs of counts from 1 to 0x4000.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Period { counts: [u32; 4], bit31: bool, divider: u32 }
impl Period {
    pub fn parse(words: &PeriodWords, slot: Slot) -> Result<Self, Error> {
        let mut counts = [0; 4];
        for (count, word) in counts.iter_mut().zip(words.counts) { *count = within(word.into(), 1, 0x4000).ok_or(Error::Argument)?; }
        Ok(Self { counts, bit31: slot == Slot::Current && words.bit31 == 1, divider: at_most(words.divider.into(), 0xf).ok_or(Error::Argument)? })
    }
    pub fn write(self, device: &mut impl Device, slot: Slot) {
        let first = match slot { Slot::Current => 0x054, Slot::Next => 0x060 };
        let [a, b, c, d] = self.counts;
        for (index, value) in [(a - 1) << 16 | (b - 1), (c - 1) << 16 | (d - 1) | u32::from(self.bit31) << 31, self.divider].into_iter().enumerate() {
            device.write(Register::repeated(first, 4, index), value);
        }
    }
}
