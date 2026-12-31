//! The capability channel to the television, at `0xfff76248` and in the window `0xfff77200`.

use core::time::Duration;

use crate::capabilities::BLOCK_BYTES;
use crate::transmitter::register::{STAGE_CONTROL, STAGE_POWER};
use crate::transmitter::{change, Port, Register};

const REQUEST: Register = Register(0xfff7_6248);
/// Bit 1: failed, bit 2: done. A one clears.
const OUTCOME: Register = Register(0xfff7_6250);
const OUTCOME_MORE: Register = Register(0xfff7_6254);
/// Both low bits: the lines are free.
const LINES: Register = Register(0xfff7_62dc);
const SEGMENT: Register = Register(0xfff7_6310);
const OFFSET: Register = Register(0xfff7_6314);
const CLOCK_LINE: Register = Register(0xfff7_7084);
/// One byte in each word.
const WINDOW: Register = Register(0xfff7_7200);

const START: u32 = 0xc6;
const STOP: u32 = 0xc0;

/// Stock `0x6d68b0`, without the poll's counters.
pub fn power(port: &mut impl Port) {
    change(port, STAGE_CONTROL, 0, 1 << 3);
    change(port, STAGE_POWER, 0, 1 << 0);
    port.hold(Duration::from_micros(250));
}

pub fn is_free(port: &mut impl Port) -> bool {
    port.read(LINES) & 3 == 3
}

/// Nine clock pulses, so that a television that stopped inside a byte lets go of the line. Stock `0x6d6818`.
pub fn clear(port: &mut impl Port) {
    const HALF: Duration = Duration::from_micros(8);
    const LOW: u32 = 12;
    const HIGH: u32 = 28;
    port.write(CLOCK_LINE, 8);
    port.write(CLOCK_LINE, LOW);
    port.hold(HALF);
    for _ in 0..9 {
        port.write(CLOCK_LINE, HIGH);
        port.hold(HALF);
        port.write(CLOCK_LINE, LOW);
        port.hold(HALF);
    }
    port.write(CLOCK_LINE, HIGH);
    port.hold(HALF);
    port.write(CLOCK_LINE, 0);
}

/// Asks for a block, counted from 0. Stock `0x6d4a60`.
pub fn request(index: u8, port: &mut impl Port) {
    if index == 0 {
        port.write(REQUEST, START);
    }
    port.write(OFFSET, u32::from(index & 1) * BLOCK_BYTES as u32);
    port.write(SEGMENT, u32::from(index >> 1));
}

pub fn stop(port: &mut impl Port) {
    port.write(REQUEST, STOP);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Failed,
    Done,
}

/// The request's end, once.
pub fn outcome(port: &mut impl Port) -> Option<Outcome> {
    let outcome = port.read(OUTCOME);
    port.write(OUTCOME, 0xff);
    port.write(OUTCOME_MORE, 0xff);
    if outcome & 1 << 1 != 0 {
        Some(Outcome::Failed)
    } else if outcome & 1 << 2 != 0 {
        Some(Outcome::Done)
    } else {
        None
    }
}

pub fn block(port: &mut impl Port) -> [u8; BLOCK_BYTES] {
    let mut block = [0; BLOCK_BYTES];
    for (index, byte) in block.iter_mut().enumerate() {
        *byte = port.read(Register(WINDOW.0 + 4 * index as u32)) as u8;
    }
    block
}
