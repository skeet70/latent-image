use std::{vec, vec::Vec};
use super::*;

const TEMPLATE_CACHE_BYTES: u32 = 0x42000;
const UNTOUCHED: u8 = 0xaa;

fn template_byte(block: u32, within: u32) -> u8 { (block * 13 + within % 251) as u8 }

fn read_template(cache: &mut [u8], denied: Option<u32>) -> (i32, Vec<u32>) {
    let slice = Slice::admit(Medium::Template, FlashOffset(0x3000), ByteCount::new(0x3f000), ByteCount::new(cache.len())).unwrap();
    let mut blocks = Vec::new();
    let status = slice.transfer(|window| {
        let (first, within, offset, bytes) = match window {
            Window::Partial { first, within, offset, bytes } => (first, within, offset, bytes),
            Window::Whole { first, blocks, offset } => (first, 0, offset, blocks * BLOCK_BYTES),
        };
        blocks.push(first);
        if denied == Some(first) { return -19; }
        for i in 0..bytes {
            let source = within + i;
            cache[(offset + i) as usize] = template_byte(first + source / BLOCK_BYTES, source % BLOCK_BYTES);
        }
        0
    });
    (status, blocks)
}

#[test]
fn crossing_template_matches_the_media_slice_and_leaves_halos_intact() {
    let mut cache = vec![UNTOUCHED; TEMPLATE_CACHE_BYTES as usize + 1];
    assert_eq!(read_template(&mut cache, None), (0, vec![7,8,9]));
    assert!(cache[..0x3000].iter().all(|&b| b == UNTOUCHED));
    assert_eq!(cache[0x42000], UNTOUCHED);
    let expected: Vec<_> = (7..10).flat_map(|block| (0..BLOCK_BYTES).map(move |within| template_byte(block, within))).collect();
    assert_eq!(&cache[0x3000..0x42000], &expected[0x3000..0x42000]);
}

#[test]
fn refusal_leaves_only_the_prefix_this_call_returned() {
    let mut cache = vec![UNTOUCHED; TEMPLATE_CACHE_BYTES as usize];
    assert_eq!(read_template(&mut cache, Some(8)), (-19, vec![7,8]));
    assert_eq!(cache[0x1ffff], template_byte(7, 0x1ffff));
    assert!(cache[0x20000..].iter().all(|&b| b == UNTOUCHED));
}

#[test]
fn profile_still_reads_an_unaligned_empty_range_and_stops_at_an_exact_boundary() {
    let run = |offset, count| {
        let plan = Slice::admit(Medium::Profile, FlashOffset(offset), ByteCount::new(count), ByteCount::new(0x420000)).unwrap();
        let mut reads = Vec::new();
        assert_eq!(plan.transfer(|read| { reads.push(read); 0 }), 0);
        reads
    };
    assert!(run(0x60000, 0).is_empty());
    assert!(matches!(run(0x76800, 0).as_slice(), [Window::Partial { first: 0x2c, within: 0x16800, bytes: 0, .. }]));
    assert!(matches!(run(0x7fffe, 2).as_slice(), [Window::Partial { first: 0x2c, bytes: 2, .. }]));
    assert!(matches!(run(0x7fffe, 3).as_slice(), [Window::Partial { first: 0x2c, bytes: 2, .. }, Window::Partial { first: 0x2d, bytes: 1, .. }]));
}

#[test]
fn overflowing_odd_or_out_of_extent_request_never_gets_a_transfer() {
    let cache = ByteCount::new(0x420000);
    for (medium, offset, bytes) in [
        (Medium::Profile, u32::MAX - 1, 5), (Medium::Template, 1, 1),
        (Medium::Profile, 0x41fffe, 3), (Medium::Template, 0x5fffe, 3),
    ] {
        assert!(Slice::admit(medium, FlashOffset(offset), ByteCount::new(bytes), cache).is_none());
    }
}
