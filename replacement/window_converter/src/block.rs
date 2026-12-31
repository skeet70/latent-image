/// A register of the block. Stock only ever writes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Register(u32);
impl Register {
    const CONTROL: Self = Self(0x00);
    const USERS: Self = Self(0x04);
    /// The first picture's seven levels, then the second one's.
    const PICTURES: Self = Self(0x10);
    const RESULTS: Self = Self(0x48);
    const SIZE: Self = Self(0x50);
    const WINDOWS: Self = Self(0x60);
    const TRANSFORM: Self = Self(0x70);
    const SUMS: Self = Self(0x84);
    const COMPARISON: Self = Self(0x88);
    const WINDOW_COUNT: Self = Self(0x9c);
    const CHANNELS: Self = Self(0x1f8);
    const TABLE: Self = Self(0x800);
    pub const fn offset(self) -> u32 { self.0 }
    const fn next(self, words: usize) -> Self { Self(self.0 + 4 * words as u32) }
}

pub trait Device {
    fn write(&mut self, register: Register, value: u32);
}
fn write_all(device: &mut impl Device, first: Register, values: &[u32]) {
    for (word, value) in values.iter().enumerate() { device.write(first.next(word), *value); }
}

/// What the block cannot take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused;

/// An address or a length: not negative and a multiple of 8.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Aligned(u32);
impl Aligned {
    const fn checked(self) -> Result<u32, Refused> { if self.0 & 0x8000_0007 == 0 { Ok(self.0) } else { Err(Refused) } }
}

/// The lowest bits of a value, moved to their place.
const fn field(value: u32, bits: u32, place: u32) -> u32 { (value & ((1 << bits) - 1)) << place }
const fn less_one(value: u32, bits: u32, place: u32) -> u32 { field(value.wrapping_sub(1), bits, place) }

const LEVELS: usize = 7;
const TABLE_WORDS: usize = 16;

#[derive(Clone, Copy, Debug)]
#[repr(C)]
struct Size { half_line: u32, lines: u32 }
impl Size {
    const fn word(&self) -> u32 { less_one(self.half_line, 13, 16) | less_one(self.lines, 13, 0) }
}

/// How a picture's values are changed on their way in.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
struct Transform { mode: u32, flags: [u8; 4], limits: [u32; 2], offset: u32, shifts: [u32; 3] }
impl Transform {
    fn words(&self) -> [u32; 3] {
        let flag = |at: usize, place| u32::from(self.flags[at] != 0) << place;
        [
            field(self.mode, 4, 16) | flag(0, 12) | flag(1, 8) | flag(2, 4) | flag(3, 0),
            field(self.limits[0], 12, 16) | field(self.limits[1], 12, 0),
            field(self.offset, 2, 28) | field(self.shifts[0], 3, 16) | field(self.shifts[1], 4, 8) | field(self.shifts[2], 5, 0),
        ]
    }
}

/// How to add up a picture's windows, as stock lays it out.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct SumSettings {
    size: Size,
    picture: Aligned,
    result: Aligned,
    columns: u32,
    rows: u32,
    origin: [u32; 2],
    window: [u32; 2],
    steps: [u32; 2],
    transform: Transform,
    level: u32,
    shift: u32,
    windows: u32,
    table: [u32; TABLE_WORDS],
}

/// How to compare two pictures' windows, as stock lays it out.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct FilterSettings {
    size: Size,
    pictures: [Aligned; 2 * LEVELS],
    results: [Aligned; 2],
    transform: Transform,
    kind: u32,
    /// Two unused ones, four gains and the divisor.
    factors: [u32; 7],
    threshold: u32,
    floor: u32,
    ceiling: u32,
    weights: [u32; 3],
    limits: [u32; 2],
    windows: u32,
    table: [u32; TABLE_WORDS],
}

#[inline(never)]
pub fn sum(device: &mut impl Device, settings: &SumSettings) -> Result<(), Refused> {
    let (picture, result) = (settings.picture.checked()?, settings.result.checked()?);
    let [left, top] = settings.origin;
    let [width, height] = settings.window;
    let [across, down] = settings.steps;
    device.write(Register::PICTURES, picture);
    device.write(Register::RESULTS, result);
    device.write(Register::SIZE, settings.size.word());
    write_all(device, Register::WINDOWS, &[
        less_one(settings.columns, 6, 16) | less_one(settings.rows, 6, 0),
        field(left, 13, 16) | field(top, 13, 0),
        less_one(width, 8, 16) | less_one(height, 8, 0),
        less_one(across, 12, 16) | less_one(down, 12, 0),
    ]);
    write_all(device, Register::TRANSFORM, &settings.transform.words());
    device.write(Register::SUMS, field(settings.level, 10, 16) | field(settings.shift, 6, 0));
    finish(device, settings.windows, &settings.table);
    Ok(())
}

