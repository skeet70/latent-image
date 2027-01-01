//! How the frame at `0xfff40000` is read. The fields' meanings are not known where a name does not say one.
use crate::device::{field, halves, Device, Field, Refused, Register};

const fn at(offset: u32) -> Register { Register(0xfff4_0000 + offset) }

/// What a request is for, in stock's bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Features(u32);
impl Features {
    const SECOND_PATH: u32 = 0x40;
    const PLANES_ONLY: u32 = 0x80;
    const fn second_path(self) -> bool { self.0 & Self::SECOND_PATH != 0 }
    const fn planes_only(self) -> bool { self.0 == Self::PLANES_ONLY }
}

#[repr(C)]
pub struct Mode { swaps: [u32; 2], orientation: u32 }
pub fn set_mode(device: &mut impl Device, features: Features, mode: &Mode) {
    const MODE: Register = at(0x08);
    let orientation = if features.planes_only() { field(2, 12) } else { field(7, 0) };
    let word = orientation.put(device.read(MODE), mode.orientation);
    let word = field(1, 16).put(word, mode.swaps[0]);
    device.write(MODE, field(1, 8).put(word, mode.swaps[1]));
}

#[repr(C)]
pub struct Offsets([u32; 5]);
pub fn set_offsets(device: &mut impl Device, offsets: &Offsets) {
    let [a, b, c, d, e] = offsets.0;
    device.write(at(0x0c), field(1, 0).cut(a) | field(2, 4).cut(b) | field(4, 16).cut(c) | field(2, 28).cut(d) | field(1, 31).cut(e));
}

#[repr(C)]
pub struct Bounds { step: [u32; 2], start: [u32; 2], last: [u32; 2] }
/// The largest step.
const STEP: u32 = 512;
pub fn set_bounds(device: &mut impl Device, features: Features, bounds: &Bounds) -> Result<(), Refused> {
    let step = halves(bounds.step, 10)?;
    if bounds.step.iter().any(|step| *step > STEP) { return Err(Refused); }
    let last = if features.planes_only() { (0x28, 0x68) } else { (0x24, 0x64) };
    let ending = halves(bounds.last, 13)?;
    device.write(at(if features.second_path() { 0xb8 } else { 0x10 }), step);
    device.write(at(last.0), field(14, 16).cut(bounds.start[0]) | field(14, 0).cut(bounds.start[1]));
    device.write(at(last.1), ending);
    Ok(())
}

/// Where a plane lies and how many bytes its lines are apart.
#[repr(C)]
pub struct Plane { address: u32, stride: u32 }
const STRIDE_BITS: u32 = 16;
/// Where a plane's stride lies in its register. Another plane may have the other half.
#[derive(Clone, Copy)]
#[repr(u32)]
enum Stride { Alone, Lower, Upper }
/// Of each plane: its address, its stride's register, and the place there.
static PLANES: [(Register, Register, Stride); 6] = [
    (at(0x50), at(0x44), Stride::Lower), (at(0x54), at(0x44), Stride::Upper), (at(0xb4), at(0xb0), Stride::Alone),
    (at(0x58), at(0x48), Stride::Lower), (at(0x5c), at(0x48), Stride::Upper), (at(0x60), at(0x4c), Stride::Alone),
];
/// Leaves the planes that are not given as they are.
pub fn set_planes(device: &mut impl Device, planes: &[Option<&Plane>; 6]) -> Result<(), Refused> {
    for plane in planes.iter().flatten() { field(STRIDE_BITS, 0).checked(plane.stride)?; }
    for (plane, (address, strides, place)) in planes.iter().zip(&PLANES) {
        let Some(plane) = plane else { continue };
        let stride = match place {
            Stride::Alone => plane.stride,
            Stride::Lower => field(STRIDE_BITS, 0).put(device.read(*strides), plane.stride),
            Stride::Upper => field(STRIDE_BITS, 16).put(device.read(*strides), plane.stride),
        };
        device.write(*address, plane.address);
        device.write(*strides, stride);
    }
    Ok(())
}

