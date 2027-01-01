use image_blocks::{at_most, field, with, Error};
use xm1_saclac_imaging::driver::{change, Isp, Register};

pub(crate) fn read(isp: &mut impl Isp, offset: u16) -> u32 { isp.read(Register::Auto(offset)) }
pub(crate) fn write(isp: &mut impl Isp, offset: u16, value: u32) { isp.write(Register::Auto(offset), value) }

pub(crate) const CONTROL: u16 = 0x000;
const PARTS: u16 = 0x004;
const LAST_PART: u16 = 0x008;
const SCALING: u16 = 0x15c;
const WEIGHTS: u16 = 0x190;
const POINT_KIND: u16 = 0x308;
const POINT_LEVEL: u16 = 0x310;

/// Parts of the block, a bit each in stock's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Parts(u32);
/// Where the first eight parts' switches lie in `PARTS`. The ninth is bit 0 of `LAST_PART`.
const SWITCHES: [u32; 8] = [8, 12, 4, 0, 1, 2, 9, 13];
impl Parts {
    pub(crate) fn parse(word: u32) -> Result<Self, Error> { at_most(word, 0x1ff).map(Self).ok_or(Error::Argument) }
    /// Switches the parts and leaves the others: a switch is written with its bit 16 places higher.
    pub(crate) fn switch(self, isp: &mut impl Isp, on: bool) {
        let set = |register: u32, shift: u32| with(register, shift, 1, on.into()) | 1 << (shift + 16);
        change(isp, Register::Auto(PARTS), |first| SWITCHES.iter().enumerate().filter(|(part, _)| self.0 >> part & 1 != 0).fold(first, |register, (_, shift)| set(register, *shift)));
        change(isp, Register::Auto(LAST_PART), |last| if self.0 >> SWITCHES.len() & 1 != 0 { set(last, 0) } else { last });
    }
}

/// Stock's request for `auto::set_selectors`.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct SelectorWords { pub(crate) first: u8, pub(crate) second: u8, pub(crate) third: u32, pub(crate) fourth: u32, pub(crate) source: u32, pub(crate) enabled: u32 }

/// How the rows of the first grid and the first bank are scaled. Each field is cut to its width.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct Scaling { bits0: u8, mode: u32, shift: u32, margin: u8 }
impl Scaling {
    /// The caller's structure keeps what lies between the fields.
    pub(crate) fn answer(self, to: &mut Self) { (to.bits0, to.mode, to.shift, to.margin) = (self.bits0, self.mode, self.shift, self.margin); }
    pub(crate) fn write(self, isp: &mut impl Isp) {
        change(isp, Register::Auto(SCALING), |others| {
            let low = with(with(others, 0, 6, u32::from(self.bits0) & 0x3f), 8, 3, self.mode & 7);
            with(with(low, 16, 3, self.shift & 7), 24, 5, u32::from(self.margin) & 0x1f)
        });
    }
    pub(crate) fn read(isp: &mut impl Isp) -> Self {
        let register = read(isp, SCALING);
        Self { bits0: field(register, 0, 6) as u8, mode: field(register, 8, 3), shift: field(register, 16, 3), margin: field(register, 24, 5) as u8 }
    }
}

const TERM_BITS: u32 = 12;
/// Stock compares a term as a signed number, so one above 0x7fff passes and loses its upper bits.
fn term(value: u16, bits: u32) -> Result<u32, Error> { if value as i16 >= 1 << bits { Err(Error::Argument) } else { Ok(u32::from(value) & ((1 << bits) - 1)) } }

