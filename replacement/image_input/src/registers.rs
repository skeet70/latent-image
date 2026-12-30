/// A word of the block, by its offset from `0xfff10000`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Register(u16);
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

pub(crate) trait Device {
    fn read(&mut self, register: Register) -> u32;
    fn write(&mut self, register: Register, value: u32);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub(crate) enum Error {
    Argument = -30,
    Handle = -20,
    Busy = -12,
    Idle = -11,
    Failed = -255,
}

/// One of two equal parts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Half { First = 0, Second = 1 }
impl Half {
    pub(crate) const fn new(number: u32) -> Option<Self> { match number { 0 => Some(Self::First), 1 => Some(Self::Second), _ => None } }
}

pub(crate) const fn flag(word: u32) -> Option<bool> { match word { 0 => Some(false), 1 => Some(true), _ => None } }
pub(crate) const fn at_most(word: u32, limit: u32) -> Option<u32> { if word <= limit { Some(word) } else { None } }
pub(crate) const fn within(value: u32, first: u32, last: u32) -> Option<u32> { if first <= value && value <= last { Some(value) } else { None } }
/// `register` with the `width` bits from `shift` set to `field`.
pub(crate) const fn with(register: u32, shift: u32, width: u32, field: u32) -> u32 { register & !(((1 << width) - 1) << shift) | field << shift }
pub(crate) const fn field(register: u32, shift: u32, width: u32) -> u32 { register >> shift & ((1 << width) - 1) }
