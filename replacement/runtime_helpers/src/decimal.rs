const TOO_NARROW: i32 = -1;

/// Writes `value` in decimal and returns its digit count, 0 for `value` 0.
///
/// `mode` 0 and 1 pad on the left with `0` to `width`, 2 and 3 with spaces, and any other mode does not pad. An even
/// `mode` adds a NUL. More digits than `width` write nothing and return -1.
///
/// # Safety
/// `buffer` must hold the greater of `width` and the digit count, and one more byte for an even `mode`.
#[no_mangle]
#[link_section = ".text.format_decimal"]
pub unsafe extern "C" fn xm1_rt_format_decimal(buffer: *mut u8, value: u32, width: u32, mode: u32) -> i32 {
    let mut digits = 0;
    let mut rest = value;
    while rest != 0 {
        rest /= 10;
        digits += 1;
    }
    if width < digits {
        return TOO_NARROW;
    }
    let end = if mode < 4 { width } else { digits };
    if mode & 1 == 0 {
        unsafe { buffer.add(end as usize).write(0) };
    }
    let mut at = end;
    rest = value;
    while rest != 0 {
        at -= 1;
        unsafe { buffer.add(at as usize).write(b'0' + (rest % 10) as u8) };
        rest /= 10;
    }
    let pad = if mode < 2 { PAD_ZERO } else { b' ' };
    while at != 0 {
        at -= 1;
        unsafe { buffer.add(at as usize).write(pad) };
    }
    digits as i32
}

#[cfg(not(feature = "mutants"))]
const PAD_ZERO: u8 = b'0';
#[cfg(feature = "mutants")]
const PAD_ZERO: u8 = b' ';
