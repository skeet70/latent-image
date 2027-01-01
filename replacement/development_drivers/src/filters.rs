//! The filters at `0xfff30000`, and the settings at `0xfff38000`.
use crate::device::{field, halves, Device, Field, Refused, Register};

const FILTERS: Register = Register(0xfff3_0000);
const RUNTIME: Register = Register(0xfff3_8000);

/// Fields of a register that also holds other filters' switches.
pub struct Switches<const N: usize> { register: Register, fields: [Field; N] }
const fn filter<const N: usize>(fields: [Field; N]) -> Switches<N> { Switches { register: FILTERS, fields } }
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

#[repr(C)]
pub struct Primary { _unread: [u32; 2], levels: [u32; 3], weights: [u32; 2] }
pub fn set_primary(device: &mut impl Device, primary: &Primary) -> Result<(), Refused> {
    let [first, second, third] = primary.levels;
    let levels = halves([second, first], 14)?;
    let third = field(14, 0).checked(third)?;
    let weights = halves(primary.weights, 8)?;
    device.write(FILTERS.next(1), levels);
    device.write(FILTERS.next(2), third);
    device.write(FILTERS.next(3), weights);
    Ok(())
}

#[repr(C)]
pub struct SecondFilter { _unread: [u32; 2], limit: u32, step: u32 }
pub fn set_second_filter(device: &mut impl Device, second: &SecondFilter) -> Result<(), Refused> {
    let word = field(13, 16).checked(second.limit)? | field(10, 0).checked(second.step)?;
    device.write(FILTERS.next(4), word);
    Ok(())
}

/// Eight bytes, a word each.
#[repr(C)]
pub struct ThirdFilter([[u32; 4]; 2]);
pub fn set_third_filter(device: &mut impl Device, third: &ThirdFilter) -> Result<(), Refused> {
    let word = |[a, b, c, d]: [u32; 4]| Ok(field(8, 24).checked(a)? | field(8, 16).checked(b)? | field(8, 8).checked(c)? | field(8, 0).checked(d)?);
    let [first, second] = [word(third.0[0])?, word(third.0[1])?];
    device.write(FILTERS.next(5), first);
    device.write(FILTERS.next(6), second);
    Ok(())
}

const CURVE_WORDS: usize = 64;
/// Stock looks at so many words of the curve and cuts the others.
const CHECKED: usize = 33;
#[repr(C)]
pub struct FourthFilter { _unread: u32, weights: [u32; 2], kind: u32, slopes: [u32; 3], ranges: [[u32; 2]; 2], curve: [u32; CURVE_WORDS] }
pub fn set_fourth_filter(device: &mut impl Device, fourth: &FourthFilter) -> Result<(), Refused> {
    let [lower, upper] = fourth.weights;
    let [first, second, third] = fourth.slopes;
    let point = field(13, 0);
    for value in &fourth.curve[..CHECKED] { point.checked(*value)?; }
    let words = [
        halves([upper, lower], 8)?, field(2, 0).checked(fourth.kind)?, halves([first, second], 15)?, field(15, 16).checked(third)?,
        halves(fourth.ranges[0], 13)?, halves(fourth.ranges[1], 13)?,
    ];
    for (number, word) in (7..).zip(words) { device.write(FILTERS.next(number), word); }
    for (number, pair) in (13..).zip(fourth.curve.chunks_exact(2)) {
        if let [lower, upper] = pair { device.write(FILTERS.next(number), field(13, 16).cut(*upper) | point.cut(*lower)); }
    }
    Ok(())
}

/// One of the fifth filter's two sides.
#[repr(C)]
struct Side { limit: u16, steps: [u8; 3], last: i8, range: [u16; 2], weights: [u8; 4] }
impl Side {
    fn words(&self) -> Result<[u32; 2], Refused> {
        let [a, b, c] = self.steps;
        // Stock takes any negative value here and cuts it.
        if self.last > 7 { return Err(Refused); }
        let steps = field(3, 12).checked(a.into())? | field(3, 8).checked(b.into())? | field(3, 4).checked(c.into())? | field(3, 0).cut(self.last as u32);
        Ok([field(12, 16).checked(self.limit.into())? | steps, halves(self.range.map(u32::from), 10)?])
    }
    fn weights(&self) -> Result<u32, Refused> {
        let [a, b, c, d] = self.weights;
        Ok(u32::from(a) << 24 | field(4, 16).checked(b.into())? | field(4, 8).checked(c.into())? | field(4, 0).checked(d.into())?)
    }
}
#[repr(C)]
pub struct FifthFilter { _unread: u32, sides: [Side; 2], levels: [[u8; 3]; 2], last: [u8; 4] }
pub fn set_fifth_filter(device: &mut impl Device, fifth: &FifthFilter) -> Result<(), Refused> {
    let ([a, b], [c, d]) = (fifth.sides[0].words()?, fifth.sides[1].words()?);
    let top = field(4, 24);
    let level = |[a, b, c]: [u8; 3]| Ok(top.checked(a.into())? | u32::from(b) << 16 | u32::from(c));
    let [w, x, y, z] = fifth.last;
    let words = [
        a, b, c, d, fifth.sides[0].weights()?, fifth.sides[1].weights()?, level(fifth.levels[0])?, level(fifth.levels[1])?,
        top.checked(w.into())? | u32::from(x) << 16 | u32::from(y) << 8 | u32::from(z),
    ];
    for (number, word) in (45..).zip(words) { device.write(FILTERS.next(number), word); }
    Ok(())
}

