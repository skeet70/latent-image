//! The conversions of a prepared scaler: each picture's levels one after another, then the
//! window sums and the filter over the first picture.

use crate::{
    layout::{Level, ScalerState, Slot, Statistics, Transform, Windows, PICTURES},
    BusAddress,
};

/// An entry of live view.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct Listener(pub u32);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PictureIndex(u8);

impl PictureIndex {
    pub const fn new(index: u32) -> Option<Self> { if index < PICTURES as u32 { Some(Self(index as u8)) } else { None } }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Progress {
    Complete = 0,
    MoreLevels = 2,
}

/// One direction of the converter's transfer, as 0xda608c takes it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(C)]
pub struct Transfer {
    kind: u32,
    burst: u32,
    source_step: u32,
    target_step: u32,
    bytes: u32,
    unread: [u32; 6],
}

impl Transfer {
    const TO_CONVERTER: Self = Self { kind: 3, burst: 16, source_step: 0, target_step: 0, bytes: 0x400_0000, unread: [0; 6] };

    const fn results(windows: u32) -> Self { Self { kind: 3, burst: 1, source_step: 1, target_step: 1, bytes: windows << 3, unread: [0; 6] } }

    const fn both(windows: u32) -> [Self; 2] { [Self::TO_CONVERTER, Self::results(windows)] }
}

const TABLE_WORDS: usize = 16;
const UNREAD_WORDS: usize = 48;

/// The converter did not start; no completion follows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Refused;

/// The converter's settings for the window sums (0xda5f14).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(C)]
pub struct SumSettings {
    half_line: u32,
    lines: u32,
    picture: BusAddress,
    result: BusAddress,
    columns: u32,
    rows: u32,
    origin: [u32; 2],
    size: [u32; 2],
    steps: [u32; 2],
    mode: u32,
    flags: [u8; 4],
    limits: [u32; 2],
    offset: u32,
    shifts: [u32; 3],
    level: u32,
    shift: u32,
    windows: u32,
    table: [u32; TABLE_WORDS],
    unread: [u32; UNREAD_WORDS],
}

/// The converter's settings for the filter (0xda5f24).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(C)]
pub struct FilterSettings {
    half_line: u32,
    lines: u32,
    first: Slot,
    compared: Slot,
    results: [BusAddress; 2],
    mode: u32,
    flags: [u8; 4],
    limits: [u32; 2],
    offset: u32,
    shifts: [u32; 3],
    kind: u32,
    unused: [u32; 2],
    gains: [u32; 4],
    divisor: u32,
    threshold: u32,
    floor: u32,
    ceiling: u32,
    weights: [u32; 3],
    statistics_limits: [u32; 2],
    windows: u32,
    table: [u32; TABLE_WORDS],
    unread: [u32; UNREAD_WORDS],
}

pub trait Converter {
    /// 0x1054784; `ScalerState::level_ended` follows.
    fn convert(&mut self, level: &Level);
    fn sum(&mut self, settings: &SumSettings);
    fn filter(&mut self, settings: &FilterSettings);
    /// 0xda608c with stage 1; `ScalerState::sums_ended` follows.
    fn start_sums(&mut self, transfers: &[Transfer; 2]) -> Result<(), Refused>;
    /// 0xda608c with stage 2; `ScalerState::filter_ended` follows.
    fn start_filter(&mut self, transfers: &[Transfer; 2]) -> Result<(), Refused>;
    /// 0xda61d8.
    fn finish(&mut self);
    /// 0xda5f4c.
    fn stop(&mut self);
}

pub trait Listeners {
    fn level_ended(&mut self, listener: Listener, progress: Progress, picture: PictureIndex);
    fn results_ready(&mut self, listener: Listener, results: BusAddress, windows: u16);
}

impl Transform {
    /// 0xeef7c8 for the filter.
    const fn filter_mode(&self) -> u32 { if self.flags[1] == 1 { 2 } else { 0 } }

