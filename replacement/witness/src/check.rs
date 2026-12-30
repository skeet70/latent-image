//! The runtime-helper check: once per boot each core calls the owned helpers with the rows below and records what differed
//! (`target`'s `check_stubs.rs` runs them). This file holds the rows and the leaf's side, which turns a failure, a check
//! that did not end or a failed Thumb probe into a lamp frame.
//!
//! The expected values are stock's. `Replacement.Witness.HelperCheck` names the helpers by number.

use crate::bus::{Bus, TICK_CELL};
use crate::form::Form;
use crate::page::{check, code};

/// The scratch block each row starts from, rebuilt on the stack.
pub const SCRATCH_BYTES: usize = 128;

#[repr(C, align(4))]
pub struct Scratch(pub [u8; SCRATCH_BYTES]);

const fn put(mut block: [u8; SCRATCH_BYTES], at: usize, bytes: &[u8]) -> [u8; SCRATCH_BYTES] {
    let mut index = 0;
    while index < bytes.len() {
        block[at + index] = bytes[index];
        index += 1;
    }
    block
}

/// `0xa5` where the strings below leave it: from 0 the destination, then five byte strings and three halfword strings.
pub const TEMPLATE: Scratch = {
    let block = put([0xa5; SCRATCH_BYTES], 0x30, b"\x00\x61\x00\x00");
    let block = put(block, 0x40, b"aBz7\xe5\x00\x00\x00");
    let block = put(block, 0x48, b"abz7\xe5\x00\x00\x00");
    let block = put(block, 0x50, b"abzq\x00\x00\x00\x00");
    let block = put(block, 0x58, b"z7\x00\x00\x00\x00\x00\x00");
    let block = put(block, 0x60, b"ab\x00");
    let block = put(block, 0x70, b"\x00\x61\x00\x42\x00\x00\x00\x00");
    Scratch(put(block, 0x78, b"\x00\x61\x00\x43\x00\x00\x00\x00"))
};

#[derive(Clone, Copy)]
pub enum Word {
    /// A value.
    V(u32),
    /// An offset into the scratch block.
    S(u32),
    /// The register's value before the call.
    Kept,
    /// Not compared: `replacement/runtime_helpers`' contracts name the difference.
    Any,
}
use Word::{Any, Kept, S, V};

/// What a register no argument sets holds before a call: this plus its number.
pub const PATTERN: u32 = 0xc3a5_0000;

pub const HELPER_MASK: u32 = 0x3f;
const ARGUMENT_OFFSET: u32 = 6;
const RESULT_OFFSET: u32 = 10;
const RESULT_ANY: u32 = 15;
const FLAGS_ANY: u32 = 20;
const FLAGS: u32 = 28;

/// One call. `meta` holds the helper's number in bits 0..6, then a bit per argument and per result that is a scratch
/// offset, a bit per result not compared, one for flags not compared, and NZCV in bits 28..32.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Row {
    pub entry: u32,
    /// r0 to r3.
    pub arguments: [u32; 4],
    /// r0 to r3, then r12.
    pub results: [u32; 5],
    /// The scratch block's words folded with `x = word ^ rotate_left(x, 5)`.
    pub sum: u32,
    pub meta: u32,
}

const fn row(helper: u32, entry: u32, arguments: &[Word], results: [Word; 5], flags: Option<u32>, sum: u32) -> Row {
    let mut row = Row { entry, arguments: [0; 4], results: [0; 5], sum, meta: helper };
    let mut index = 0;
    while index < 4 {
        row.arguments[index] = match if index < arguments.len() { arguments[index] } else { Kept } {
            V(value) => value,
            S(offset) => {
                row.meta |= 1 << (ARGUMENT_OFFSET + index as u32);
                offset
            }
            Kept | Any => PATTERN + index as u32,
        };
        index += 1;
    }
    index = 0;
    while index < 5 {
        row.results[index] = match results[index] {
            V(value) => value,
            S(offset) => {
                row.meta |= 1 << (RESULT_OFFSET + index as u32);
                offset
            }
            Kept => PATTERN + if index == 4 { 12 } else { index as u32 },
            Any => {
                row.meta |= 1 << (RESULT_ANY + index as u32);
                0
            }
        };
        index += 1;
    }
    row.meta |= match flags {
        Some(flags) => flags << FLAGS,
        None => 1 << FLAGS_ANY,
    };
    row
}

