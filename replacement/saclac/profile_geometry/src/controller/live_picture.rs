#![forbid(unsafe_code)]

//! The live picture's place on the display's video plane, left pending for
//! `apply_display_configuration`.

use core::num::{NonZeroU32, NonZeroU8};

use super::{ProfileGeometry, Refusal, Status, Tables};
use crate::memory::{Location, Memory};
use crate::ports::{DisplayPorts, DisplayWatch, Ports, StockCode, StockData};
use crate::stock::layout::{display, status};

const PART_VISIBLE: u32 = 0x1;
const PART_LAYOUT: u32 = 0x4;
const DISPLAY_SAMPLES: u32 = 1920;
const DISPLAY_LINES: u32 = 1080;
/// The format value that fits the whole picture into the display.
const FITTED: u32 = 3;
const FITTED_LINES: u32 = 960;
const BYTES_PER_SAMPLE: u32 = 2;
const FIRST_BANK_END: u32 = 0x5fff_ffff;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LivePicture {
    pub buffer: StockData,
    pub lines: u32,
    pub samples: u32,
    /// Display lines hidden above and below.
    pub hidden_lines: [u16; 2],
    /// Display samples hidden left and right.
    pub hidden_samples: [u16; 2],
    pub shown_lines: u32,
    pub shown_samples: u32,
    /// Column, then row.
    pub origin: [u32; 2],
    /// Horizontally, then vertically.
    pub mirrored: [bool; 2],
    pub graphic: bool,
    /// The first line shown, in display lines.
    pub first_line: u16,
}

/// The scale layout of a picture fitted into the display.
struct FittedPicture([u32; 6]);

impl FittedPicture {
    /// 0xeeb9e0. `None` when the hidden lines leave nothing of the picture.
    fn of(picture: &LivePicture, enlargement: NonZeroU32) -> Option<Self> {
        let cut = (picture.hidden_lines[0] as u32 * 2) / enlargement;
        let lines = picture.lines.wrapping_sub(cut) as u16;
        let scale = (FITTED_LINES / NonZeroU32::new(lines as u32)?) as u8 as u32;
        let shown_lines = (lines as u32 * scale) as u16;
        let mut shown_samples = (picture.samples as u16 as u32 * scale) as u16;
        if shown_samples as u32 > DISPLAY_SAMPLES {
            shown_samples >>= 1;
        }
        let column = (DISPLAY_SAMPLES as i32 - shown_samples as i32) >> 1 & !1;
        let row = (DISPLAY_LINES as i32 - shown_lines as i32) >> 1 & !1;
        Some(Self([column as u32, row as u32, picture.samples, lines as u32, shown_samples as u32, shown_lines as u32]))
    }
}

impl<M: Memory, P: Ports, T: Tables> ProfileGeometry<M, P, T> {
    fn write_halves<const N: usize>(&mut self, at: Location, values: [u32; N]) {
        for (index, value) in values.into_iter().enumerate() {
            self.memory.write_u16(at.plus(2 * index as u16), value as u16);
        }
    }

    /// 0xeeb888.
    pub fn place_live_picture(&mut self, picture: &LivePicture) -> Status {
        let hidden = |[before, after]: [u16; 2]| before as u32 + after as u32;
        let (hidden_samples, hidden_lines) = (hidden(picture.hidden_samples), hidden(picture.hidden_lines));
        if hidden_samples > picture.shown_samples || hidden_lines > picture.shown_lines {
            return Err(Refusal::BadArgument);
        }
        let lines = NonZeroU32::new(picture.lines).ok_or(Refusal::BadArgument)?;
        let enlargement = NonZeroU32::from(NonZeroU8::new((picture.shown_lines / lines) as u8).unwrap_or(NonZeroU8::MIN));
        let fitted = match self.memory.read_u32(status::PICTURE_FORMAT) {
            FITTED => Some(FittedPicture::of(picture, enlargement).ok_or(Refusal::BadArgument)?),
            _ => None,
        };
        let line_bytes = picture.samples.wrapping_mul(BYTES_PER_SAMPLE);
        let [column, row] = picture.origin;
        let from_line = |line: u16| (line as u32 / enlargement).wrapping_mul(line_bytes).wrapping_add(picture.buffer.0);
        let mut buffer = from_line(picture.first_line);
        self.write_halves(display::SCALE_LAYOUT, [column, row, picture.samples, picture.lines, picture.shown_samples, picture.shown_lines, picture.samples]);
        let format = match picture.mirrored {
            [false, false] => 3,
            [false, true] => 1,
            [true, false] => 2,
            [true, true] => 0,
        };
        self.memory.write_u32(display::SCALE_FORMAT, format);
        self.write_halves(
            display::QUAD,
            [
                column.wrapping_add(picture.hidden_samples[0] as u32),
                row.wrapping_add(picture.hidden_lines[0] as u32),
                picture.shown_samples - hidden_samples,
                picture.shown_lines - hidden_lines,
            ],
        );
        if let Some(fitted) = fitted {
            buffer = from_line(picture.hidden_lines[0]);
            self.write_halves(display::SCALE_LAYOUT, fitted.0);
            self.write_halves(display::QUAD.plus(2), [0, DISPLAY_SAMPLES, DISPLAY_LINES]);
        }
        self.memory.write_u32(display::CONFIGURATION_BITS, buffer);
        self.memory.write_u32(display::CHANNEL, (buffer > FIRST_BANK_END) as u32);
        self.memory.write_u32(display::SCALE_MODE, 3);
        self.memory.write_u8(display::OPACITY, 0x80);
        self.memory.write_u32(display::GRAPHIC, picture.graphic as u32);
        self.memory.set_bits_u32(display::PENDING, PART_LAYOUT);
        Ok(())
    }

    /// 0xeeb75c.
    pub fn show_live_picture(&mut self, visible: bool) {
        self.memory.write_u32(display::SELECTED_VALUE, visible as u32);
        self.memory.set_bits_u32(display::PENDING, PART_VISIBLE);
    }
}

impl<M: Memory, P: DisplayPorts, T: Tables> ProfileGeometry<M, P, T> {
    /// 0xeeb7c0.
    pub fn watch_display(&mut self, handler: StockCode) -> Status {
        if self.memory.read_u32(display::WATCHER) != 0 || !handler.is_set() {
            return Err(Refusal::WrongState);
        }
        let watch = self.ports.watch_display(handler);
        self.memory.write_u32(display::WATCH, watch.map_or(0, |watch| watch.0));
        if watch.is_none() {
            return Err(Refusal::WrongState);
        }
        self.memory.write_u32(display::WATCHER, handler.0);
        Ok(())
    }

    /// 0xeeb83c.
    pub fn forget_display(&mut self) -> Status {
        if self.memory.read_u32(display::WATCHER) == 0 {
            return Ok(());
        }
        let watch = DisplayWatch(self.memory.read_u32(display::WATCH));
        if !self.ports.forget_display(watch) {
            return Err(Refusal::WrongState);
        }
        self.memory.write_u32(display::WATCHER, 0);
        self.memory.write_u32(display::WATCH, 0);
        Ok(())
    }
}
