use image_blocks::{await_device, Error, Waiting};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Register(u32);
impl Register {
    /// Bit 0 is clear while the block resets, bit 1 is set while it runs.
    const CONTROL: Self = Self(0x00);
    const SELECTION: Self = Self(0x04);
    const LIMIT: Self = Self(0xac);
    pub const fn offset(self) -> u32 { self.0 }
    /// A word of a table, whose two halves lie apart.
    const fn of_table(table: u32, word: u32) -> Self { Self(if word < 4 { 0x08 } else { 0x40 } + 0x10 * table + 4 * word) }
}

pub trait Device {
    fn read(&mut self, register: Register) -> u32;
    fn write(&mut self, register: Register, value: u32);
}

const RESTING: u32 = 1;
const RUNNING: u32 = 2;
/// 100 ms, in ticks of 10 ms. No time has been measured on a camera; `Telemetry` measures it.
const LIMIT: u32 = 10;

/// What stock writes first and last around the tables.
const SWITCHES: [(Register, u32); 4] = [(Register(0xa0), 0xd_0000), (Register(0xa4), 0xd_0000), (Register(0xa8), 0xd_0000), (Register::SELECTION, 0x94)];
const CLEARED: [Register; 4] = [Register(0xb0), Register(0xb4), Register(0x98), Register(0x9c)];
/// The second word of each table, in its upper half. The first is `0xfff`, the others are 0.
const TABLES: [u16; 4] = [0x800, 0x9d0, 0xab0, 0xb60];
const TABLE_WORDS: u32 = 8;

pub fn prepare(device: &mut impl Device) { device.write(Register::LIMIT, 0x1fff); }
#[inline(never)]
pub fn configure(device: &mut impl Device) {
    for (register, value) in SWITCHES { device.write(register, value); }
    for (table, second) in (0..).zip(TABLES) {
        for word in 0..TABLE_WORDS {
            device.write(Register::of_table(table, word), match word { 0 => 0xfff, 1 => u32::from(second) << 16, _ => 0 });
        }
    }
    for register in CLEARED { device.write(register, 0); }
}
#[inline(never)]
pub fn start(device: &mut impl Device) { device.write(Register::CONTROL, RUNNING | RESTING); }
pub fn stop(device: &mut impl Device) { change_control(device, RUNNING); }
/// Resets the running block. One that does not come out of the reset goes on as it is, with `Error::Failed`.
#[inline(never)]
pub fn reset(device: &mut (impl Device + Waiting)) -> Result<(), Error> {
    change_control(device, RESTING);
    await_device(device, LIMIT, |device| device.read(Register::CONTROL) & RESTING != 0)
}
fn change_control(device: &mut impl Device, cleared: u32) {
    let control = device.read(Register::CONTROL);
    device.write(Register::CONTROL, control & !cleared);
}