/// One colour's scale and its two ranges.
#[repr(C)]
pub struct Colour { scale: [u32; 3], ranges: [[u32; 2]; 2] }
impl Colour {
    fn words(&self) -> Result<[u32; 3], Refused> {
        let [upper, middle, lower] = self.scale;
        Ok([field(7, 24).checked(upper)? | field(8, 16).checked(middle)? | field(10, 0).checked(lower)?, halves(self.ranges[0], 13)?, halves(self.ranges[1], 13)?])
    }
}
/// Leaves the colours that are not given as they are.
#[inline(always)]
pub fn set_colours(device: &mut impl Device, colours: [Option<&Colour>; 3]) -> Result<(), Refused> {
    for colour in colours.into_iter().flatten() { colour.words()?; }
    for (number, colour) in (0..).zip(colours) {
        if let Some(colour) = colour {
            let [scale, first, second] = colour.words()?;
            device.write(at(0x18).next(number), scale);
            device.write(at(0x2c).next(number), first);
            device.write(at(0x38).next(number), second);
        }
    }
    Ok(())
}

pub fn set_extra(device: &mut impl Device, word: u32) { device.write(at(0x70), word); }

#[repr(C)]
pub struct Input { kind: u32, switches: [u32; 2], used: u32 }
#[repr(C)]
pub struct Output { kind: u32, weight: u32, switches: [u32; 2], used: u32, last: u32 }
impl Input {
    fn put(&self, word: u32) -> u32 {
        let word = field(1, 12).put(field(3, 0).put(word, self.kind), self.switches[0]);
        field(1, 14).put(field(1, 13).put(word, self.switches[1]), self.used)
    }
}
impl Output {
    const WEIGHT: Field = field(8, 20);
    #[inline(always)]
    fn fits(output: Option<&Self>) -> bool { output.is_none_or(|output| output.used != 1 || Self::WEIGHT.checked(output.weight).is_ok()) }
    fn put(&self, word: u32) -> u32 {
        let word = Self::WEIGHT.put(field(3, 16).put(word, self.kind), self.weight);
        let word = field(1, 29).put(field(1, 28).put(word, self.switches[0]), self.switches[1]);
        field(1, 31).put(field(1, 30).put(word, self.used), self.last)
    }
}
/// `first` goes with the first input or output only.
#[inline(always)]
pub fn set_tables(device: &mut impl Device, [a, b]: [Option<&Input>; 2], [c, d, e]: [Option<&Output>; 3], first: bool) -> Result<(), Refused> {
    if !Output::fits(c) || !Output::fits(d) || !Output::fits(e) { return Err(Refused); }
    set_table(device, at(0x88), a, c, Some(first));
    set_table(device, at(0x8c), b, d, None);
    set_table(device, at(0x90), None, e, None);
    Ok(())
}
#[inline(never)]
fn set_table(device: &mut impl Device, register: Register, input: Option<&Input>, output: Option<&Output>, first: Option<bool>) {
    let (input, output) = (input.filter(|input| input.used == 1), output.filter(|output| output.used == 1));
    if input.is_none() && output.is_none() { return; }
    let word = device.read(register);
    let word = input.map_or(word, |input| input.put(word));
    let word = output.map_or(word, |output| output.put(word));
    device.write(register, first.map_or(word, |first| field(1, 15).put(word, first.into())));
}

/// Three values of a colour each, the first colour's in another order than the others'.
#[inline(always)]
pub fn set_padding(device: &mut impl Device, [first, second, third]: [Option<&[u32; 3]>; 3]) -> Result<(), Refused> {
    let turned = first.map(|[upper, lower, middle]| padding(*lower, *middle, *upper)).transpose()?;
    let [second, third] = [second, third].map(|values| values.map(|[lower, middle, upper]| padding(*lower, *middle, *upper)));
    for (number, word) in (0..).zip([turned, second.transpose()?, third.transpose()?]) {
        if let Some(word) = word { device.write(at(0xa0).next(number), word); }
    }
    Ok(())
}
#[inline(never)]
fn padding(lower: u32, middle: u32, upper: u32) -> Result<u32, Refused> {
    const MARK: u32 = 0xfb00_0000;
    Ok(MARK | field(7, 16).checked(upper)? | field(7, 8).checked(middle)? | field(7, 0).checked(lower)?)
}
