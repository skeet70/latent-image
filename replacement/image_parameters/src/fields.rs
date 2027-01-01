//! How a configuration of live view fills the registers: which byte or halfword goes to which bits.

use core::ops::Range;
use image_blocks::with;

/// Registers 0 to 95 as the block holds them, in the order of `Group`.
pub const WORDS: usize = 96;
/// The part of a configuration that goes to registers.
pub const CONFIGURATION_BYTES: usize = 359;

pub type Snapshot = [u32; WORDS];
pub type Configuration = [u8; CONFIGURATION_BYTES];

#[derive(Clone, Copy)]
enum Source { Byte, SignedByte, Half, SignedHalf }
/// Fields of one kind: `count` of them, `source_step` bytes apart in the configuration and `bit_step` bits apart in the registers.
#[derive(Clone, Copy)]
struct Fields { source: u16, bit: u16, most: u16, kind: Source, width: u8, count: u8, source_step: u8, bit_step: u8 }

const fn full(width: u8) -> u16 { (0xffff_u32 >> (16 - width)) as u16 }
const fn fields(kind: Source, source: u16, source_step: u8, count: u8, bit: u16, bit_step: u8, width: u8) -> Fields {
    Fields { source, bit, most: full(width), kind, width, count, source_step, bit_step }
}
const fn bytes(source: u16, count: u8, bit: u16, bit_step: u8, width: u8) -> Fields { fields(Source::Byte, source, 1, count, bit, bit_step, width) }
const fn halves(source: u16, count: u8, bit: u16, width: u8) -> Fields { fields(Source::Half, source, 2, count, bit, 16, width) }
const fn signed(source: u16, count: u8, bit: u16, width: u8) -> Fields { fields(Source::SignedHalf, source, 2, count, bit, 16, width) }
const fn signed_byte(source: u16, bit: u16, width: u8) -> Fields { fields(Source::SignedByte, source, 1, 1, bit, 0, width) }
/// Pairs of two fields lie 4 bytes and 32 bits apart.
const fn in_pairs(kind: Source, source: u16, count: u8, bit: u16, width: u8) -> Fields { fields(kind, source, 4, count, bit, 32, width) }
impl Fields {
    const fn at_most(self, most: u16) -> Self { Self { most, ..self } }
}

/// One of the fifteen parts of the registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Group(u8);
impl Group {
    pub const COUNT: usize = 15;
    pub const fn new(number: usize) -> Option<Self> { if number < Self::COUNT { Some(Self(number as u8)) } else { None } }
    pub fn all() -> impl Iterator<Item = Self> { (0..Self::COUNT as u8).map(Self) }
    pub const fn number(self) -> usize { self.0 as usize }
    /// Each group with its registers' offset in the block and the words that go there.
    pub fn places() -> impl Iterator<Item = (Self, (u32, Range<usize>))> {
        let mut first = 0;
        Self::all().zip(&PLACES).map(move |(group, (offset, words))| {
            let start = first;
            first += *words as usize;
            (group, ((*offset).into(), start..first))
        })
    }
    /// Puts the group's fields into the registers' words. A value past what a field takes goes to the field's end; the bits
    /// between the fields stay.
    #[inline(never)]
    pub fn pack(self, configuration: &Configuration, registers: &mut Snapshot) {
        for fields in FIELDS.get(self.number()).copied().unwrap_or_default() {
            for index in 0..u16::from(fields.count) {
                let byte = |more: u16| configuration.get((fields.source + index * u16::from(fields.source_step) + more) as usize).copied().unwrap_or_default();
                let half = || u16::from_le_bytes([byte(0), byte(1)]);
                let clip = |value: i32| value.max(-1 - i32::from(fields.most >> 1)).min((fields.most >> 1).into()) as u32 & u32::from(fields.most);
                let value = match fields.kind {
                    Source::Byte => u16::from(byte(0)).min(fields.most).into(),
                    Source::Half => half().min(fields.most).into(),
                    Source::SignedByte => clip((byte(0) as i8).into()),
                    Source::SignedHalf => clip((half() as i16).into()),
                };
                let bit = fields.bit + index * u16::from(fields.bit_step);
                if let Some(register) = registers.get_mut(bit as usize / 32) { *register = with(*register, bit as u32 % 32, fields.width.into(), value); }
            }
        }
    }
}

