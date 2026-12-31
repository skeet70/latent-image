//! The USB controller at `0xfff54000` and its transfer unit at `0xfff55000`. Interrupts 84 and 85, core 0.

use core::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Half(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Word(pub u32);

pub trait Port {
    fn half(&mut self, register: Half) -> u16;
    fn set_half(&mut self, register: Half, value: u16);
    fn word(&mut self, register: Word) -> u32;
    fn set_word(&mut self, register: Word, value: u32);
    /// Without a task switch.
    fn wait(&mut self, time: Duration);
    /// Request `0x70b` of user 30, level 11 or 0.
    fn clock(&mut self, on: bool);
    /// Writes this core's whole data cache back to memory. The transfer unit reads memory alone.
    fn clean_cache(&mut self);
}

/// The transfer unit takes physical addresses in words of 4.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BusAddress(pub u32);

pub mod register {
    use super::{Half, Word};

    /// Bit 2, 3: the control and the bulk packet from the host stay in their buffers.
    pub const HOLD: Half = Half(0xfff5_4004);
    /// `16` refuses the control request. Bit 1: off the bus. Bits 8 to 11: test signals.
    pub const CONTROL: Half = Half(0xfff5_4008);
    pub const BUS_STATE: Half = Half(0xfff5_4018);
    pub const CAUSES: [Half; 3] = [Half(0xfff5_402c), Half(0xfff5_4030), Half(0xfff5_4034)];
    /// A one hides the cause.
    pub const MASKS: [Half; 3] = [Half(0xfff5_4040), Half(0xfff5_4044), Half(0xfff5_4048)];
    /// A zero takes the cause back.
    pub const ANSWERS: [Half; 3] = [Half(0xfff5_4054), Half(0xfff5_4058), Half(0xfff5_405c)];
    pub const PATHS: [Half; 3] = [Half(0xfff5_4068), Half(0xfff5_406c), Half(0xfff5_4070)];
    pub const EMPTY: Half = Half(0xfff5_4080);
    pub const PACKET_READY: Half = Half(0xfff5_4088);
    pub const POWER: Half = Half(0xfff5_4090);
    pub const ENDPOINTS_LOW: Half = Half(0xfff5_4094);
    pub const ENDPOINTS_HIGH: Half = Half(0xfff5_4098);
    /// Bit 14: high speed.
    pub const SPEED: Half = Half(0xfff5_409c);
    pub const FIRST_CLEAR: Half = Half(0xfff5_40ac);
    pub const CONTROL_PACKET_WORDS: Word = Word(0xfff5_4180);
    pub const CONTROL_PACKET_BYTES: Half = Half(0xfff5_4184);
    /// Each read takes the next word.
    pub const SETUP: Word = Word(0xfff5_4188);
    pub const BULK_PACKET: Word = Word(0xfff5_4190);
    pub const BULK_PACKET_BYTES: Half = Half(0xfff5_4194);
    pub const CONTROL_HALT: Half = Half(0xfff5_41ec);
    pub const FROM_HOST_HALT: Half = Half(0xfff5_41f0);
    pub const TO_HOST_HALT: Half = Half(0xfff5_41f4);
    pub const NOTICE_HALT: Half = Half(0xfff5_41f8);
    pub const ADDRESS: Half = Half(0xfff5_4218);
    pub const CONFIGURATION: Half = Half(0xfff5_421c);

    pub const LINK_RESET: Word = Word(0xfff5_5100);
    /// Bit 31: cable in.
    pub const LINK: Word = Word(0xfff5_5104);
    /// Bit 0: a transfer. Bit 4: from the host. Bit 12: high speed. Bit 16: reset.
    pub const TRANSFER: Word = Word(0xfff5_5108);
    pub const TRANSFER_START: Word = Word(0xfff5_510c);
    pub const TRANSFER_CLEAR: Word = Word(0xfff5_5114);
    pub const PART_WORD: Word = Word(0xfff5_511c);
    pub const TO_HOST_BYTES: Word = Word(0xfff5_5124);
    pub const LINK_INTERRUPTS: Word = Word(0xfff5_512c);
    pub const CONTROLLER_RESET: Half = Half(0xfff5_52fc);

    /// Data for the computer goes through the first channel. The second stays off.
    const CHANNEL: u32 = 0xfff5_5800;
    pub const CHANNEL_RUN: [Word; 2] = [Word(CHANNEL + 4), Word(CHANNEL + 0x84)];
    pub const CHANNEL_DONE: Word = Word(CHANNEL + 0xc);
    pub const CHANNEL_STATE: Word = Word(CHANNEL + 0x10);
    pub const CHANNEL_KIND: Word = Word(CHANNEL + 0x20);
    pub const CHANNEL_ADDRESS: Word = Word(CHANNEL + 0x24);
    pub const CHANNEL_BYTES: Word = Word(CHANNEL + 0x28);
    pub const CHANNEL_CLEAR: Word = Word(CHANNEL + 0x44);
}
use register::{PACKET_READY, PART_WORD};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToHost {
    Control,
    Bulk,
    Notice,
}

impl ToHost {
    const fn index(self) -> u32 {
        match self {
            Self::Control => 0,
            Self::Bulk => 1,
            Self::Notice => 2,
        }
    }

    pub const fn packet(self) -> Word {
        Word(0xfff5_418c + self.index() * 8)
    }
}

/// Stock `0xd7af90`.
pub fn put_packet<P: Port>(port: &mut P, to: ToHost, bytes: &[u8]) {
    let mut words = bytes.chunks_exact(4);
    for word in &mut words {
        port.set_word(to.packet(), little(word));
    }
    let rest = words.remainder();
    if !rest.is_empty() {
        port.set_word(PART_WORD, [0, 0xe_0000, 0xc_0000, 0x8_0000][rest.len()]);
        port.set_word(to.packet(), little(rest));
    }
    port.set_word(PART_WORD, 16 + rest.len() as u32);
    port.set_half(PACKET_READY, 1 << to.index());
}

/// Stock `0xd7ce48`.
pub fn take_packet<P: Port>(port: &mut P, from: Word, to: &mut [u8]) {
    for part in to.chunks_mut(4) {
        let word = port.word(from).to_le_bytes();
        part.copy_from_slice(&word[..part.len()]);
    }
}

fn little(bytes: &[u8]) -> u32 {
    bytes.iter().rev().fold(0, |word, &byte| word << 8 | u32::from(byte))
}
