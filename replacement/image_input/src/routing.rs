use crate::registers::{Device, Register};
use image_blocks::{Error, at_most, field, flag, with};

/// Where a switch of stock's request lies in `Register::ROUTING`.
const SWITCHES: [u32; 8] = [16, 17, 24, 25, 23, 15, 7, 8];
const ROUTES: u32 = 2;

/// Eight switches and the route, in the order of stock's request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Routing { switches: [bool; 8], route: u32 }
impl Routing {
    pub(crate) fn parse(words: &[u32; 9]) -> Result<Self, Error> {
        let mut switches = [false; 8];
        for (switch, word) in switches.iter_mut().zip(words) { *switch = flag(*word).ok_or(Error::Argument)?; }
        Ok(Self { switches, route: at_most(words[8], ROUTES).ok_or(Error::Argument)? })
    }
    pub(crate) fn write(self, device: &mut impl Device) {
        let others = device.read(Register::ROUTING);
        let routed = SWITCHES.iter().zip(self.switches).fold(others, |register, (shift, on)| with(register, *shift, 1, on.into()));
        device.write(Register::ROUTING, with(routed, 0, 2, self.route));
    }
    pub(crate) fn read(device: &mut impl Device) -> [u32; 9] {
        let register = device.read(Register::ROUTING);
        let route = field(register, 0, 2);
        core::array::from_fn(|index| match SWITCHES.get(index) {
            Some(shift) => field(register, *shift, 1),
            None if route <= ROUTES => route,
            None => 0,
        })
    }
}

/// `mode` excludes the switches of bits 24 and 16.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Sync { mode: u32, bit28: bool, bit24: bool, bit20: bool, bit16: bool }
impl Sync {
    pub(crate) fn parse(words: &[u32; 5]) -> Result<Self, Error> {
        let switch = |index: usize| flag(words[index]).ok_or(Error::Argument);
        let sync = Self { mode: at_most(words[0], 2).ok_or(Error::Argument)?, bit28: switch(1)?, bit24: switch(2)?, bit20: switch(3)?, bit16: switch(4)? };
        if sync.mode != 0 && (sync.bit24 || sync.bit16) { Err(Error::Argument) } else { Ok(sync) }
    }
    pub(crate) fn write(self, device: &mut impl Device) {
        let bit = |on: bool, shift: u32| u32::from(on) << shift;
        device.write(Register::SYNC, self.mode | bit(self.bit28, 28) | bit(self.bit24, 24) | bit(self.bit20, 20) | bit(self.bit16, 16));
    }
}

const FORMATS: u32 = 6;

/// The upper of the two formats in `Register::FORMAT`, with the switches of bits 20 and 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SensorFormat { format: u32, bit20: bool, bit0: bool }
impl SensorFormat {
    pub(crate) fn parse(words: &[u32; 3]) -> Result<Self, Error> {
        (|| Some(Self { format: at_most(words[0], FORMATS)?, bit20: flag(words[1])?, bit0: flag(words[2])? }))().ok_or(Error::Argument)
    }
    pub(crate) fn write(self, device: &mut impl Device) {
        let others = device.read(Register::FORMAT);
        device.write(Register::FORMAT, with(with(with(others, 24, 3, self.format), 20, 1, self.bit20.into()), 0, 1, self.bit0.into()));
    }
    pub(crate) fn read(device: &mut impl Device) -> [u32; 3] {
        let register = device.read(Register::FORMAT);
        let format = field(register, 24, 3);
        [if format <= FORMATS { format } else { 0 }, field(register, 20, 1), field(register, 0, 1)]
    }
}

/// The lower format of `Register::FORMAT`, with the choice of bits 8 and 9.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DeliveredFormat { format: u32, choice: u32 }
impl DeliveredFormat {
    pub(crate) fn parse(words: &[u32; 2]) -> Result<Self, Error> {
        (|| Some(Self { format: at_most(words[0], FORMATS)?, choice: at_most(words[1], 2)? }))().ok_or(Error::Argument)
    }
    pub(crate) fn write(self, device: &mut impl Device) {
        let others = device.read(Register::FORMAT);
        device.write(Register::FORMAT, with(with(others, 16, 3, self.format), 8, 2, self.choice));
    }
}

/// Bit 4 of `Register::FORMAT`.
pub(crate) fn set_format_bit4(device: &mut impl Device, on: bool) {
    let others = device.read(Register::FORMAT);
    device.write(Register::FORMAT, with(others, 4, 1, on.into()));
}

/// The three words of stock's request to begin or end the delivery of frames. Any word but 1 leaves its switch off; the
/// first is on for any word but 0.
pub(crate) fn deliver(device: &mut impl Device, words: &[u32; 3]) {
    device.write(Register::DELIVERY, u32::from(words[0] != 0) << 16 | u32::from(words[2] == 1) << 1 | u32::from(words[1] == 1));
}

/// What reaches the monitor: one of two pairs, and the switch of bit 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Monitor { first_pair: bool, bit1: bool, bit9: bool, bit0: bool }
impl Monitor {
    pub(crate) fn parse(words: &[u32; 5]) -> Result<Self, Error> {
        let on = |index: usize| words[index] == 1;
        let (first, second) = (on(0) || on(1), on(2) || on(3));
        if first && second { return Err(Error::Argument); }
        let pair = if first { 0 } else { 2 };
        // Without a pair, stock leaves out what the words hold.
        let bit = |index: usize| (first || second) && words[index] & 1 != 0;
        Ok(Self { first_pair: first, bit1: bit(pair), bit9: bit(pair + 1), bit0: on(4) })
    }
    pub(crate) fn write(self, device: &mut impl Device) {
        device.write(Register::MONITOR, u32::from(self.first_pair) << 16 | u32::from(self.bit9) << 9 | u32::from(self.bit1) << 1 | u32::from(self.bit0));
    }
    /// The words of `parse`, each pair in the other order: its caller writes them back, and stock's register shows it.
    pub(crate) fn read(device: &mut impl Device) -> [u32; 5] {
        let register = device.read(Register::MONITOR);
        let (bit1, bit9, bit0) = (field(register, 1, 1), field(register, 9, 1), field(register, 0, 1));
        if field(register, 16, 1) == 1 { [bit9, bit1, 0, 0, bit0] } else { [0, 0, bit9, bit1, bit0] }
    }
}
pub(crate) fn select_monitor_source(device: &mut impl Device, second: bool) { device.write(Register::MONITOR_SOURCE, second.into()); }
