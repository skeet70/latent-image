//! The transmitter at `0xfff76000` and its output stage at `0xfff77000`: stock's writes for the formats of [`Format`],
//! without the sound.
//!
//! Left out against stock `0x6d6b50`: `0x6d61f8`, whose values are the sample clock's N and CTS (6144, 74250), and the
//! audio frame that `0x6d577c` sends after the picture's. The sound stays muted.

use core::time::Duration;

use crate::{Format, Link, Signal};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct Register(pub u32);

pub mod register {
    use super::Register;

    /// Bits 4 to 7: the transmitter's state.
    pub const STATE: Register = Register(0xfff7_6000);
    pub const INPUT_FORMAT: Register = Register(0xfff7_6054);
    pub const COLOUR: Register = Register(0xfff7_6058);
    /// Bit 0: own timing instead of the display engine's.
    pub const OWN_TIMING: Register = Register(0xfff7_60c0);
    pub const FRAME_ENABLE: Register = Register(0xfff7_6108);
    /// Bits 0 and 2: picture. Bit 1: sound.
    pub const MUTE: Register = Register(0xfff7_6114);
    pub const FRAME_KIND: Register = Register(0xfff7_617c);
    /// The frame's bytes follow, one in each word.
    pub const FRAME: Register = Register(0xfff7_6180);
    pub const LINK: Register = Register(0xfff7_62bc);

    pub const STAGE_18: Register = Register(0xfff7_7018);
    pub const STAGE_LEVEL_24: Register = Register(0xfff7_7024);
    pub const STAGE_28: Register = Register(0xfff7_7028);
    pub const STAGE_2C: Register = Register(0xfff7_702c);
    pub const STAGE_LANES_34: Register = Register(0xfff7_7034);
    pub const STAGE_LANES_38: Register = Register(0xfff7_7038);
    pub const STAGE_LEVEL_3C: Register = Register(0xfff7_703c);
    /// Bit 0 also powers the capability channel.
    pub const STAGE_POWER: Register = Register(0xfff7_7040);
    pub const STAGE_44: Register = Register(0xfff7_7044);
    /// Bit 3 also powers the capability channel. Bit 4: configuration byte `0x119a`.
    pub const STAGE_CONTROL: Register = Register(0xfff7_7050);
    pub const STAGE_58: Register = Register(0xfff7_7058);
}
use register::*;

pub trait Port {
    fn read(&mut self, register: Register) -> u32;
    fn write(&mut self, register: Register, value: u32);
    /// Busy wait.
    fn hold(&mut self, time: Duration);
    /// Lets other tasks run.
    fn sleep(&mut self, time: Duration);
    /// Lets other tasks run until the kernel's next tick.
    fn sleep_tick(&mut self);
}

/// Bit 0 of configuration byte `0x119a`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StageOption(pub bool);

#[derive(Clone, Copy)]
#[repr(u32)]
pub enum State {
    Idle = 1,
    /// The capability channel works.
    Asking = 2,
    Starting = 4,
    Running = 8,
}

const PICTURE_MUTE: u32 = 0b101;
const SOUND_MUTE: u32 = 0b010;
/// Bit 2 alone, which stock sets once more around starting and stopping.
const FINAL_MUTE: u32 = 0b100;

const FRAME_WORDS: u32 = 31;

pub(crate) fn change(port: &mut impl Port, register: Register, clear: u32, set: u32) {
    let value = port.read(register);
    port.write(register, value & !clear | set);
}

pub fn enter(port: &mut impl Port, state: State) {
    change(port, STATE, 0xf0, (state as u32) << 4);
}

/// Brings the transmitter up with picture and sound muted. Stock `0x6d6b50`.
pub fn start(signal: Signal, option: StageOption, port: &mut impl Port) {
    port.write(LINK, match signal.link {
        Link::Hdmi => 0x12,
        Link::Dvi => 0x10,
    });
    port.write(STAGE_CONTROL, u32::from(option.0) << 4 | 8);
    port.write(STAGE_LEVEL_24, 0);
    port.write(STAGE_28, 0);
    port.write(STAGE_58, 0);
    port.write(STAGE_2C, 0x55);
    for register in [STAGE_18, STAGE_LANES_34, STAGE_LANES_38, STAGE_POWER, STAGE_44, STAGE_LEVEL_3C] {
        port.write(register, 0);
    }

    port.write(INPUT_FORMAT, 0x21);
    port.write(COLOUR, 0x35);
    port.write(OWN_TIMING, 0);
    describe_picture(signal.format, port);
    change(port, MUTE, 0, PICTURE_MUTE | SOUND_MUTE);

    port.write(STAGE_LEVEL_3C, match signal.format {
        Format::Interlaced1080At60 | Format::Interlaced1080At50 => 4,
        Format::Progressive480 => 0,
    });
    port.write(STAGE_LEVEL_24, 0);
    port.write(STAGE_POWER, 1);
    port.hold(Duration::from_micros(250));
    port.write(STAGE_44, 1);
    port.write(STAGE_POWER, 3);
    port.sleep(Duration::from_millis(6));
    port.write(STAGE_LANES_34, 0xf);
    port.write(STAGE_LANES_38, 0xf);
    port.hold(Duration::from_micros(20));

    enter(port, State::Starting);
    change(port, MUTE, 0, FINAL_MUTE);
    enter(port, State::Running);
}

/// The AVI information frame.
fn describe_picture(format: Format, port: &mut impl Port) {
    const KIND: u32 = 6;
    const HEAD: [u8; 8] = [0x82, 2, 13, 0, 0, 8, 0, 0];

    change(port, FRAME_ENABLE, 0, 1);
    port.write(FRAME_KIND, KIND);
    for word in 0..FRAME_WORDS {
        let byte = match word {
            7 => format.code(),
            _ => HEAD.get(word as usize).copied().unwrap_or(0),
        };
        port.write(Register(FRAME.0 + 4 * word), byte.into());
    }
}

/// Stock `0x6d6e2c` for features 1 and 0.
pub fn show_picture(port: &mut impl Port) {
    change(port, MUTE, PICTURE_MUTE, 0);
}

/// Stock `0x6d6e2c` for features 1 and 1.
pub fn hide_picture(port: &mut impl Port) {
    change(port, MUTE, 0, PICTURE_MUTE);
}

/// Stock `0x6d5df4`, up to the capability channel's restart.
pub fn stop(port: &mut impl Port) {
    change(port, MUTE, 0, FINAL_MUTE);
    port.sleep_tick();
    enter(port, State::Idle);
    rest(port);
}

/// Stock `0x6d5384`.
pub fn rest(port: &mut impl Port) {
    for register in [STAGE_POWER, STAGE_44, STAGE_LANES_34, STAGE_LANES_38] {
        port.write(register, 0);
    }
}
