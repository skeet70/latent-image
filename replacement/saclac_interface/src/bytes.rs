#![forbid(unsafe_code)]

//! Fixed-width fields of byte blocks.

/// Stores `value` at `at`. A short field takes no call of `memcpy`, as `copy_from_slice` does at `opt-level=z`.
#[inline(always)]
pub fn put<const N: usize>(bytes: &mut [u8], at: usize, value: [u8; N]) {
    let Some(field) = bytes[at..at + N].first_chunk_mut() else { unreachable!() };
    *field = value;
}
