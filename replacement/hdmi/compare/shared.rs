//! Televisions, and stock's register writes without its sound.

use stock_compare::{DeviceWrite, Random};
use xm1_hdmi::capabilities::BLOCK_BYTES;
use xm1_hdmi::transmitter::register;

pub const TRANSMITTER: u32 = 0xfff7_6000;
pub const STAGE: u32 = 0xfff7_7000;

fn seal(mut block: [u8; BLOCK_BYTES]) -> [u8; BLOCK_BYTES] {
    block[BLOCK_BYTES - 1] = 0;
    block[BLOCK_BYTES - 1] = block.iter().fold(0u8, |sum, &byte| sum.wrapping_sub(byte));
    block
}

pub fn first_block(further: u8, random: &mut Random) -> [u8; BLOCK_BYTES] {
    let mut block: [u8; BLOCK_BYTES] = std::array::from_fn(|_| random.below(256) as u8);
    block[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
    block[126] = further;
    seal(block)
}

/// Stock takes the format list only from the front of the first of these blocks.
pub fn further_block(with_formats: bool, random: &mut Random) -> [u8; BLOCK_BYTES] {
    const CODES: [u8; 14] = [2, 3, 4, 5, 6, 16, 17, 19, 20, 21, 31, 32, 34, 63];
    let mut data = Vec::new();
    if with_formats {
        let count = random.below(20) as u8;
        data.push(0x40 | count);
        data.extend((0..count).map(|_| random.pick(&CODES) | if random.one_in(4) { 0x80 } else { 0 }));
    }
    for _ in 0..random.below(5) {
        match random.below(4) {
            0 => data.extend([0x23, 0x09, 0x07, 0x07]),
            1 => data.extend([0x83, 0x01, 0, 0]),
            2 => data.extend([0x65, 0x03, 0x0c, 0x00, 0x10, 0x00]),
            _ => data.extend([0x67, 0xd8, 0x5d, 0xc4, 0x01, 0x78, 0x80, 0x03]),
        }
    }
    let mut block = [0; BLOCK_BYTES];
    block[..4].copy_from_slice(&[2, 3, 4 + data.len() as u8, 0x71]);
    block[4..4 + data.len()].copy_from_slice(&data);
    seal(block)
}

/// Removes stock's sound: the sample clock's registers and the audio frame, up to the mute that follows it.
pub fn without_sound(writes: Vec<DeviceWrite>) -> Vec<DeviceWrite> {
    const AUDIO_FRAME: u32 = 8;
    let sample_clock = TRANSMITTER + 4..=TRANSMITTER + 0x50;
    let mut input_format = None;
    let mut in_audio_frame = false;
    writes
        .into_iter()
        .filter(|write| {
            if write.address == register::FRAME_KIND.0 {
                in_audio_frame = write.value == AUDIO_FRAME;
            } else if write.address == register::MUTE.0 {
                in_audio_frame = false;
            }
            let repeated = write.address == register::INPUT_FORMAT.0 && input_format.replace(write.value) == Some(write.value);
            !in_audio_frame && !repeated && !sample_clock.contains(&write.address)
        })
        .collect()
}