/// A row of the colour matrix with a switch and an offset, in stock's order.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
struct SwitchedRow { bit24: u8, offset: u16, level: u16, terms: [u16; 4] }
#[derive(Clone, Copy, Debug)]
#[repr(C)]
struct PlainRow { level: u16, terms: [u16; 4] }
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct ColourMatrix { first: SwitchedRow, second: PlainRow, third: SwitchedRow, fourth: SwitchedRow }
/// Each row's three registers: its level, then its terms by two.
const ROWS: [u16; 4] = [0x160, 0x16c, 0x178, 0x184];
impl SwitchedRow {
    fn answer(self, to: &mut Self) { (to.bit24, to.offset, to.level, to.terms) = (self.bit24, self.offset, self.level, self.terms); }
    fn words(self) -> Result<[u32; 3], Error> {
        let [level, terms @ ..] = PlainRow { level: self.level, terms: self.terms }.words()?;
        Ok([u32::from(self.bit24 & 1) << 24 | term(self.offset, 6)? << 16 | level, terms[0], terms[1]])
    }
    fn read(isp: &mut impl Isp, row: u16) -> Self {
        let register = read(isp, row);
        let PlainRow { level, terms } = PlainRow::read(isp, row);
        Self { bit24: field(register, 24, 1) as u8, offset: field(register, 16, 6) as u16, level, terms }
    }
}
impl PlainRow {
    fn words(self) -> Result<[u32; 3], Error> {
        let [a, b, c, d] = self.terms;
        let pair = |first: u16, second: u16| Ok(term(first, TERM_BITS)? << 16 | term(second, TERM_BITS)?);
        Ok([term(self.level, TERM_BITS)?, pair(a, b)?, pair(c, d)?])
    }
    fn read(isp: &mut impl Isp, row: u16) -> Self {
        let [level, first, second] = [0, 4, 8].map(|offset| read(isp, row + offset));
        let upper = |register: u32| field(register, 16, TERM_BITS) as u16;
        let lower = |register: u32| field(register, 0, TERM_BITS) as u16;
        Self { level: lower(level), terms: [upper(first), lower(first), upper(second), lower(second)] }
    }
}
impl ColourMatrix {
    pub(crate) fn answer(self, to: &mut Self) {
        self.first.answer(&mut to.first);
        to.second = self.second;
        self.third.answer(&mut to.third);
        self.fourth.answer(&mut to.fourth);
    }
    pub(crate) fn write(&self, isp: &mut impl Isp) -> Result<(), Error> {
        let rows = [self.first.words()?, self.second.words()?, self.third.words()?, self.fourth.words()?];
        // Stock's order: the levels of the switched rows before the plain row's.
        let [first, second, third, fourth] = ROWS;
        for (row, words) in [(first, &rows[0]), (third, &rows[2]), (fourth, &rows[3]), (second, &rows[1])] { write(isp, row, words[0]); }
        for (row, [_, terms, _]) in ROWS.into_iter().zip(&rows) { write(isp, row + 4, *terms); }
        for (row, [_, _, terms]) in ROWS.into_iter().zip(&rows) { write(isp, row + 8, *terms); }
        Ok(())
    }
    pub(crate) fn read(isp: &mut impl Isp) -> Self {
        let [first, second, third, fourth] = ROWS;
        Self { first: SwitchedRow::read(isp, first), second: PlainRow::read(isp, second), third: SwitchedRow::read(isp, third), fourth: SwitchedRow::read(isp, fourth) }
    }
}

/// Three numbers of six bits.
pub(crate) fn write_weights(isp: &mut impl Isp, weights: [u8; 3]) -> Result<(), Error> {
    let mut register = 0;
    for (index, weight) in weights.into_iter().enumerate() { register |= at_most(weight.into(), 0x3f).ok_or(Error::Argument)? << (8 * index); }
    write(isp, WEIGHTS, register);
    Ok(())
}
pub(crate) fn read_weights(isp: &mut impl Isp) -> [u8; 3] {
    let register = read(isp, WEIGHTS);
    [0, 8, 16].map(|shift| field(register, shift, 6) as u8)
}

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct PointWords { kind: u32, level: u16 }
impl PointWords {
    pub(crate) fn write(self, isp: &mut impl Isp) -> Result<(), Error> {
        let kind = at_most(self.kind, 5).ok_or(Error::Argument)?;
        let level = at_most(self.level.into(), 0x3ff).ok_or(Error::Argument)?;
        write(isp, POINT_KIND, kind);
        write(isp, POINT_LEVEL, level);
        Ok(())
    }
}

/// A register that takes a whole word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Threshold { First = 0x500, Second = 0x504, Third = 0x508, Fourth = 0x50c, Fifth = 0x510, Sixth = 0x514, Contrast = 0x700 }
pub(crate) fn write_threshold(isp: &mut impl Isp, threshold: Threshold, value: u32) { write(isp, threshold as u16, value) }
pub(crate) fn write_three(isp: &mut impl Isp, values: &[u32; 3]) {
    for (register, value) in [0x518, 0x51c, 0x520].into_iter().zip(values) { write(isp, register, *value); }
}

/// Stock's request for a count, whose first word nothing reads.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct CountWords { _unread: u32, count: u16 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Count { Exposure = 0x524, Contrast = 0x704 }
impl CountWords {
    /// Bit 8 says whether there is a count.
    pub(crate) fn write(self, isp: &mut impl Isp, register: Count) -> Result<(), Error> {
        let count = at_most(self.count.into(), 0xff).ok_or(Error::Argument)?;
        write(isp, register as u16, 1 << 9 | u32::from(count != 0) << 8 | count);
        Ok(())
    }
}