/// Offset in the block and number of words of each group.
const PLACES: [(u16, u8); Group::COUNT] = [
    (0x000, 3), (0x100, 12), (0x200, 2), (0x208, 3), (0x300, 12), (0x400, 6), (0x500, 17), (0x600, 1), (0x604, 2), (0x60c, 6),
    (0x624, 7), (0x640, 6), (0x700, 1), (0x800, 15), (0x900, 3),
];

const FIELDS: [&[Fields]; Group::COUNT] = [
    &[
        bytes(0, 1, 0, 0, 6).at_most(45), bytes(1, 5, 8, 4, 1), bytes(6, 5, 36, 4, 1), bytes(11, 1, 54, 0, 1), bytes(12, 2, 56, 4, 1),
        bytes(14, 1, 62, 0, 2), bytes(15, 1, 64, 0, 1), bytes(16, 1, 68, 0, 2), bytes(17, 1, 72, 0, 1), bytes(18, 1, 76, 0, 2).at_most(2),
    ],
    &[
        bytes(19, 2, 96, 16, 1), bytes(21, 1, 128, 0, 7).at_most(81), bytes(22, 1, 144, 0, 8), halves(24, 1, 160, 13), halves(26, 2, 176, 16),
        halves(30, 1, 208, 14), halves(32, 3, 224, 9).at_most(256), bytes(38, 1, 272, 0, 8), halves(40, 2, 288, 14),
        in_pairs(Source::SignedHalf, 44, 4, 320, 14), in_pairs(Source::Half, 46, 4, 336, 16), halves(60, 1, 448, 15),
    ],
    &[halves(62, 3, 480, 15)],
    &[bytes(68, 3, 544, 8, 4), bytes(71, 4, 576, 8, 8), bytes(75, 2, 608, 8, 3), bytes(77, 2, 624, 8, 8)],
    &[bytes(79, 3, 640, 8, 6).at_most(32), signed_byte(82, 664, 6), halves(84, 24, 672, 13)],
    &[signed(128, 3, 1024, 13), signed(134, 3, 1088, 13), signed(140, 3, 1152, 13)],
    &[bytes(146, 9, 1216, 4, 3), halves(156, 30, 1280, 14)],
    &[bytes(216, 3, 1760, 8, 4)],
    &[signed(220, 4, 1792, 13)],
    &[bytes(228, 4, 1856, 8, 8), in_pairs(Source::Byte, 232, 5, 1888, 8), in_pairs(Source::Half, 234, 5, 1904, 10)],
    &[
        signed(252, 2, 2048, 10), halves(256, 1, 2080, 11), signed(258, 2, 2112, 13), signed(262, 2, 2144, 10), halves(266, 1, 2176, 11),
        signed(268, 2, 2208, 13), bytes(272, 2, 2240, 16, 5),
    ],
    &[bytes(274, 4, 2272, 8, 8), in_pairs(Source::SignedHalf, 278, 5, 2304, 11), in_pairs(Source::Half, 280, 5, 2320, 10)],
    &[bytes(298, 4, 2464, 8, 6)],
    &[
        signed(302, 12, 2496, 10), bytes(326, 3, 2688, 8, 8), bytes(329, 4, 2720, 8, 6), bytes(333, 2, 2752, 8, 8), bytes(335, 4, 2784, 8, 8),
        bytes(339, 2, 2816, 8, 8), bytes(341, 1, 2848, 0, 8), bytes(342, 6, 2880, 8, 5), bytes(348, 1, 2944, 0, 8), bytes(349, 1, 2960, 0, 6),
    ],
    &[
        bytes(350, 2, 2976, 8, 8).at_most(128), bytes(352, 1, 2992, 0, 8), bytes(353, 1, 3008, 0, 8), bytes(354, 2, 3024, 8, 4),
        bytes(356, 3, 3040, 8, 8),
    ],
];

// Every field lies inside the configuration and the registers, in one word.
const _: () = {
    let mut group = 0;
    while group < Group::COUNT {
        let mut run = 0;
        while run < FIELDS[group].len() {
            let fields = FIELDS[group][run];
            let mut index = 0;
            while index < fields.count {
                let bit = fields.bit + index as u16 * fields.bit_step as u16;
                let end = fields.source + index as u16 * fields.source_step as u16 + matches!(fields.kind, Source::Half | Source::SignedHalf) as u16;
                assert!(bit % 32 + fields.width as u16 <= 32 && (bit as usize) < 32 * WORDS && (end as usize) < CONFIGURATION_BYTES);
                index += 1;
            }
            run += 1;
        }
        group += 1;
    }
};