#[rustfmt::skip]
const IMAGE_4: [Row; 39] = [
    // string_copy_end
    row(1, 0x721b04, &[S(0x00), S(0x40)], [S(0x05), S(0x45), S(0x05), V(0), Kept], Some(0b0110), 0x7c037e3e),
    // string_copy_padded
    row(2, 0x721b40, &[S(0x00), S(0x40), V(0xc)], [S(0x00), S(0x45), V(0), V(0), S(0x05)], Some(0b0110), 0x37615c35),
    // string_append
    row(3, 0x721bac, &[S(0x60), S(0x40)], [S(0x67), S(0x45), S(0x67), V(0), Kept], Some(0b0110), 0xdacda599),
    // string_append_bounded
    row(4, 0x721bdc, &[S(0x60), S(0x40), V(3)], [S(0x65), S(0x42), V(0), V(0), S(0x64)], Some(0b0110), 0xf39da859),
    // string_compare
    row(5, 0x721c64, &[S(0x40), S(0x48)], [S(0x41), S(0x4a), V(0x62), V(0x42), S(0x41)], Some(0b0010), 0x08958129),
    // string_equal
    row(6, 0x721cb8, &[S(0x40), S(0x40)], [V(1), S(0x45), S(0x45), V(0), S(0x45)], Some(0b0010), 0x08958129),
    // string_starts_with
    row(7, 0x721cd0, &[S(0x48), S(0x40)], [V(0), S(0x41), V(0x62), V(0x42), Kept], Some(0b1000), 0x08958129),
    // ascii_upper
    row(8, 0x721d58, &[V(0x7a)], [V(0x5a), Kept, Kept, V(0x19), Kept], Some(0b0110), 0x08958129),
    // string_equal_ignoring_case
    row(9, 0x721d78, &[S(0x40), S(0x50)], [V(0), S(0x50), Kept, V(0x10), Kept], Some(0b1000), 0x08958129),
    row(9, 0x721d78, &[S(0x40), S(0x48)], [V(1), S(0x48), Kept, V(0), Kept], Some(0b0110), 0x08958129),
    // ascii_lower
    row(10, 0x721dd4, &[V(0x5a)], [V(0x7a), Kept, Kept, V(0x19), Kept], Some(0b0110), 0x08958129),
    // string_compare_bounded
    row(11, 0x721df4, &[S(0x40), S(0x48), V(5)], [S(0x41), S(0x49), V(0x42), S(0x42), V(0x62)], Some(0b1000), 0x08958129),
    // string_compare_bounded_ignoring_case
    row(12, 0x721e8c, &[S(0x40), S(0x48), V(8)], [V(0), S(0x48), V(0), Kept, V(0x61)], Some(0b0110), 0x08958129),
    // string_length
    row(13, 0x721f30, &[S(0x40)], [V(5), Kept, V(0), S(0x45), Kept], Some(0b0110), 0x08958129),
    // string_find_first
    row(14, 0x721f6c, &[S(0x40), V(0x42)], [S(0x41), V(0x42), Kept, V(0x42), Kept], Some(0b0110), 0x08958129),
    // string_find_last
    row(15, 0x721fc0, &[S(0x40), V(0x7a)], [S(0x42), V(0x7a), S(0x45), V(0), Kept], Some(0b0110), 0x08958129),
    // string_find_string
    row(16, 0x722004, &[S(0x40), S(0x58)], [S(0x42), S(0x5a), V(0x37), Kept, Kept], Some(0b0010), 0x08958129),
    // copy_bytes
    row(17, 0x722054, &[S(0x00), S(0x40), V(0x1f)], [S(0x1e), S(0x5e), V(0x1e), V(0), S(0x1e)], Some(0b0010), 0x01365b99),
    row(17, 0x722054, &[S(0x02), S(0x40), V(7)], [S(0x08), S(0x46), V(6), V(0), S(0x08)], Some(0b0010), 0xb908f10d),
    row(17, 0x722054, &[S(0x01), S(0x40), V(5)], [S(0x06), S(0x45), V(0), V(0xe5), Kept], Some(0b0110), 0x2aeabf19),
    // fill_u16
    row(18, 0x722178, &[S(0x00), V(0xffffff80), V(5)], [S(0x0a), V(0xffffff80), V(0), Kept, Kept], Some(0b0110), 0x1f5822ae),
    // fill_u32
    row(19, 0x7221a0, &[S(0x00), V(0x1020304), V(5)], [S(0x14), V(0x1020304), V(0), Kept, Kept], Some(0b0110), 0xc9239622),
    // fill_bytes
    row(20, 0x7221c8, &[S(0x00), V(0x5a), V(0xc)], [S(0x0c), V(0x5a5a5a5a), V(0), V(0x5a5a5a), Kept], Some(0b0110), 0xf76a7ed6),
    row(20, 0x7221c8, &[S(0x01), V(0x5a), V(5)], [S(0x06), V(0x5a), V(0), Kept, Kept], Some(0b0110), 0xf0aa7eee),
    // format_decimal
    row(21, 0x722218, &[S(0x00), V(0x2a), V(4), V(0)], [V(2), Any, Any, Any, Any], None, 0x8d690d85),
    // compare_bytes
    row(22, 0x72232c, &[S(0x40), S(0x48), V(5)], [S(0x41), S(0x49), V(0x42), S(0x42), V(0x62)], Some(0b0010), 0x08958129),
    row(22, 0x72232c, &[S(0x40), S(0x40), V(8)], [V(0), S(0x48), V(0), S(0x44), S(0x44)], Some(0b0110), 0x08958129),
    // string16_copy_end
    row(23, 0x722954, &[S(0x00), S(0x70)], [S(0x04), S(0x74), S(0x04), V(0), Kept], Some(0b0110), 0x4ee8af25),
    // string16_append
    row(24, 0x722990, &[S(0x30), S(0x70)], [S(0x36), S(0x74), S(0x36), V(0), Kept], Some(0b0110), 0xae8316b7),
    // string16_compare
    row(25, 0x7229c0, &[S(0x70), S(0x78)], [S(0x72), S(0x7c), V(0x4300), V(0x4200), S(0x72)], Some(0b0010), 0x08958129),
    // string16_length
    row(26, 0x722a14, &[S(0x70)], [V(2), Kept, V(0), S(0x74), Kept], Some(0b0110), 0x08958129),
    // string16_copy_padded
    row(27, 0x722a50, &[S(0x00), S(0x70), V(5)], [S(0x00), S(0x74), V(0), V(0), S(0x04)], Some(0b0110), 0x058bc664),
    // idiv
    row(28, 0x89aa90, &[V(0xffffff9c), V(7)], [V(0xfffffff2), Any, Any, Any, V(0xffffff9b)], Some(0b1010), 0x08958129),
    row(28, 0x89aa90, &[V(0xffffff9c), V(0xfffffffc)], [V(0x19), Any, Any, Any, V(0x60)], Some(0b0010), 0x08958129),
    // idivmod
    row(29, 0x89abb8, &[V(0xffffff9c), V(7)], [V(0xfffffff2), V(0xfffffffe), V(7), V(0xffffff9e), V(0xffffff9b)], Some(0b1010), 0x08958129),
    // uldivmod, which ldivmod calls
    row(31, 0x89bed0, &[V(5), V(1), V(0), V(2)], [V(0), V(0), V(5), V(1), Any], None, 0x08958129),
    row(31, 0x89bed0, &[V(0x9abcdef0), V(0x12345678), V(0x12345), V(0)], [V(0x5b00205), V(0x1000), V(0xa497), V(0), Any], None, 0x08958129),
    row(31, 0x89bed0, &[V(0x76543210), V(0xfedcba98), V(0x23456789), V(1)], [V(0xe0000000), V(0), V(0x96543210), V(0), Any], None, 0x08958129),
    // ldivmod
    row(30, 0x89be8c, &[V(0xfff0bdc0), V(0xffffffff), V(7), V(0)], [V(0xfffdd1f7), V(0xffffffff), V(0xffffffff), V(0xffffffff), Any], None, 0x08958129),
];

