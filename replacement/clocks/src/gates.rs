#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Bank { First, Second }
impl Bank {
    const fn bit(self, bit: u8) -> Line { Line { bank: self, bit } }
}
const FIRST: Bank = Bank::First;
const SECOND: Bank = Bank::Second;

/// The register bit that opens a gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Line { pub(crate) bank: Bank, bit: u8 }
impl Line {
    pub(crate) const fn mask(self) -> u32 { 1 << self.bit }
}

/// Stock's table at `0x7c86d4`, by the number callers open. Several numbers share a line.
pub(crate) const LINES: [Line; 47] = [
    FIRST.bit(1), FIRST.bit(2), FIRST.bit(14), FIRST.bit(2), FIRST.bit(2), FIRST.bit(2),
    FIRST.bit(2), FIRST.bit(16), FIRST.bit(16), FIRST.bit(3), FIRST.bit(9), FIRST.bit(10),
    FIRST.bit(11), FIRST.bit(17), FIRST.bit(17), FIRST.bit(18), FIRST.bit(23), FIRST.bit(20),
    FIRST.bit(19), FIRST.bit(21), FIRST.bit(22), SECOND.bit(0), SECOND.bit(0), FIRST.bit(13),
    SECOND.bit(1), FIRST.bit(4), SECOND.bit(13), FIRST.bit(8), SECOND.bit(5), SECOND.bit(7),
    SECOND.bit(7), FIRST.bit(31), SECOND.bit(9), SECOND.bit(10), SECOND.bit(11), FIRST.bit(30),
    SECOND.bit(14), FIRST.bit(28), FIRST.bit(29), SECOND.bit(15), FIRST.bit(0), SECOND.bit(2),
    SECOND.bit(8), FIRST.bit(7), FIRST.bit(6), SECOND.bit(6), FIRST.bit(5),
];

/// A gate's number in `LINES`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Gate(u8);
impl Gate {
    pub(crate) const fn new(number: u32) -> Option<Self> { if (number as usize) < LINES.len() { Some(Self(number as u8)) } else { None } }
    pub(crate) const fn index(self) -> usize { self.0 as usize }
    pub(crate) const fn line(self) -> Line { LINES[self.0 as usize] }
}
