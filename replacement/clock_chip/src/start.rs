//! What the chip's status asks of a start, stock `0x6a5aac` and `0x69cfa4`.

use crate::chip::Status;

/// Taken by the boot record before the sensors have power, `0x400a0000`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootPins(pub u32);

impl BootPins {
    const SHUTTER_HALF_RELEASED: u32 = 1 << 2;
    const CHIP_ATTENTION: u32 = 1 << 5;

    pub const fn shutter_half_held(self) -> bool {
        self.0 & Self::SHUTTER_HALF_RELEASED == 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// The chip lost its supply: it is set up, and the camera switches off.
    SetUpChip,
    /// Status bit 6. Stock's `0x72b878` tells the UI of it.
    RunAtOnce,
    Run,
    /// If the boot pins show a half press, and it lasts.
    RunIfHeld,
    SwitchOff,
}

pub const fn start(status: Status, pins: BootPins) -> Start {
    let Status(status) = status;
    if status & 0x80 != 0 {
        return Start::SetUpChip;
    }
    if status & 0x40 != 0 {
        return Start::RunAtOnce;
    }
    let settled = status & 0x04 != 0 || pins.0 & BootPins::CHIP_ATTENTION != 0;
    if status & Status::SWITCH_OFF != 0 || !settled {
        return Start::SwitchOff;
    }
    if status & 0x10 != 0 {
        return Start::Run;
    }
    if status & 0x02 == 0 {
        return Start::RunIfHeld;
    }
    Start::SwitchOff
}
