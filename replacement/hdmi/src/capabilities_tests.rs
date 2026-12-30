use crate::capabilities::{further_blocks, BlockFault, Capabilities, BLOCK_BYTES};
use crate::{Format, Link, Signal};

type Block = [u8; BLOCK_BYTES];

const VIDEO_WITH_ALL: [u8; 5] = [0x44, 16, 0x80 | 5, 20, 2];
const HDMI: [u8; 6] = [0x65, 0x03, 0x0c, 0x00, 0x10, 0x00];
const AUDIO: [u8; 4] = [0x23, 0x09, 0x07, 0x07];

const PLAIN: Signal = Signal { format: Format::Progressive480, link: Link::Dvi };

fn sealed(mut block: Block) -> Block {
    block[127] = block[..127].iter().fold(0u8, |sum, &byte| sum.wrapping_sub(byte));
    block
}

fn cta(data: &[&[u8]]) -> Block {
    let data = data.concat();
    let mut block = [0; BLOCK_BYTES];
    block[..3].copy_from_slice(&[2, 3, 4 + data.len() as u8]);
    block[4..4 + data.len()].copy_from_slice(&data);
    sealed(block)
}

fn first(further: u8) -> Block {
    let mut block = [0; BLOCK_BYTES];
    block[1..7].fill(255);
    block[126] = further;
    sealed(block)
}

fn signal(blocks: &[Block]) -> Signal {
    blocks.iter().try_fold(Capabilities::default(), |found, block| found.add(block)).unwrap().signal()
}

fn hdmi(format: Format) -> Signal {
    Signal { format, link: Link::Hdmi }
}

#[test]
fn sixty_fields_come_before_fifty_and_both_before_480_lines() {
    assert_eq!(signal(&[cta(&[&VIDEO_WITH_ALL, &HDMI])]), hdmi(Format::Interlaced1080At60));
    assert_eq!(signal(&[cta(&[&[0x42, 20, 2], &HDMI])]), hdmi(Format::Interlaced1080At50));
    assert_eq!(signal(&[cta(&[&[0x42, 16, 4], &HDMI])]), hdmi(Format::Progressive480));
}

#[test]
fn a_television_without_the_hdmi_mark_gets_480_lines_and_no_packets() {
    assert_eq!(signal(&[]), PLAIN);
    assert_eq!(signal(&[cta(&[&VIDEO_WITH_ALL])]), PLAIN);
}

#[test]
fn the_format_list_counts_behind_other_data_and_in_a_later_block() {
    assert_eq!(signal(&[cta(&[&AUDIO, &HDMI, &VIDEO_WITH_ALL])]), hdmi(Format::Interlaced1080At60));
    assert_eq!(signal(&[cta(&[&HDMI]), cta(&[&VIDEO_WITH_ALL])]), hdmi(Format::Interlaced1080At60));
}

#[test]
fn a_mark_outside_the_data_blocks_does_not_count() {
    let mut block = cta(&[&VIDEO_WITH_ALL]);
    block[60..66].copy_from_slice(&HDMI);
    assert_eq!(signal(&[sealed(block)]), PLAIN);
}

#[test]
fn other_kinds_of_block_say_nothing() {
    let mut map = cta(&[&VIDEO_WITH_ALL, &HDMI]);
    map[0] = 0xf0;
    assert_eq!(signal(&[sealed(map)]), PLAIN);
    let mut early = cta(&[&VIDEO_WITH_ALL, &HDMI]);
    early[1] = 1;
    assert_eq!(signal(&[sealed(early)]), PLAIN);
}

#[test]
fn every_single_wrong_byte_is_refused() {
    let good = cta(&[&VIDEO_WITH_ALL, &HDMI]);
    for index in 0..BLOCK_BYTES {
        let mut block = good;
        block[index] ^= 0x20;
        assert_eq!(Capabilities::default().add(&block), Err(BlockFault::Checksum));
    }
}

#[test]
fn data_that_runs_over_its_end_is_refused() {
    let mut long = cta(&[&VIDEO_WITH_ALL, &HDMI]);
    long[4] = 0x5f;
    assert_eq!(Capabilities::default().add(&sealed(long)), Err(BlockFault::Length));
    for end in [1, 3, 128, 255] {
        let mut block = cta(&[&VIDEO_WITH_ALL, &HDMI]);
        block[2] = end;
        assert_eq!(Capabilities::default().add(&sealed(block)), Err(BlockFault::Length), "end {end}");
    }
}

#[test]
fn the_number_of_further_blocks_is_bounded_and_needs_a_whole_first_block() {
    assert_eq!([0, 1, 3, 200].map(|count| further_blocks(&first(count))), [Ok(0), Ok(1), Ok(3), Ok(3)]);
    assert_eq!(further_blocks(&[0; BLOCK_BYTES]), Err(BlockFault::Header));
    assert_eq!(further_blocks(&[255; BLOCK_BYTES]), Err(BlockFault::Checksum));
}
