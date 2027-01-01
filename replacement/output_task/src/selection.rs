use core::cell::Cell;

use crate::stock;

/// What a caller asks for, in stock's layout.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Configuration {
    pub kind: u32,
    pub size: u32,
    pub route: u32,
    pub enabled: u32,
    pub scan: u32,
}

/// The fields of the clock register `0xfff88024` in the order in which they are written.
#[derive(Clone, Copy)]
enum Field { Gate, Pixel, Line, Source, Plane }

impl Field {
    const fn place(self) -> (u32, u32) {
        match self {
            Self::Gate => (0x1_0000, 16),
            Self::Pixel => (0x7000, 12),
            Self::Line => (0xf00, 8),
            Self::Source => (0x6_0000, 17),
            Self::Plane => (0xf0, 4),
        }
    }
}

struct Clock { source: u8, gate: u8, pixel: u8, line: u8, plane: u8 }

/// Stock's table at `0x7ceeb8` without the pins and the second clock, which it has for no mode.
const CLOCKS: [Clock; 8] = [
    Clock { source: 3, gate: 0, pixel: 3, line: 1, plane: 1 },
    Clock { source: 1, gate: 0, pixel: 3, line: 1, plane: 2 },
    Clock { source: 2, gate: 0, pixel: 3, line: 1, plane: 2 },
    Clock { source: 0, gate: 0, pixel: 3, line: 1, plane: 8 },
    Clock { source: 3, gate: 0, pixel: 3, line: 0, plane: 0 },
    Clock { source: 3, gate: 0, pixel: 3, line: 6, plane: 1 },
    Clock { source: 2, gate: 0, pixel: 1, line: 1, plane: 2 },
    Clock { source: 2, gate: 0, pixel: 0, line: 1, plane: 2 },
];

/// The answer to callers for a configuration without a mode.
const NONE: u32 = 8;

#[repr(C)]
pub struct Selection {
    configuration: [Cell<u32>; 5],
    mode: Cell<u32>,
    started: Cell<bool>,
    clocked: Cell<bool>,
}

impl Selection {
    pub fn mode(&self) -> u32 { self.mode.get() }

    /// The mode for `configuration`. The first one without an output resets the selection.
    pub fn choose(&self, configuration: &Configuration) -> u32 {
        match configuration {
            Configuration { kind: 0 | 11, .. } => {
                if !self.started.replace(true) {
                    self.clocked.set(false);
                    self.keep(&Configuration { kind: 11, size: 0, route: 0, enabled: 0, scan: 0 });
                    self.mode.set(NONE);
                }
                NONE
            }
            Configuration { kind: 12.., .. } => NONE,
            Configuration { route: 1, size: 2, .. } => 2,
            Configuration { route: 1, size: 3..=7, .. } => 6,
            Configuration { route: 1, size: 8 | 9, .. } => 7,
            Configuration { route: 1, .. } => 1,
            Configuration { scan: 1, .. } => 0,
            _ => 3,
        }
    }

    pub fn configure(&self, configuration: &Configuration) {
        self.apply(self.choose(configuration));
        self.keep(configuration);
    }

    /// Selects the mode of the last configuration again.
    pub fn renew(&self) {
        let [kind, size, route, enabled, scan] = self.configuration.each_ref().map(Cell::get);
        self.apply(self.choose(&Configuration { kind, size, route, enabled, scan }));
    }

    fn keep(&self, &Configuration { kind, size, route, enabled, scan }: &Configuration) {
        for (cell, value) in self.configuration.iter().zip([kind, size, route, enabled, scan]) { cell.set(value); }
    }

    fn apply(&self, mode: u32) {
        if self.mode.get() == mode { return; }
        let Some(clock) = CLOCKS.get(mode as usize) else { return };
        if !self.clocked.replace(true) { stock::start_clock(); }
        for (field, value) in [(Field::Gate, clock.gate), (Field::Pixel, clock.pixel), (Field::Line, clock.line), (Field::Source, clock.source), (Field::Plane, clock.plane)] {
            let (mask, shift) = field.place();
            stock::change_clock(mask, u32::from(value) << shift);
        }
        self.mode.set(mode);
    }
}
