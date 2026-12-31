//! Which filters work, at `0xfff30000`, and the settings at `0xfff38000`.
use crate::device::{field, halves, Device, Field, Refused, Register};

const RUNTIME: Register = Register(0xfff3_8000);

/// Fields of a register that also holds other filters' switches.
pub struct Switches<const N: usize> { register: Register, fields: [Field; N] }
const fn filter<const N: usize>(fields: [Field; N]) -> Switches<N> { Switches { register: Register(0xfff3_0000), fields } }
const fn runtime(from: u32) -> Switches<1> { Switches { register: RUNTIME, fields: [field(1, from)] } }
pub const PRIMARY: Switches<3> = filter([field(2, 0), field(2, 2), field(2, 4)]);
pub const SECOND: Switches<1> = filter([field(2, 8)]);
pub const THIRD: Switches<1> = filter([field(1, 10)]);
pub const FOURTH: Switches<1> = filter([field(2, 12)]);
pub const FIFTH: Switches<1> = filter([field(2, 14)]);
/// Whether it works, and its length.
pub const LOOKUP: Switches<2> = filter([field(1, 16), field(1, 17)]);
/// Whether it works, and its length.
pub const LARGE: Switches<2> = filter([field(1, 20), field(1, 21)]);
pub const ROUTING: Switches<1> = filter([field(1, 24)]);
pub const RUNTIME_FIRST: Switches<1> = runtime(0);
pub const RUNTIME_SECOND: Switches<1> = runtime(4);
pub const RUNTIME_THIRD: Switches<1> = runtime(8);

#[inline(always)]
pub fn switch<const N: usize>(device: &mut impl Device, switches: Switches<N>, values: [u32; N]) {
    let mut word = device.read(switches.register);
    let mut at = 0;
    while at < N {
        word = switches.fields[at].put(word, values[at]);
        at += 1;
    }
    device.write(switches.register, word);
}

#[repr(C)]
pub struct First([[u32; 2]; 4]);
pub fn set_first(device: &mut impl Device, first: &First) -> Result<(), Refused> {
    for pair in &first.0 { halves(*pair, 13)?; }
    for (number, pair) in (1..).zip(&first.0) { device.write(RUNTIME.next(number), halves(*pair, 13)?); }
    Ok(())
}

#[repr(C)]
pub struct Second { range: [u32; 2], shifts: [u32; 2], limit: u32, curve: [[u32; 2]; 14] }
pub fn set_second(device: &mut impl Device, second: &Second) -> Result<(), Refused> {
    let range = halves(second.range, 13)?;
    let limit = field(6, 24).checked(second.shifts[0])? | field(6, 16).checked(second.shifts[1])? | field(13, 0).checked(second.limit)?;
    for point in &second.curve { halves(*point, 14)?; }
    device.write(RUNTIME.next(5), range);
    device.write(RUNTIME.next(6), limit);
    for (number, point) in (7..).zip(&second.curve) { device.write(RUNTIME.next(number), halves(*point, 14)?); }
    Ok(())
}

#[repr(C)]
pub struct Third { range: [u32; 2], slope: u32, limit: u32 }
pub fn set_third(device: &mut impl Device, third: &Third) -> Result<(), Refused> {
    let range = halves(third.range, 15)?;
    let limit = field(15, 16).checked(third.slope)? | field(12, 0).checked(third.limit)?;
    device.write(RUNTIME.next(21), range);
    device.write(RUNTIME.next(22), limit);
    Ok(())
}

/// Writes 2 and 14, each less its value.
pub fn commit(device: &mut impl Device, less: [u32; 2]) {
    device.write(RUNTIME.next(23), field(4, 16).cut(2u32.wrapping_sub(less[0])) | field(6, 0).cut(14u32.wrapping_sub(less[1])));
}
