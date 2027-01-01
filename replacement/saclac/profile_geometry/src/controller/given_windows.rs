#![forbid(unsafe_code)]

//! The statistics windows a caller places itself, and the filter level it sets beside them.

use core::num::NonZeroU32;

use super::changes::{Mask, Subscription};
use super::queries::{Span, Windows};
use super::rectangles::Band;
use super::windows::{Grid, GridKind};
use super::{ProfileGeometry, Refusal, Status, Tables};
use crate::memory::Memory;
use crate::numeric::{linear, LinearTable};
use crate::ports::{CaptureControls, ConfigOffset, Configuration, Ports};
use crate::profile::{ClassIndex, RectangleKind};
use crate::stock::layout::work::records;

const TRACKED_STAGE: u32 = 0x80;
const RECTANGLE_STAGE: u32 = 0x200;

/// The offsets are in the rectangle set's record.
const RECTANGLES: [(RectangleKind, u16, Subscription); 3] =
    [(RectangleKind::Plain, 0, Subscription::Grouped(9)), (RectangleKind::Rows, 8, Subscription::Grouped(10)), (RectangleKind::Columns, 0x12, Subscription::Grouped(11))];

/// For class 0, then for the others: top, left, height and width. Top and height are divided by the first multiplier.
const CONFIGURED: [[[u32; 4]; 2]; 3] = [
    [[0x2f0b, 0x2f0d, 0x2f0f, 0x2f11], [0x2f07, 0x2f09, 0x2f0f, 0x2f11]],
    [[0x2f30, 0x2f32, 0x2f34, 0x2f36], [0x2f2c, 0x2f2e, 0x2f34, 0x2f36]],
    [[0x2f55, 0x2f57, 0x2f59, 0x2f5b], [0x2f51, 0x2f53, 0x2f59, 0x2f5b]],
];

const MOST_FILTER_LEVEL: u32 = 63;
const UNCONFIGURED_FACTOR: u8 = 4;

/// The windows to place; the others stay.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct GivenWindows {
    pub grids: [Option<(GridKind, Grid)>; 3],
    /// Its first ten cells become the tracked windows.
    pub tracked: Option<Grid>,
    /// Plain, banded by rows and banded by columns.
    pub rectangles: [Option<Band>; 3],
}

impl<M: Memory, P: Ports, T: Tables> ProfileGeometry<M, P, T> {
    /// 0xeda9c4.
    pub fn place_windows(&mut self, given: &GivenWindows) -> Status {
        for (kind, grid) in given.grids.into_iter().flatten() {
            if self.subscribed(kind.subscription()) {
                self.write_grid(kind.record(), grid);
                self.add_to_mask(Mask::Geometry, kind.stage());
            }
        }
        if let Some(grid) = given.tracked.filter(|_| self.subscribed(Subscription::Grouped(13))) {
            self.write_windows(records::TRACKED_WINDOWS, &cells(&grid));
            self.add_to_mask(Mask::Geometry, TRACKED_STAGE);
        }
        for ((kind, offset, subscription), band) in RECTANGLES.into_iter().zip(given.rectangles) {
            if let Some(band) = band.filter(|_| self.subscribed(subscription)) {
                self.write_band(records::RECTANGLE_SET.plus(offset), band, kind);
                self.add_to_mask(Mask::Geometry, RECTANGLE_STAGE);
            }
        }
        self.send_geometry()
    }

    /// 0xedb160.
    pub fn place_configured_rectangles(&mut self) -> Status {
        let profile = self.current_profile();
        let row = (self.profiles.entry(profile).class != ClassIndex(0)) as usize;
        let divisor = NonZeroU32::new(self.profiles.first_multiplier(profile));
        let rectangles = CONFIGURED.map(|rows| {
            let [top, left, height, width] = rows[row].map(|at| self.ports.halfword(ConfigOffset(at)));
            divisor.map(|divisor| Band { top: (top as u32 / divisor) as u16, height: (height as u32 / divisor) as u16, left, width, step: 1 })
        });
        self.place_windows(&GivenWindows { rectangles, ..GivenWindows::default() })
    }
}

impl<M: Memory, P: CaptureControls + Configuration, T: Tables + LinearTable> ProfileGeometry<M, P, T> {
    /// `level` is in hundredths of an octave (0xedadf0).
    pub fn set_filter_level(&mut self, record_kind: u32, level: i16) -> Status {
        let factor = match record_kind {
            2 => self.ports.byte(ConfigOffset(0x879d)),
            3 => self.ports.byte(ConfigOffset(0x879c)),
            _ => UNCONFIGURED_FACTOR,
        };
        let eighths = linear(self.profiles.tables(), level as i32).wrapping_mul(factor as u32) >> 2 << 3;
        let filter = (eighths / 100 + 1) >> 1 & 0x7fff;
        if self.ports.set_filter_level(self.pipeline_channel(), filter.min(MOST_FILTER_LEVEL) as u8) { Ok(()) } else { Err(Refusal::PipelineRefused) }
    }
}

/// The cells of `grid` row by row; what is past the last one covers a single pixel.
fn cells(grid: &Grid) -> Windows {
    let mut windows = Windows::filled(0);
    let places = (0..grid.rows as u16).flat_map(|row| (0..grid.columns as u16).map(move |column| (row, column)));
    let place = |first: u16, step: u16, gap: u16, index: u16| first.wrapping_add(index.wrapping_mul(step.wrapping_add(gap)));
    for ((rows, columns), (row, column)) in windows.rows.iter_mut().zip(&mut windows.columns).zip(places) {
        *rows = Span { start: place(grid.top, grid.row_height, grid.row_gap, row), length: grid.row_height };
        *columns = Span { start: place(grid.left, grid.column_width, grid.column_gap, column), length: grid.column_width };
    }
    windows
}