#[inline(never)]
pub fn filter(device: &mut impl Device, settings: &FilterSettings) -> Result<(), Refused> {
    for place in settings.pictures.iter().chain(&settings.results) { place.checked()?; }
    for (word, place) in settings.pictures.iter().enumerate() { device.write(Register::PICTURES.next(word), place.0); }
    for (word, place) in settings.results.iter().enumerate() { device.write(Register::RESULTS.next(word), place.0); }
    device.write(Register::SIZE, settings.size.word());
    write_all(device, Register::TRANSFORM, &settings.transform.words());
    let [upper, middle, lower] = settings.weights;
    write_all(device, Register::COMPARISON, &[
        settings.factors.iter().fold(field(settings.kind, 3, 0), |word, factor| word << 4 | field(*factor, 4, 0)),
        field(settings.threshold, 6, 0),
        field(settings.floor, 8, 16) | field(settings.ceiling, 9, 0),
        field(upper, 8, 24) | field(middle, 8, 16) | field(lower, 4, 0),
        field(settings.limits[0], 9, 16) | field(settings.limits[1], 14, 0),
    ]);
    finish(device, settings.windows, &settings.table);
    Ok(())
}
fn finish(device: &mut impl Device, windows: u32, table: &[u32; TABLE_WORDS]) {
    device.write(Register::WINDOW_COUNT, less_one(windows, 11, 0));
    write_all(device, Register::TABLE, table);
}

/// One direction of the block's transfer, as stock lays it out. Of its 44 bytes the last 24 have no reader.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct Transfer { kind: u32, burst: u32, step: u32, outward: u32, bytes: Aligned }

const TRANSFER_KIND: u32 = 3;
/// The registers of a channel: into the block or out of it.
const INWARD: u32 = 0x100;
const OUTWARD: u32 = 0x180;

#[inline(never)]
pub fn configure(device: &mut impl Device, transfer: &Transfer) -> Result<(), Refused> {
    let bytes = transfer.bytes.checked()?;
    if transfer.kind != TRANSFER_KIND { return Err(Refused); }
    let outward = transfer.outward != 0;
    let channel = if outward { OUTWARD } else { INWARD };
    let burst = match transfer.burst { 16 => 4, 8 => 3, 4 => 2, 2 => 1, _ => 0 };
    device.write(Register(channel + 0x04), field(transfer.step, 1, 16) | 1);
    let settings = Register(channel + 0x20);
    write_all(device, settings, &[u32::from(outward) << 28 | burst << 20 | TRANSFER_KIND << 12, 0, field(bytes, 26, 2)]);
    for word in 3..8 { device.write(settings.next(word), 0); }
    device.write(Register(channel + 0x44), u32::from(!outward));
    device.write(Register::CHANNELS, 1 << 28);
    Ok(())
}

const START: u32 = 1;
const STOP: u32 = 1 << 16;
pub fn start(device: &mut impl Device, users: [u32; 2]) {
    device.write(Register::USERS, field(users[0], 2, 0) | field(users[1], 2, 8));
    device.write(Register::CONTROL, START);
}

/// What a reset writes: runs of registers, first and last, with their value.
static RESET: [(u16, u16, u16); 11] = [
    (0x00, 0x54, 0), (0x60, 0x78, 0), (0x80, 0x9c, 0), (0x104, 0x104, 0), (0x10c, 0x10c, 15), (0x120, 0x144, 0), (0x184, 0x184, 0), (0x18c, 0x18c, 15),
    (0x1a0, 0x1c4, 0), (0x1f4, 0x1f4, 1), (0x1f8, 0x1f8, 0),
];
#[inline(never)]
pub fn reset(device: &mut impl Device) {
    for &(first, last, value) in &RESET {
        let mut register = Register(first.into());
        while register.0 <= last.into() {
            device.write(register, value.into());
            register = register.next(1);
        }
    }
    for word in 0..TABLE_WORDS { device.write(Register::TABLE.next(word), 0xabab_abab); }
    device.write(Register::CONTROL, STOP);
}
