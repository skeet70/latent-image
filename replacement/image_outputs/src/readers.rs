//! What a channel's registers hold, in stock's words. `mvrec` writes them.
use image_blocks::field;
use xm1_saclac_imaging::driver::{Bank, Isp, Register};

/// Two fields of `width` bits, the first in the register's lower half.
#[inline(never)]
fn pair(isp: &mut impl Isp, bank: Bank, offset: u16, width: u32) -> [u16; 2] {
    let register = isp.read(Register::Mvrec(bank, offset));
    [field(register, 0, width) as u16, field(register, 16, width) as u16]
}

pub(crate) fn dimensions(isp: &mut impl Isp, bank: Bank) -> [u16; 2] { pair(isp, bank, 0x04, 12).map(|less_one| less_one + 1) }

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct GeometryWords { enabled: u32, first: u16, second: u16 }
pub(crate) fn geometry(isp: &mut impl Isp, bank: Bank) -> GeometryWords {
    let [first, second] = [0x08, 0x0c].map(|offset| isp.read(Register::Mvrec(bank, offset)));
    GeometryWords { enabled: field(first, 31, 1), first: first as u16, second: second as u16 }
}

pub(crate) fn second_offset(isp: &mut impl Isp, bank: Bank) -> [u32; 2] { pair(isp, bank, 0x14, 13).map(u32::from) }

/// Width, height, offset and stride.
pub(crate) fn secondary_geometry(isp: &mut impl Isp, bank: Bank) -> [u16; 4] {
    let [width, height] = pair(isp, bank, 0xb0, 11);
    let [stride, offset] = pair(isp, bank, 0xb4, 11);
    [width + 1, height + 1, offset, stride + 1]
}

/// The caller's structure keeps the half behind the region.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct ReadbackWords { enabled: u32, region: u16, source: u32, mode: u32 }
const MODES: u32 = 5;
impl ReadbackWords {
    /// False for a mode the channel does not have. The rest is stored all the same, as in stock.
    pub(crate) fn read(&mut self, isp: &mut impl Isp, bank: Bank) -> bool {
        let register = isp.read(Register::Mvrec(bank, 0xb8));
        (self.enabled, self.region, self.source) = (field(register, 24, 1), field(register, 16, 8) as u16, field(register, 4, 2));
        let mode = field(register, 0, 3);
        if mode < MODES { self.mode = mode; }
        mode < MODES
    }
}

/// The caller's structure keeps the half behind the stride.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct AddressWords { address: u32, stride: u16 }
impl AddressWords {
    pub(crate) fn read(&mut self, isp: &mut impl Isp, bank: Bank) {
        self.address = field(isp.read(Register::Mvrec(bank, 0xc0)), 0, 30);
        self.stride = field(isp.read(Register::Mvrec(bank, 0xc4)), 0, 13) as u16;
    }
}

pub(crate) fn nibbles(isp: &mut impl Isp, bank: Bank) -> [u8; 2] {
    let register = isp.read(Register::Mvrec(bank, 0xf4));
    [field(register, 0, 4) as u8, field(register, 4, 4) as u8]
}
