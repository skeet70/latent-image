//! `targets` beside stock's search, exposure lines and profile tables.

use crate::{settings::Setting, stock::Levels, targets::{self, Answer, Bounds, Cell, CellNumber, Choice, Each, Exposure, Line, LineRange, Mode, OnLine, Outside, Place, Placed, Program, Readout, Request, Search, Selection, Settled, Settling, Shots, Split, Step, Window}};
use core::{mem::transmute, ptr::read_volatile};

extern "C" {
    fn xm1_stock_cell_number(cell: *const Cell) -> CellNumber;
    fn xm1_stock_cell_level(cell: *const Cell) -> i32;
    fn xm1_stock_number_level(number: CellNumber) -> i32;
    fn xm1_stock_cell_setting(number: CellNumber) -> u32;
    fn xm1_stock_readout_level(readout: Readout) -> i32;
    fn xm1_stock_step_level(step: Step, lens: u32) -> i32;
    fn xm1_stock_profile_level(profile: u32) -> i32;
    fn xm1_stock_has_line(movie: u32, mode: Mode, offset: i32) -> u32;
    fn xm1_stock_limits(program: *const Program, selection: *const Selection, shots: *const Shots, place: *mut Place);
    fn xm1_stock_is_past(asked: u32, kind: u32, program: *const Program, level: i32, first: i32, second: i32, third: i32, fourth: i32, range: u32, row: i32, bounds: *mut Bounds) -> u32;
    fn xm1_stock_search(search: *mut Search) -> u8;
    fn xm1_stock_excess(mode: Mode, lens: u32, mark: i32, time: i32, step: Step, floor: i32) -> i32;
    fn xm1_stock_follows_past(movie: u32, mode: Mode, variant: u32, first: u32, steps: u32, extra: u32) -> u32;
    fn xm1_stock_sensor_choice(_0: u32, _1: u32, _2: u32, _3: u32, _4: u32, movie: u32, _6: u32, kind: u32, _8: u32, source: u32, _10: u32) -> u32;
    fn xm1_stock_line(choice: *const Choice, line: *mut Line);
    fn xm1_stock_line_kind(line: Line) -> u32;
    fn xm1_stock_line_level(line: Line) -> i32;
    fn xm1_stock_line_setting(line: Line) -> Setting;
    fn xm1_stock_line_range(range: *mut LineRange, line: Line, number: u32);
    fn xm1_stock_nearest_step(line: Line, lens: u32) -> Step;
    fn xm1_stock_farthest_step(line: Line, lens: u32) -> Step;
    fn xm1_stock_window(line: Line, target: i32, step: Step, lens: u32, window: *mut Window);
    fn xm1_stock_highest_step(nearest: Step) -> Step;
    fn xm1_stock_neighbours(line: Line, step: Step, same: Step, nearest: Step, farthest: Step, lens: u32, below: *mut i16, above: *mut i16);
    fn xm1_stock_least_level(line: Line, percent: i32, lens: u32) -> i32;
    fn xm1_stock_placed(line: Line, level: i32, step: Step, base: i32, _4: u32, lens: u32, _6: u32, placed: *mut i16, gain: *mut i16, time: *mut i16);
    fn xm1_stock_split(line: Line, level: i32, gain: i32, first: *mut i16, second: *mut i16);
    fn xm1_stock_line_readout(option: u32, window: u32, line: Line) -> Readout;
    fn xm1_stock_asked_range(source: u32, line: Line, range: u32, _3: u32) -> u32;
    fn xm1_stock_settle(line: Line, step: Step, near: Step, compensated: *mut i16, gain: *mut i16, part: *mut i16, time: i32, kind: u32, _8: u32, _9: u32, _10: u32, lens: u32, _12: u32, source: u32, _14: u32, percent: *mut u16, selector: *mut u8) -> Readout;
    fn xm1_stock_is_second_group(mode: Mode) -> u32;
    fn xm1_stock_compensation(step: Step, lens: u32) -> i32;
    fn xm1_stock_forced(step: *mut u8, time: *mut i16, gain: *mut i16);
    fn xm1_stock_forced_readout(gain: i32) -> Readout;
    fn xm1_stock_trace(word: u32);
}

