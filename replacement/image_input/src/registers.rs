/// A word of the block, by its offset from `0xfff10000`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Register(u16);
impl Register {
    /// Bit 0 and, for the output channel, bit 1: cleared to reset or stop, set again by the device when it is done.
    pub(crate) const CONTROL: Self = Self(0x000);
    pub(crate) const DELIVERY: Self = Self(0x004);
    pub(crate) const ROUTING: Self = Self(0x008);
    pub(crate) const SYNC: Self = Self(0x00c);
    pub(crate) const FORMAT: Self = Self(0x010);
    pub(crate) const LINE_LENGTH: Self = Self(0x024);
    pub(crate) const REGION_CONTROL: Self = Self(0x030);
    pub(crate) const OFFSET: Self = Self(0x03c);
    pub(crate) const GENERATOR_HOLD: Self = Self(0x044);
    pub(crate) const GENERATOR_RUN: Self = Self(0x048);
    pub(crate) const GENERATOR_LOAD: Self = Self(0x04c);
    pub(crate) const GENERATOR_MODE: Self = Self(0x050);
    pub(crate) const LINK_SEND: Self = Self(0x094);
    pub(crate) const LINK_FORM: Self = Self(0x098);
    pub(crate) const LINK_COUNTS: Self = Self(0x09c);
    pub(crate) const LINK_STATUS: Self = Self(0x0a8);
    pub(crate) const COMMAND_OPTION: Self = Self(0x140);
    pub(crate) const PLANE_UPDATE: Self = Self(0x13c);
    pub(crate) const MONITOR_SOURCE: Self = Self(0x388);
    pub(crate) const MONITOR: Self = Self(0x38c);
    pub(crate) const OUTPUT_START: Self = Self(0x390);
    pub(crate) const OUTPUT_CONTROL: Self = Self(0x394);
    pub(crate) const OUTPUT_LINE: Self = Self(0x398);
    pub(crate) const OUTPUT_LIMITS: Self = Self(0x39c);
    pub(crate) const OUTPUT_LINES: Self = Self(0x3a0);
    pub(crate) const OUTPUT_STRIDE: Self = Self(0x3a4);
    pub(crate) const OUTPUT_ADDRESS: Self = Self(0x3a8);
    pub(crate) const OUTPUT_FORMAT: Self = Self(0x3ac);
    pub(crate) const OUTPUT_CAUSES: Self = Self(0x3b4);
    pub(crate) const OUTPUT_THRESHOLD: Self = Self(0x3b8);

    pub(crate) const fn offset(self) -> u32 { self.0 as u32 }
    /// The register of the `index`th of several equal parts, `stride` bytes apart.
    pub(crate) const fn repeated(first: u16, stride: u16, index: usize) -> Self { Self(first + stride * index as u16) }
}

pub trait Device {
    fn read(&mut self, register: Register) -> u32;
    fn write(&mut self, register: Register, value: u32);
    /// Reads, changes and writes a register with nothing between: its writers run in several tasks and in interrupts.
    fn change(&mut self, register: Register, change: impl FnOnce(u32) -> u32);
}
