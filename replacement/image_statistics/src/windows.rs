use crate::settings::read;
use image_blocks::field;
use xm1_saclac_imaging::auto::{Grid, GridId, Segment, Span};
use xm1_saclac_imaging::driver::{Client, Event, Fault, Isp, Operation, Unit};

const SCALING: u16 = 0x15c;
const SEGMENTS: usize = 10;

/// A span in stock's order.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct SpanWords { start: u16, blocks: u8, size: u16 }
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct SegmentWords { position: u16, length: u16 }
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct GridWords { spans: [SpanWords; 2], gaps: [u16; 2] }
/// The columns of all segments, then their rows.
pub(crate) type BankWords = [[SegmentWords; SEGMENTS]; 2];

// The callers' structures keep what lies between the fields.
impl SpanWords {
    fn answer(self, to: &mut Self) { (to.start, to.blocks, to.size) = (self.start, self.blocks, self.size); }
}
impl GridWords {
    pub(crate) fn answer(self, to: &mut Self) {
        for (span, to) in self.spans.into_iter().zip(&mut to.spans) { span.answer(to); }
        to.gaps = self.gaps;
    }
}

impl From<SpanWords> for Span {
    fn from(words: SpanWords) -> Self { Self { start: words.start, blocks: words.blocks, size: words.size } }
}
impl From<SegmentWords> for Segment {
    fn from(words: SegmentWords) -> Self { Self { position: words.position, length: words.length } }
}
impl From<GridWords> for Grid {
    fn from(words: GridWords) -> Self { Self { spans: words.spans.map(Span::from), gaps: words.gaps } }
}
pub(crate) fn pairs(words: &BankWords) -> [[Segment; 2]; SEGMENTS] { core::array::from_fn(|index| [words[0][index].into(), words[1][index].into()]) }

const COLUMN_BITS: u32 = 14;
const ROW_BITS: u32 = 13;
impl SpanWords {
    pub(crate) fn read(isp: &mut impl Isp, register: u16, start_bits: u32) -> Self {
        let register = read(isp, register);
        Self { start: field(register, 16, start_bits) as u16, blocks: field(register, 12, 4) as u8 + 1, size: field(register, 0, 9) as u16 + 1 }
    }
}
impl SegmentWords {
    pub(crate) fn read(isp: &mut impl Isp, register: u16, position_bits: u32) -> Self {
        let register = read(isp, register);
        Self { position: field(register, 16, position_bits) as u16, length: field(register, 0, 13) as u16 + 1 }
    }
}
fn less(value: u16, by: u16) -> u16 { if value >= by { value - by } else { value } }

/// Undoes `auto`'s scaling of a start, a size and a gap. A start inside the margin is refused and stays, as in stock.
fn expand(isp: &mut impl Isp, start: u16, size: u16, gap: u16) -> [u16; 3] {
    let scaling = read(isp, SCALING);
    let [start, size, gap] = match field(scaling, 8, 3) {
        1 => {
            let (margin, shift) = (field(scaling, 24, 5), field(scaling, 16, 3));
            let start = if u32::from(start) < margin {
                isp.log(Event::Refused { client: Client::NONE, unit: Unit::Auto, operation: Operation::ACQUIRED, fault: Fault::Parameter });
                start
            } else {
                (((u32::from(start) - margin) << shift) + margin) as u16
            };
            [start, (u32::from(size) << shift) as u16, (u32::from(gap) << shift) as u16]
        }
        2..=4 => [less(start, 2), size, gap],
        _ => [start, size, gap],
    };
    [less(start, 6), size, gap]
}

pub(crate) fn read_grid(isp: &mut impl Isp, id: GridId) -> GridWords {
    let (registers, moved) = match id {
        GridId::First => ([0x100, 0x104, 0x108], 0),
        GridId::Second => ([0x200, 0x204, 0x258], 1),
        GridId::Third => ([0x300, 0x304, 0x30c], 6),
    };
    let first = SpanWords::read(isp, registers[0], ROW_BITS);
    let mut second = SpanWords::read(isp, registers[1], ROW_BITS);
    second.start = less(second.start, moved);
    let gaps = read(isp, registers[2]);
    let mut gaps = [field(gaps, 16, 9) as u16, field(gaps, 0, 9) as u16];
    if id == GridId::First { [second.start, second.size, gaps[1]] = expand(isp, second.start, second.size, gaps[1]); }
    GridWords { spans: [first, second], gaps }
}

pub(crate) fn read_first_bank(isp: &mut impl Isp, words: &mut BankWords) {
    for index in 0..SEGMENTS {
        let register = 0x10c + 8 * index as u16;
        words[0][index] = SegmentWords::read(isp, register, ROW_BITS);
        let row = SegmentWords::read(isp, register + 4, ROW_BITS);
        let [position, length, _] = expand(isp, row.position, row.length, 0);
        words[1][index] = SegmentWords { position, length };
    }
}
pub(crate) fn read_second_bank(isp: &mut impl Isp, words: &mut BankWords) {
    for index in 0..SEGMENTS {
        let register = 0x208 + 8 * index as u16;
        words[0][index] = SegmentWords::read(isp, register, COLUMN_BITS);
        words[1][index] = SegmentWords::read(isp, register + 4, ROW_BITS);
        words[1][index].position = less(words[1][index].position, 1);
    }
}

/// Stock's requests for the windows with a span, whose fields lie as here.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct SpanWindow { pub(crate) columns: SpanWords, pub(crate) rows: SegmentWords }
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct WindowSpan { pub(crate) columns: SegmentWords, pub(crate) rows: SpanWords }
impl SpanWindow {
    pub(crate) fn answer(self, to: &mut Self) { self.columns.answer(&mut to.columns); to.rows = self.rows; }
}
impl WindowSpan {
    pub(crate) fn answer(self, to: &mut Self) { to.columns = self.columns; self.rows.answer(&mut to.rows); }
}

pub(crate) fn read_exposure_window(isp: &mut impl Isp) -> [SegmentWords; 2] { [SegmentWords::read(isp, 0x400, COLUMN_BITS), SegmentWords::read(isp, 0x404, ROW_BITS)] }
pub(crate) fn read_column_window(isp: &mut impl Isp) -> SpanWindow { SpanWindow { columns: SpanWords::read(isp, 0x408, COLUMN_BITS), rows: SegmentWords::read(isp, 0x40c, ROW_BITS) } }
pub(crate) fn read_row_window(isp: &mut impl Isp) -> WindowSpan { WindowSpan { columns: SegmentWords::read(isp, 0x410, COLUMN_BITS), rows: SpanWords::read(isp, 0x414, ROW_BITS) } }
pub(crate) fn read_contrast_window(isp: &mut impl Isp) -> [SegmentWords; 2] {
    let [columns, mut rows] = [0x604, 0x608].map(|register| SegmentWords::read(isp, register, ROW_BITS));
    rows.position = less(rows.position, 1);
    [columns, rows]
}