impl targets::Stock for Levels {
    fn number(&self, cell: Cell) -> CellNumber { unsafe { xm1_stock_cell_number(&cell) } }
    fn row_level(&self, cell: Cell) -> i16 { unsafe { xm1_stock_cell_level(&cell) as i16 } }
    fn number_level(&self, number: CellNumber) -> i16 { unsafe { xm1_stock_number_level(number) as i16 } }
    fn setting_of(&self, number: CellNumber) -> u32 { unsafe { xm1_stock_cell_setting(number) } }
    fn readout_level(&self, readout: Readout) -> i16 { unsafe { xm1_stock_readout_level(readout) as i16 } }
    fn step_level(&self, step: Step, lens: u32) -> i16 { unsafe { xm1_stock_step_level(step, lens) as i16 } }
    fn profile_level(&self, profile: u32) -> i16 { unsafe { xm1_stock_profile_level(profile) as i16 } }
    fn has_line(&self, program: &Program) -> bool { unsafe { xm1_stock_has_line(program.movie, program.mode, i32::from(program.offset)) == 1 } }
    fn limits(&self, program: &Program, selection: &Selection, shots: &Shots, place: &mut Place) { unsafe { xm1_stock_limits(program, selection, shots, place) } }
    fn is_past(&self, program: &Program, selection: &Selection, bounds: &mut Bounds) -> u32 {
        let [first, second] = selection._04.map(|level| i32::from(level as i16));
        let [_, third, fourth, ..] = selection._0a.map(|level| i32::from(level as i16));
        unsafe { xm1_stock_is_past(selection.asked, selection._00, program, i32::from(selection.level), first, second, third, fourth, selection.range, i32::from(selection.row_level), bounds) }
    }
    fn search(&self, search: &mut Search) -> Outside { Outside(u32::from(unsafe { xm1_stock_search(search) })) }
    fn excess(&self, search: &Search, exposure: &Exposure, floor: i16) -> i16 { unsafe { xm1_stock_excess(search.mode, search.lens, i32::from(search.mark), i32::from(exposure.time), exposure.step, i32::from(floor)) as i16 } }
    fn follows_past(&self, movie: u32, mode: Mode, variant: u16, search: &Search, extra: u32) -> bool { unsafe { xm1_stock_follows_past(movie, mode, u32::from(variant), search._14, search.steps, extra) != 0 } }
    fn sensor_choice(&self, program: &Program) -> u32 {
        let [_14, _18] = program._14;
        unsafe { xm1_stock_sensor_choice(_14, 0, _18, program._54, program._78, program.movie, program._90, 0x15, program.follows, program.source, program._88) }
    }
    fn line(&self, choice: &Choice) -> Line {
        let mut line = Line(0);
        unsafe { xm1_stock_line(choice, &mut line) };
        line
    }
    fn line_kind(&self, line: Line) -> u32 { unsafe { xm1_stock_line_kind(line) } }
    fn line_level(&self, line: Line) -> i16 { unsafe { xm1_stock_line_level(line) as i16 } }
    fn line_setting(&self, line: Line) -> Setting { unsafe { xm1_stock_line_setting(line) } }
    fn line_range(&self, line: Line, range: u8) -> LineRange {
        let mut held = LineRange { low: Setting(0), high: Setting(0), option: 0, time: 0, _0e: 0 };
        unsafe { xm1_stock_line_range(&mut held, line, u32::from(range)) };
        held
    }
    fn line_steps(&self, line: Line, lens: u32) -> [Step; 2] { unsafe { [xm1_stock_nearest_step(line, lens), xm1_stock_farthest_step(line, lens)] } }
    fn window(&self, line: Line, target: i16, step: Step, lens: u32) -> Window {
        let mut window = Window { base: 0, below: 0, _04: [0; 3], gain: 0, option: 0, _0d: [0; 3] };
        unsafe { xm1_stock_window(line, i32::from(target), step, lens, &mut window) };
        window
    }
    fn highest_step(&self, nearest: Step) -> Step { unsafe { xm1_stock_highest_step(nearest) } }
    fn neighbours(&self, line: Line, step: Step, [nearest, farthest]: [Step; 2], lens: u32) -> [i16; 2] {
        let (mut below, mut above) = (0, 0);
        unsafe { xm1_stock_neighbours(line, step, step, nearest, farthest, lens, &mut below, &mut above) };
        [below, above]
    }
    fn least_level(&self, line: Line, lens: u32) -> i16 { unsafe { xm1_stock_least_level(line, 0, lens) as i16 } }
    fn placed(&self, line: Line, level: i16, step: Step, lens: u32) -> Placed {
        let mut placed = Placed { level: 0, gain: 0, time: 0 };
        unsafe { xm1_stock_placed(line, i32::from(level), step, xm1_stock_step_level(step, lens), 0, lens, 0, &mut placed.level, &mut placed.gain, &mut placed.time) };
        placed
    }
    fn split(&self, line: Line, level: i16, gain: i16) -> Split {
        let mut split = Split { first: 0, second: 0 };
        unsafe { xm1_stock_split(line, i32::from(level), i32::from(gain), &mut split.first, &mut split.second) };
        split
    }
    fn readout(&self, option: u32, window: u8, line: Line) -> Readout { unsafe { xm1_stock_line_readout(option, u32::from(window), line) } }
    fn asked_range(&self, source: u32, line: Line, range: u8) -> u8 { unsafe { xm1_stock_asked_range(source, line, u32::from(range), 0) as u8 } }
    fn settle(&self, line: Line, settling: &Settling) -> Settled {
        let mut settled = Settled { readout: Readout(0), compensated: settling.compensated, gain: settling.gain, part: 0, time: 0, selector: 0 };
        settled.readout = unsafe {
            xm1_stock_settle(line, settling.step, settling.near, &mut settled.compensated, &mut settled.gain, &mut settled.part, i32::from(settling.time), settling.kind, 0, 0, 0, settling.lens, 0, settling.source, 0, &mut settled.time, &mut settled.selector)
        };
        settled
    }
    fn is_second_group(&self, mode: Mode) -> bool { unsafe { xm1_stock_is_second_group(mode) != 0 } }
    fn compensation(&self, step: Step, lens: u32) -> i16 { unsafe { xm1_stock_compensation(step, lens) as i16 } }
    fn forced(&self) -> (Step, i16, i16, Readout) {
        let (mut step, mut time, mut gain) = (0, 0, 0);
        unsafe { xm1_stock_forced(&mut step, &mut time, &mut gain) };
        (Step(u32::from(step)), time, gain, unsafe { xm1_stock_forced_readout(i32::from(gain)) })
    }
    fn each(&self, shots: &Shots, shot: usize) -> Each {
        let shot = shot as u32;
        unsafe { Each { word: read_volatile((shots.each + 4 * shot) as *const u32), half: read_volatile((shots.each + 2 * shot) as *const i16) } }
    }
    fn trace(&self, word: u32) { unsafe { xm1_stock_trace(word) } }
}