/// The lookup filter's three tables of four bytes.
const LOOKUPS: usize = 256;
#[repr(C)]
pub struct LookupFilter { _unread: [u32; 2], range: [u32; 2], shifts: [u32; 2], steps: [u32; 2], limit: u32, uppers: [[u32; 4]; 2], lowers: [[u32; 4]; 2], tables: [[[u8; 4]; LOOKUPS]; 3] }
pub fn set_lookup(device: &mut impl Device, lookup: &LookupFilter) -> Result<(), Refused> {
    let places = |uppers: &[u32; 4], lowers: &[u32; 4]| {
        uppers.iter().zip(lowers).try_fold(0, |word, (upper, lower)| Ok(word << 8 | field(2, 6).checked(*upper)? | field(6, 0).checked(*lower)?))
    };
    let words = [
        halves(lookup.range, 13)?, halves(lookup.shifts, 6)?, halves(lookup.steps, 11)?, field(14, 0).checked(lookup.limit)?,
        places(&lookup.uppers[0], &lookup.lowers[0])?, places(&lookup.uppers[1], &lookup.lowers[1])?,
    ];
    for (number, word) in (54..).zip(words) { device.write(FILTERS.next(number), word); }
    let [first, second, third] = &lookup.tables;
    for (number, entry) in (64..).step_by(4).zip(first.iter().zip(second).zip(third)) {
        let ((first, second), third) = entry;
        for (word, bytes) in (number..).zip([first, second, third]) { device.write(FILTERS.next(word), u32::from_be_bytes(*bytes)); }
    }
    Ok(())
}

const ENTRIES: usize = 256;
type Table = [u16; ENTRIES];
/// Three tables that go into one word of the block each.
type Three = [Table; 3];
#[repr(C)]
pub struct LargeFilter { _unread: [u32; 2], range: [u32; 2], steps: [u32; 2], shifts: [u32; 2], tables: [Three; 6], planes: [[u16; 8 * ENTRIES]; 3] }
pub fn set_large(device: &mut impl Device, large: &LargeFilter) -> Result<(), Refused> {
    let entry = field(10, 0);
    let words = [halves(large.range, 13)?, halves(large.steps, 11)?, field(6, 24).checked(large.shifts[0])? | field(6, 16).checked(large.shifts[1])?];
    let all = large.tables.iter().flatten().flatten().chain(large.planes.iter().flatten()).fold(0, |all, value| all | *value);
    entry.checked(all.into())?;
    let packed = |lower: u16, middle: u16, upper: u16| u32::from(upper) << 20 | u32::from(middle) << 10 | u32::from(lower);
    for (number, word) in (60..).zip(words) { device.write(FILTERS.next(number), word); }
    for number in 0..ENTRIES {
        for (first, [a, b, c]) in (0x500..).step_by(ENTRIES).zip(&large.tables) {
            if let (Some(a), Some(b), Some(c)) = (a.get(number), b.get(number), c.get(number)) { device.write(FILTERS.next(first + number as u32), packed(*a, *b, *c)); }
        }
    }
    let [upper, middle, lower] = &large.planes;
    for (number, ((lower, middle), upper)) in (0xb00..).zip(lower.iter().zip(middle).zip(upper)) { device.write(FILTERS.next(number), packed(*lower, *middle, *upper)); }
    Ok(())
}

/// The two blocks that take the picture's centre.
pub const CENTRE: Register = Register(0xfff4_1004);
pub const SECOND_CENTRE: Register = Register(0xfff4_4730);
/// Values above the largest are moved to it. Stock leaves the bits between the fields as its stack has them.
pub fn set_centre(device: &mut impl Device, register: Register, vertical: u16, horizontal: u16) {
    const LAST: u16 = 0x1fff;
    device.write(register, u32::from(horizontal.min(LAST)) << 16 | u32::from(vertical.min(LAST)));
}
