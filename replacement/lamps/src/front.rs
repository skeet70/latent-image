//! The light at the front, on pin 1.7: the pin itself at full brightness, else timer output 36.

/// Items of the configuration.
mod item {
    pub(super) const LIMITS: u32 = 0x2ba;
    pub(super) const WARM: u32 = 0x2bb;
    pub(super) const HOT: u32 = 0x2bc;
    pub(super) const WARM_LEVEL: u32 = 0x2bd;
    pub(super) const HOT_LEVEL: u32 = 0x2be;
    pub(super) const FREQUENCY: u32 = 0x2bf;
}

const FULL: u8 = 100;
const LEVELS: u32 = 255;

/// In microseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pulse {
    pub(crate) period: u32,
    pub(crate) dark: u32,
}

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct Front {
    pub(crate) lit: u32,
    /// Written by stock's `0xd986b8`, read by nobody.
    unread: u32,
    pub(crate) percent: u8,
}

pub(crate) trait Board {
    fn configuration(&mut self, item: u32) -> u8;
    fn has_temperature_reader(&mut self) -> bool;
    fn temperature(&mut self) -> Option<i8>;
    fn drive_pin(&mut self, lit: bool);
    fn start_pulse(&mut self, pulse: Pulse) -> bool;
    fn stop_pulse(&mut self) -> bool;
    fn release_pulse(&mut self);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NoTemperatureReader;

fn limit(board: &mut impl Board, level: u8) -> u8 {
    if board.configuration(item::LIMITS) == 0 { return level; }
    let Some(temperature) = board.temperature() else { return board.configuration(item::HOT_LEVEL) };
    let temperature = i32::from(temperature);
    let (warm, hot) = (i32::from(board.configuration(item::WARM)), i32::from(board.configuration(item::HOT)));
    if temperature > hot { board.configuration(item::HOT_LEVEL) }
    else if temperature > warm { board.configuration(item::WARM_LEVEL) }
    else { level }
}

pub(crate) fn light(board: &mut impl Board, front: &mut Front, level: u8) -> Result<(), NoTemperatureReader> {
    if !board.has_temperature_reader() { return Err(NoTemperatureReader); }
    let level = u32::from(level.min(limit(board, level)));
    front.percent = (level * u32::from(FULL) / LEVELS) as u8;
    if front.percent == FULL { board.drive_pin(true); }
    else {
        let period = 1_000_000 / u32::from(board.configuration(item::FREQUENCY).max(1));
        if !board.start_pulse(Pulse { period, dark: period - level * period / LEVELS }) { return Ok(()); }
    }
    front.lit = 1;
    Ok(())
}

pub(crate) fn darken(board: &mut impl Board, front: &mut Front) {
    if front.percent == FULL { board.drive_pin(false); }
    else {
        let stopped = board.stop_pulse();
        board.release_pulse();
        if !stopped { return; }
    }
    front.lit = 0;
}
