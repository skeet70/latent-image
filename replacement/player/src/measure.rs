//! Histogram and blown highlights of a shown photo: stock's `0x0125b7dc` with the area of `0x01252608`, and
//! `0x0125bf14`.

use crate::geometry::Placement;
use crate::Refusal;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Luma,
    Red,
    Green,
    Blue,
}

/// The lines and columns of a display buffer that a histogram counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MeasuredArea {
    pub top: u32,
    pub bottom: u32,
    pub left: u32,
    pub right: u32,
    pub stride: u32,
    pub height: u32,
}

impl MeasuredArea {
    /// `placement` is the one after a turn.
    pub fn of(placement: &Placement) -> Self {
        let Placement { buffer, native, borders, .. } = placement;
        let spare = i32::from(buffer.width) - i32::from(native.width);
        let left = (i32::from(borders.left) - i32::from(borders.right)) / 2 + spare / 2;
        let (top, bottom) = (u32::from(borders.top), u32::from(borders.bottom));
        Self {
            top,
            bottom,
            left: left.max(0) as u32,
            right: (spare - left).max(0) as u32,
            stride: buffer.width.into(),
            height: u32::from(native.height) + top + bottom,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Histogram(pub [u32; 256]);

impl Histogram {
    /// Counts the first pixel of every pair, on every second line for luma and every fourth for a colour. In place: the
    /// task has 4 KiB of stack.
    pub fn count(&mut self, memory: &[u32], area: &MeasuredArea, channel: Channel) -> Result<(), Refusal> {
        let stride = (area.stride / 2) as usize;
        let columns = area.stride.checked_sub(area.right + area.left + 8).ok_or(Refusal::Shape)? / 2;
        let lines = area.height.checked_sub(area.bottom).ok_or(Refusal::Shape)?;
        let every = if channel == Channel::Luma { 2 } else { 4 };
        self.0.fill(0);
        for line in (area.top + 2) / every + 1..lines / every {
            let first = (line * every) as usize * stride + ((area.left + 4) / 2) as usize;
            for &pair in memory.get(first..first + columns as usize).ok_or(Refusal::Target)? {
                self.0[usize::from(level(pair, channel))] += 1;
            }
        }
        Ok(())
    }
}

fn level(pair: u32, channel: Channel) -> u8 {
    let [luma, _, blue, red] = pair.to_le_bytes().map(i32::from);
    let (blue, red) = (blue - 128, red - 128);
    let level = match channel {
        Channel::Luma => luma,
        Channel::Red => luma + red * 1402 / 1000,
        Channel::Green => (luma * 1000 - red * 713 - blue * 330) / 1000,
        Channel::Blue => luma + blue * 1772 / 1000,
    };
    level.clamp(0, 255) as u8
}

/// The luma from which stock marks a pixel: configuration byte `0x25a`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct BlownFrom(pub u8);

impl BlownFrom {
    pub fn marks(self, pair: u32) -> bool {
        let [first, second, ..] = pair.to_le_bytes();
        first >= self.0 || second >= self.0
    }
}
