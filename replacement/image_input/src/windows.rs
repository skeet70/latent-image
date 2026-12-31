use crate::registers::{Device, Register};
use image_blocks::{Error, Half, at_most, field, flag, with, within};

/// One of the block's four windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Frame { Readout(Half), Stage, Region }
impl Frame {
    const fn registers(self) -> [Register; 2] {
        let first = match self { Self::Readout(half) => 0x014 + 8 * half as u16, Self::Stage => 0x028, Self::Region => 0x034 };
        [Register::repeated(first, 4, 0), Register::repeated(first, 4, 1)]
    }
    const fn width_bits(self) -> u32 { match self { Self::Readout(_) => 13, Self::Stage | Self::Region => 12 } }
}

/// A window in stock's order: left, width, top, height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub(crate) struct Window { pub(crate) left: u16, pub(crate) width: u16, pub(crate) top: u16, pub(crate) height: u16 }
const HEIGHT_BITS: u32 = 14;
const LAST_START: u32 = 0x3fff;
impl Window {
    /// Refused: a window that does not fit the fields of `frame`.
    pub(crate) fn write(self, device: &mut impl Device, frame: Frame) -> Result<(), Error> {
        let packed = |start: u16, length: u16, bits: u32| Some(within(length.into(), 1, 1 << bits)? - 1 | at_most(start.into(), LAST_START)? << 16);
        let columns = packed(self.left, self.width, frame.width_bits()).ok_or(Error::Argument)?;
        let rows = packed(self.top, self.height, HEIGHT_BITS).ok_or(Error::Argument)?;
        let [first, second] = frame.registers();
        device.write(first, columns);
        device.write(second, rows);
        Ok(())
    }
    pub(crate) fn read(device: &mut impl Device, frame: Frame) -> Self {
        let [columns, rows] = frame.registers().map(|register| device.read(register));
        let start = |register: u32| field(register, 16, 14) as u16;
        let length = |register: u32, bits: u32| (field(register, 0, bits) + 1) as u16;
        Self { left: start(columns), width: length(columns, frame.width_bits()), top: start(rows), height: length(rows, HEIGHT_BITS) }
    }
}

pub(crate) fn set_line_length(device: &mut impl Device, length: u16) -> Result<(), Error> {
    device.write(Register::LINE_LENGTH, at_most(length.into(), 0x3000).ok_or(Error::Argument)?);
    Ok(())
}
pub(crate) fn set_offset(device: &mut impl Device, offset: u16) -> Result<(), Error> {
    device.write(Register::OFFSET, at_most(offset.into(), 0x1fff).ok_or(Error::Argument)?);
    Ok(())
}

/// Bit 7 of `Register::REGION_CONTROL`.
pub(crate) fn set_region_bit7(device: &mut impl Device, on: bool) {
    let others = device.read(Register::REGION_CONTROL);
    device.write(Register::REGION_CONTROL, with(others, 7, 1, on.into()));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RegionControl { bit12: bool, bit8: bool, choice: u32 }
impl RegionControl {
    pub(crate) fn parse(words: &[u32; 3]) -> Result<Self, Error> {
        (|| Some(Self { bit12: flag(words[0])?, bit8: flag(words[1])?, choice: at_most(words[2], 2)? }))().ok_or(Error::Argument)
    }
    pub(crate) fn write(self, device: &mut impl Device) {
        let others = device.read(Register::REGION_CONTROL);
        device.write(Register::REGION_CONTROL, with(with(with(others, 12, 1, self.bit12.into()), 8, 1, self.bit8.into()), 0, 2, self.choice));
    }
}
