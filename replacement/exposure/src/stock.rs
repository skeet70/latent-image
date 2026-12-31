//! The image-5 tables and state words behind `timing`.

use core::ptr::read_volatile;
use xm1_saclac_profile_geometry::{ports::ConfigOffset, profile::ProfileHandle, stock::StockTables};

use crate::timing::{ConfigurationBytes, FrameTiming, ModeTiming, ScanClock, SensorTables, Timing};

const MODES: u32 = 0x0101_e014;
const FRAMES: u32 = 0x0101_de8c;
const FRAME_BYTES: u32 = 0x1c;
const POWERS: u32 = 0x0100_99c8;
const SCAN_WORDS: u32 = 0x0102_2f54;
const SCAN_COLUMNS: u32 = 6;
const BINARY_LOGARITHMS: u32 = 0x0101_e134;
const POWERS_OF_TEN: u32 = 0x0100_a60c;
const CONFIGURATION: *const u32 = 0x0096_ca50 as *const u32;
const CURRENT_MODE: *const u32 = 0x016f_8558 as *const u32;
const OUTPUT_LEVEL: *const u32 = 0x016f_8654 as *const u32;
const PROGRAMMED_LINES: *const u16 = 0x016f_8f26 as *const u16;
const SCAN_ROW: *const u32 = 0x016f_8658 as *const u32;
const SCAN_COLUMN: *const u8 = 0x016f_8664 as *const u8;

fn load(address: u32) -> u32 { unsafe { read_volatile(address as *const u32) } }

#[derive(Clone, Copy, Debug, Default)]
pub struct Tables;

impl SensorTables for Tables {
    fn mode(&self, mode: ProfileHandle) -> ModeTiming {
        let row = MODES.wrapping_add(mode.0.wrapping_mul(8));
        ModeTiming { row: load(row), flags: load(row.wrapping_add(4)) as u16 }
    }
    fn frame(&self, row: u32) -> FrameTiming {
        let row = FRAMES.wrapping_add(row.wrapping_mul(FRAME_BYTES));
        FrameTiming { lines: load(row.wrapping_add(4)), line_clocks: load(row.wrapping_add(8)), rate: load(row.wrapping_add(0x10)) }
    }
    fn power_of_two(&self, index: usize) -> u32 { load(POWERS + 4 * index as u32) }
    fn binary_logarithm(&self, index: usize) -> u16 { unsafe { read_volatile((BINARY_LOGARITHMS as usize + 2 * index) as *const u16) } }
    fn power_of_ten(&self, index: usize) -> u32 { load(POWERS_OF_TEN + 4 * index as u32) }
    fn scan_words(&self, scan: ScanClock) -> [ConfigOffset; 2] {
        let pair = SCAN_WORDS.wrapping_add(scan.row.wrapping_mul(SCAN_COLUMNS).wrapping_add(scan.column).wrapping_mul(8));
        [ConfigOffset(load(pair)), ConfigOffset(load(pair.wrapping_add(4)))]
    }
}

/// The configuration bank stock's reader uses.
#[derive(Clone, Copy, Debug, Default)]
pub struct Configuration;

impl ConfigurationBytes for Configuration {
    fn byte(&self, offset: ConfigOffset) -> u8 { unsafe { read_volatile(CONFIGURATION.read_volatile().wrapping_add(offset.0) as *const u8) } }
}

/// The line count the sensor was last given (0x016f8668 + 0x8be).
pub fn programmed_lines() -> u16 { unsafe { read_volatile(PROGRAMMED_LINES) } }

/// The mode the sensor was last given.
pub fn current_mode() -> ProfileHandle { unsafe { ProfileHandle(read_volatile(CURRENT_MODE)) } }

/// 0x1004618.
pub fn output_level() -> u32 { unsafe { read_volatile(OUTPUT_LEVEL) } }

/// The pair of words the current scan uses.
pub fn current_scan() -> ScanClock { unsafe { ScanClock { row: read_volatile(SCAN_ROW), column: read_volatile(SCAN_COLUMN) as u32 } } }

/// The arithmetic over stock's tables and configuration.
pub const fn timing() -> Timing<Tables, StockTables, Configuration> { Timing::new(Tables, StockTables, Configuration) }
