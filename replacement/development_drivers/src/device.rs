/// A register's address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Register(pub(crate) u32);
impl Register {
    pub const fn address(self) -> u32 { self.0 }
    pub(crate) const fn next(self, words: u32) -> Self { Self(self.0 + 4 * words) }
}

/// Development alone uses these registers.
pub trait Device {
    fn read(&mut self, register: Register) -> u32;
    fn write(&mut self, register: Register, value: u32);
}

/// A value that its field does not hold. Nothing of the request is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused;

/// Bits of a register: how many, and from which on.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Field { pub bits: u32, pub from: u32 }
impl Field {
    const fn mask(self) -> u32 { (1 << self.bits) - 1 }
    /// The value's lowest bits, as stock takes a value that it does not check.
    pub const fn cut(self, value: u32) -> u32 { (value & self.mask()) << self.from }
    pub const fn checked(self, value: u32) -> Result<u32, Refused> { if value <= self.mask() { Ok(value << self.from) } else { Err(Refused) } }
    /// The register's word with the value in the field.
    pub const fn put(self, word: u32, value: u32) -> u32 { word & !(self.mask() << self.from) | self.cut(value) }
}
pub(crate) const fn field(bits: u32, from: u32) -> Field { Field { bits, from } }

/// Two values in one register, the first in the upper half.
pub(crate) const fn halves([upper, lower]: [u32; 2], bits: u32) -> Result<u32, Refused> {
    match (field(bits, 16).checked(upper), field(bits, 0).checked(lower)) { (Ok(upper), Ok(lower)) => Ok(upper | lower), _ => Err(Refused) }
}
