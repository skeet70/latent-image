//! The lamp word channel. A frame is `SYNC_LIT` lit and `SYNC_DARK` dark half-bits, then each word's 32 bits from
//! bit 31 down and its parity bit (the XOR of the 32), each bit Manchester-coded: 1 is lit then dark, 0 dark then
//! lit. Data runs last one or two half-bits, so a run of three or more is the sync. A frame cut short still yields
//! every word whose 33 bits arrived.

pub const SYNC_LIT: u32 = 3;
pub const SYNC_DARK: u32 = 3;
pub const SYNC: u32 = SYNC_LIT + SYNC_DARK;
pub const WORD_BITS: u32 = 33;
/// Half-bits per word.
pub const WORD_SLOTS: u32 = 2 * WORD_BITS;

/// Half-bits in a frame of `words` words.
pub const fn slots(words: u32) -> u32 {
    SYNC + WORD_SLOTS * words
}

/// The word and the bit within it (0 = bit 31, 32 = parity) that half-bit `slot` belongs to, and whether it is the
/// second half; `None` within the sync. Exact for slots below `POSITION_LIMIT`.
#[inline(always)]
pub fn position(slot: u32) -> Option<(u32, u32, bool)> {
    let data = slot.checked_sub(SYNC)?;
    let bit = data >> 1;
    let word = bit * 1986 >> 16;
    Some((word, bit - word * WORD_BITS, data & 1 == 1))
}

/// `bit * 1986 >> 16` equals `bit / 33` for every bit below 32,768.
pub const POSITION_LIMIT: u32 = SYNC + 2 * 32_768;

/// Whether the lamp is lit at half-bit `slot` of a frame whose word at `slot` is `word`.
#[inline(always)]
pub fn lit(word: u32, slot: u32) -> bool {
    let Some((_, bit, second)) = position(slot) else { return slot < SYNC_LIT };
    let value = if bit < 32 { word >> (31 - bit) & 1 } else { word.count_ones() & 1 };
    (value == 1) != second
}

/// W0: one known word sent once at each half-bit length in ticks, fastest first.
pub const CALIBRATION_WORD: u32 = 0xa55a_c33c;
pub const CALIBRATION_HALF_BITS: [u32; 4] = [5, 6, 8, 10];