/// Where the calculation task keeps a message's callback, request and answer.
const PAYLOAD: u32 = 0x16c_2380;

/// Stock's handler `0xf49668`.
#[no_mangle]
pub unsafe extern "C" fn xm1_targets_message() {
    let [callback, request, answer] = [0, 4, 8].map(|at| unsafe { read_volatile((PAYLOAD + at) as *const u32) });
    unsafe { xm1_targets(callback, &*(request as *const Request), &mut *(answer as *mut Answer)) }
}

/// `0xf66e3c`, also of live view.
#[no_mangle]
pub unsafe extern "C" fn xm1_targets(callback: u32, request: &Request, answer: &mut Answer) {
    targets::expose(request, answer, &Levels);
    if callback != 0 { unsafe { transmute::<usize, extern "C" fn(*mut Answer)>(callback as usize)(answer) }; }
}

/// `0xf5f734`, also of live view, like the functions after it.
#[no_mangle]
pub unsafe extern "C" fn xm1_targets_response(cell: &Cell, alternate: u32, amount: u32, metering: u32) -> i32 { i32::from(targets::response(*cell, alternate != 0, amount as u16, metering, &Levels)) }

/// `0xf5f86c`.
#[no_mangle]
pub unsafe extern "C" fn xm1_targets_offset(cell: &Cell, alternate: u32, enabled: u32) -> i32 { i32::from(targets::offset(*cell, alternate != 0, enabled != 0, &Levels)) }

/// `0xf788dc`.
#[no_mangle]
pub unsafe extern "C" fn xm1_targets_halved(line: Line, level: i32, first: &mut i16, second: &mut i16) {
    let halves = targets::halved(line, level as i16, &Levels);
    (*first, *second) = (halves.first, halves.second);
}

/// `0xf79178`.
#[no_mangle]
pub unsafe extern "C" fn xm1_targets_past_line(mode: Mode, line: Line, lens: u32, step: Step, level: i32) -> u32 { targets::past_line(mode, line, lens, step, level as i16, &Levels).0 }

/// `0xf79a6c`.
#[no_mangle]
pub unsafe extern "C" fn xm1_targets_at_step(line: Line, before: i32, lens: u32, level: i32, sensitivity: i32, step: Step, on: &mut OnLine) { targets::at_step(line, before as i16, lens, level as i16, sensitivity as i16, step, on, &Levels); }

/// `0xf79e48`.
#[no_mangle]
pub unsafe extern "C" fn xm1_targets_along(line: Line, before: i32, lens: u32, level: i32, sensitivity: i32, on: &mut OnLine) { targets::along(line, before as i16, lens, level as i16, sensitivity as i16, on, &Levels); }