struct Loader {
    fill: u32,
    copy: u32,
    compare: u32,
    divide: u32,
    divide_remainder: u32,
}

const LOADER_A: Loader = Loader { fill: 0x43550, copy: 0x4357c, compare: 0x435ac, divide: 0x4d978, divide_remainder: 0x4da6c };
const LOADER_B: Loader = Loader { fill: 0xd3550, copy: 0xd357c, compare: 0xd35ac, divide: 0xdd93c, divide_remainder: 0xdda30 };

#[rustfmt::skip]
const fn loader(first: u32, entries: Loader) -> [Row; 8] { [
    row(first, entries.fill, &[S(0x01), V(0xffffff80), V(5)], [S(0x01), V(0xffffff80), V(0), S(0x06), Kept], Some(0b0110), 0x40fca808),
    row(first + 1, entries.copy, &[S(0x00), S(0x40), V(4)], [S(0x00), S(0x44), V(0), S(0x04), V(0x37)], Some(0b0110), 0x2c037e17),
    row(first + 1, entries.copy, &[S(0x01), S(0x40), V(7)], [S(0x01), S(0x47), V(0), S(0x08), V(0)], Some(0b0110), 0x2ac3d659),
    row(first + 2, entries.compare, &[S(0x40), S(0x48), V(5)], [V(0xffffffe0), S(0x49), V(4), V(0x62), V(0x42)], Some(0b1000), 0x08958129),
    row(first + 2, entries.compare, &[S(0x40), S(0x40), V(8)], [V(0), S(0x47), V(0), V(0), V(0)], Some(0b0110), 0x08958129),
    row(first + 3, entries.divide, &[V(0x64), V(7)], [V(0xe), Any, Any, Any, Kept], None, 0x08958129),
    row(first + 3, entries.divide, &[V(5), V(7)], [V(0), Any, Any, Any, Kept], None, 0x08958129),
    row(first + 4, entries.divide_remainder, &[V(0x64), V(7)], [V(0xe), V(2), V(7), V(0x62), Kept], None, 0x08958129),
] }

