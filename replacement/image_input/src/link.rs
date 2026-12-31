//! The command link to the sensor that stock uses, the first of two.
use crate::registers::{Device, Register};

pub(crate) const MOST_COMMANDS: u32 = 0x200;

pub(crate) fn send(device: &mut impl Device, on: bool) { device.write(Register::LINK_SEND, on.into()); }
pub(crate) fn busy(device: &mut impl Device) -> bool { device.read(Register::LINK_STATUS) & 1 != 0 }
/// How many commands a transfer has and the bytes of each, 1 or more. `upper` is at most 3.
pub(crate) fn write(device: &mut impl Device, upper: u32, commands: u32, bytes: u32) {
    device.write(Register::LINK_FORM, upper << 16 | LOWER);
    device.write(Register::LINK_COUNTS, (commands - 1) << 16 | (bytes - 1));
}
/// The one value that stock's callers give.
const LOWER: u32 = 2;
