//! The fields of the control register that `raid0` does not write.
use image_blocks::with;
use xm1_saclac_imaging::driver::{Isp, Register};

const CONTROL: Register = Register::Raid0(0);

/// Bits 25 to 27.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Grade { First, Second, Third, Fourth, Fifth }
impl Grade {
    pub(crate) const fn new(number: u32) -> Option<Self> {
        match number { 0 => Some(Self::First), 1 => Some(Self::Second), 2 => Some(Self::Third), 3 => Some(Self::Fourth), 4 => Some(Self::Fifth), _ => None }
    }
}
pub(crate) fn set_grade(isp: &mut impl Isp, grade: Grade) {
    let control = isp.read(CONTROL);
    isp.write(CONTROL, with(control, 25, 3, grade as u32));
}

const RESET_DONE: u32 = 1 << 28;
/// Every field that has a setting, and the reset's mark.
const RESET_FIELDS: u32 = 0x1f07_333f;
/// `is_reset` holds once the block has taken it.
pub(crate) fn begin_reset(isp: &mut impl Isp) {
    let control = isp.read(CONTROL);
    isp.write(CONTROL, control & !RESET_FIELDS);
}
pub(crate) fn is_reset(isp: &mut impl Isp) -> bool { isp.read(CONTROL) & RESET_DONE != 0 }