const fn join<const A: usize, const B: usize, const N: usize>(left: [Row; A], right: [Row; B]) -> [Row; N] {
    assert!(A + B == N);
    let mut all = [left[0]; N];
    let mut index = 0;
    while index < N {
        all[index] = if index < A { left[index] } else { right[index - A] };
        index += 1;
    }
    all
}

pub const CORE0_ROWS: [Row; 47] = join(IMAGE_4, loader(32, LOADER_A));
pub const CORE1_ROWS: [Row; 16] = join(loader(32, LOADER_A), loader(37, LOADER_B));

/// The helpers `rows` cover: numbers 0 to 31 in the first word, 32 up in the second.
pub const fn helpers(rows: &[Row]) -> [u32; 2] {
    let mut masks = [0; 2];
    let mut index = 0;
    while index < rows.len() {
        let helper = rows[index].meta & HELPER_MASK;
        masks[(helper >> 5) as usize] |= 1 << (helper & 31);
        index += 1;
    }
    masks
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alarm {
    /// A helper's result differed on this core.
    Failed(usize),
    /// This core's check started and has not ended.
    Hung(usize),
    ThumbProbe,
}

/// What the lamp reports, `None` while nothing failed. Copies core 1's journal half beside core 0's, so only core 0 writes
/// the word the journal reads. A check that never started is no alarm.
#[inline(never)]
#[cfg_attr(xm1_witness_check, link_section = ".text.check")]
pub fn find<B: Bus>(bus: &mut B, form: &Form) -> Option<Alarm> {
    let blocks = form.check?;
    let word = bus.load32(blocks[0] + check::JOURNAL);
    let both = word & 0xffff | bus.load32(blocks[1] + check::JOURNAL) << 16;
    if both != word {
        bus.store32(blocks[0] + check::JOURNAL, both);
    }
    if both == check::HEALTHY {
        return None;
    }
    for core in 0..2 {
        let half = both >> (16 * core);
        if half & check::DONE != 0 {
            if half >> check::COUNT_SHIFT & check::COUNT_MASK != 0 {
                return Some(Alarm::Failed(core));
            }
        } else if half & check::STARTED != 0 {
            let started = bus.load32(blocks[core] + check::START);
            if bus.load32(TICK_CELL).wrapping_sub(started) > check::DEADLINE {
                return Some(Alarm::Hung(core));
            }
        }
    }
    (both & (check::THUMB_RAN | check::THUMB_PASSED) == check::THUMB_RAN).then_some(Alarm::ThumbProbe)
}

/// Whether the leaf sends the check's frame.
#[inline(always)]
pub fn raised<B: Bus>(bus: &mut B, form: &Form) -> bool {
    form.check.is_some() && find(bus, form).is_some()
}

/// Word `index` of the check's frame: the code word, then the core's state word and the r0 its first failing call
/// returned, or the Thumb probe's two results. 0 once a hung check ended.
#[inline(never)]
#[cfg_attr(xm1_witness_check, link_section = ".text.check")]
pub fn frame_word<B: Bus>(bus: &mut B, form: &Form, index: u32) -> u32 {
    let (Some(alarm), Some(blocks)) = (find(bus, form), form.check) else { return 0 };
    let (core, unit, hung) = match alarm {
        Alarm::Failed(core) => (core, code::HELPER_CHECK, 0),
        Alarm::Hung(core) => (core, code::HELPER_CHECK, check::LINE_HUNG),
        Alarm::ThumbProbe => {
            let results = blocks[0] + check::THUMB;
            let line = bus.load32(results);
            return if index == 0 { code_word(0, code::THUMB_PROBE, line) } else { bus.load32(results + 4 * index) };
        }
    };
    let state = bus.load32(blocks[core] + check::STATE);
    match index {
        0 => code_word(core, unit, hung | state & check::STATE_LINE),
        1 => state,
        _ => bus.load32(blocks[core] + check::OBSERVED),
    }
}

/// Class 0 with the marker, which no exception and no bounded wait sends.
fn code_word(core: usize, unit: u32, line: u32) -> u32 {
    code::MARKER | (core as u32 * code::CORE1) | unit << code::UNIT_SHIFT | line << code::LINE_SHIFT
}
