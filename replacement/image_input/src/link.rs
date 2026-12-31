use crate::registers::{Device, Register};
use image_blocks::{Error, Half, at_most, flag, within};

/// One of the two command links to the sensor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Link(pub(crate) Half);
impl Link {
    const fn register(self, first: u16) -> Register { Register::repeated(first, 0x18, self.0 as usize) }

    pub(crate) fn send(self, device: &mut impl Device, on: bool) { device.write(self.register(0x094), on.into()); }
    pub(crate) fn busy(self, device: &mut impl Device) -> bool { device.read(self.register(0x0a8)) & 1 != 0 }
}

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct TransferWords { bit24: u32, upper: u32, lower: u32, commands: u16, bytes: u16 }

/// The form of a transfer: how many commands, and the bytes of each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Transfer { bit24: bool, upper: u32, lower: u32, commands: u32, bytes: u32 }
impl Transfer {
    pub(crate) fn parse(words: &TransferWords) -> Result<Self, Error> {
        (|| Some(Self {
            bit24: flag(words.bit24)?,
            upper: at_most(words.upper, 3)?,
            lower: at_most(words.lower, 7)?,
            commands: within(words.commands.into(), 1, 0x200)?,
            bytes: within(words.bytes.into(), 1, 8)?,
        }))().ok_or(Error::Argument)
    }
    pub(crate) fn write(self, device: &mut impl Device, link: Link) {
        device.write(link.register(0x098), u32::from(self.bit24) << 24 | self.upper << 16 | self.lower);
        device.write(link.register(0x09c), (self.commands - 1) << 16 | (self.bytes - 1));
    }
}
