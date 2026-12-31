use crate::registers::{Device, Register};
use image_blocks::{Error, Half, at_most, flag, with, within};

/// One of the two generators of frame timing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Generator(pub(crate) Half);
impl Generator {
    const fn register(self, first: u16) -> Register { Register::repeated(first, 0x28, self.0 as usize) }
    const fn hold(self) -> Register { self.register(0x044) }
    const fn run(self) -> Register { self.register(0x048) }
    const fn load(self) -> Register { self.register(0x04c) }
    const fn mode(self) -> Register { self.register(0x050) }

    pub(crate) fn clear_hold(self, device: &mut impl Device) { device.write(self.hold(), 0); }
    pub(crate) fn start(self, device: &mut impl Device) {
        device.write(self.load(), 1);
        let others = device.read(self.run());
        device.write(self.run(), others | 1);
    }
    pub(crate) fn stop(self, device: &mut impl Device) {
        let others = device.read(self.run());
        device.write(self.run(), others & !1);
    }
    pub(crate) fn runs(self, device: &mut impl Device) -> bool { device.read(self.run()) & 1 != 0 }
}

/// `first_runs` is bit 16 of the first generator's run register, which only a request for the second carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Mode { generator: Generator, upper: u32, lower: u32, bit0: bool, first_runs: Option<bool> }
impl Mode {
    pub(crate) fn parse(generator: u32, words: &[u32; 4]) -> Result<Self, Error> {
        (|| {
            let half = Half::new(generator)?;
            let first_runs = if half == Half::Second { Some(flag(words[3])?) } else { None };
            Some(Self { generator: Generator(half), upper: at_most(words[0], 2)?, lower: at_most(words[1], 2)?, bit0: flag(words[2])?, first_runs })
        })().ok_or(Error::Argument)
    }
    pub(crate) fn write(self, device: &mut impl Device) {
        device.write(self.generator.mode(), self.upper << 16 | self.lower << 1 | u32::from(self.bit0));
        if let Some(on) = self.first_runs {
            let run = Generator(Half::First).run();
            let others = device.read(run);
            device.write(run, with(others, 16, 1, on.into()));
        }
    }
}

/// The current and the next setting of a generator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slot { Current, Next }

/// Stock's request, of which `Slot::Next` does not take `bit31`.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct PeriodWords { counts: [u16; 4], bit31: u32, divider: u8 }

/// Clocks and lines of a frame: two pairs of counts from 1 to 0x4000.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Period { counts: [u32; 4], bit31: bool, divider: u32 }
impl Period {
    pub(crate) fn parse(words: &PeriodWords, slot: Slot) -> Result<Self, Error> {
        let mut counts = [0; 4];
        for (count, word) in counts.iter_mut().zip(words.counts) { *count = within(word.into(), 1, 0x4000).ok_or(Error::Argument)?; }
        let bit31 = match slot { Slot::Current => flag(words.bit31).ok_or(Error::Argument)?, Slot::Next => false };
        Ok(Self { counts, bit31, divider: at_most(words.divider.into(), 0xf).ok_or(Error::Argument)? })
    }
    pub(crate) fn write(self, device: &mut impl Device, generator: Generator, slot: Slot) {
        let first = match slot { Slot::Current => 0x054, Slot::Next => 0x060 };
        let [a, b, c, d] = self.counts;
        for (index, value) in [(a - 1) << 16 | (b - 1), (c - 1) << 16 | (d - 1) | u32::from(self.bit31) << 31, self.divider].into_iter().enumerate() {
            device.write(generator.register(first + 4 * index as u16), value);
        }
    }
}