    /// 0xeef7c8 for the sums.
    const fn sum_mode(&self) -> u32 { if self.flags[0] == 1 { self.filter_mode() >> 1 } else { self.filter_mode() } }
}

impl ScalerState {
    /// 0xef03cc.
    pub fn convert_next(&mut self, picture: PictureIndex, listener: Option<Listener>, converter: &mut impl Converter, listeners: &mut impl Listeners) {
        let index = picture.0 as usize;
        let (Some(slot), Some(&next)) = (self.slots.get(index), self.levels.next.get(index)) else { return };
        let places = [slot.picture].into_iter().chain(slot.smaller);
        let Some(level) = (next as usize).checked_sub(1).and_then(|made| self.levels.levels.get_mut(made)) else { return };
        let mut pair = places.skip(next as usize - 1);
        level.source = pair.next().unwrap_or_default();
        level.target = pair.next().unwrap_or_default();
        if self.levels.used > next {
            self.converted = picture.0 as u32;
            self.level_listener = listener.map_or(0, |listener| listener.0);
            converter.convert(level);
        } else if let Some(listener) = listener {
            listeners.level_ended(listener, Progress::Complete, picture);
        }
    }

    /// 0xeef720.
    pub fn level_ended(&mut self, listeners: &mut impl Listeners) {
        let Some(picture) = PictureIndex::new(self.converted) else { return };
        let Some(next) = self.levels.next.get_mut(picture.0 as usize) else { return };
        *next = next.wrapping_add(1);
        let progress = if self.levels.used > *next { Progress::MoreLevels } else { Progress::Complete };
        if self.level_listener != 0 {
            listeners.level_ended(Listener(self.level_listener), progress, picture);
        }
    }

    /// 0xef0470.
    pub fn start_sums(&mut self, listener: Option<Listener>, converter: &mut impl Converter) -> Result<(), Refused> {
        self.sum_listener = listener.map_or(0, |listener| listener.0);
        let Windows { columns, rows, origin, width, height, steps, count } = self.windows;
        let Transform { flags, limits, offset, shifts, .. } = self.transform;
        converter.sum(&SumSettings {
            half_line: self.line_bytes >> 1,
            lines: self.lines,
            picture: self.pictures[0],
            result: self.results[0],
            columns,
            rows,
            origin,
            size: [width, height],
            steps,
            mode: self.transform.sum_mode(),
            flags,
            limits,
            offset,
            shifts,
            level: self.statistics.level,
            shift: self.statistics.shift,
            windows: count,
            table: [0; TABLE_WORDS],
            unread: [0; UNREAD_WORDS],
        });
        converter.start_sums(&Transfer::both(count))
    }

    /// 0xeef8a8.
    pub fn sums_ended(&mut self, converter: &mut impl Converter, listeners: &mut impl Listeners) {
        converter.finish();
        if self.sum_listener != 0 {
            listeners.results_ready(Listener(self.sum_listener), self.results[0], self.windows.count as u16);
        }
    }

    /// Filters the first picture against `compared` (0xef0594, without its diagnostic dump).
    pub fn start_filter(&mut self, compared: PictureIndex, listener: Option<Listener>, converter: &mut impl Converter) -> Result<(), Refused> {
        let &compared = self.slots.get(compared.0 as usize).ok_or(Refused)?;
        self.filter_listener = listener.map_or(0, |listener| listener.0);
        let Transform { flags, limits, offset, shifts, .. } = self.transform;
        let Statistics { kind, unused, gains, divisor, threshold, floor, ceiling, weights, limits: statistics_limits, .. } = self.statistics;
        converter.filter(&FilterSettings {
            half_line: self.line_bytes >> 1,
            lines: self.lines,
            first: self.slots[0],
            compared,
            results: self.results,
            mode: self.transform.filter_mode(),
            flags,
            limits,
            offset,
            shifts,
            kind,
            unused,
            gains,
            divisor,
            threshold,
            floor,
            ceiling,
            weights,
            statistics_limits,
            windows: self.windows.count,
            table: [0; TABLE_WORDS],
            unread: [0; UNREAD_WORDS],
        });
        converter.start_filter(&Transfer::both(self.windows.count))
    }

    /// 0xeef868.
    pub fn filter_ended(&mut self, converter: &mut impl Converter, listeners: &mut impl Listeners) {
        converter.finish();
        if self.filter_listener != 0 {
            listeners.results_ready(Listener(self.filter_listener), self.results[1], self.windows.count as u16);
        }
    }
}

/// 0xef03b8.
pub fn stop(converter: &mut impl Converter) { converter.stop() }

const _: () = {
    assert!(core::mem::size_of::<Transfer>() == 44);
    assert!(core::mem::size_of::<SumSettings>() == 348);
    assert!(core::mem::size_of::<FilterSettings>() == 428);
};
