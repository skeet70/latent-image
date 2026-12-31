use crate::pins::{Owner, Pin, Store};
use core::num::NonZeroU32;

pub type Callback = NonZeroU32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wanted {
    On,
    /// Without letting the reset go, for the cleaning.
    OnInReset,
    Off,
}
/// `told` hear of a switch to on when the readout may begin and at its end, of the others at the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request { pub wanted: Wanted, pub told: [Option<Callback>; 2] }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase { Off, SwitchingOn, On, SwitchingOff }

/// The steps that wait for one another, each list by its first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List { On, OnInReset, Off }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step { MainOn, SecondOn, LetGo, TellBegin, EndOn, EndOnInReset, Reset, LinkOff, SecondOff, MainOff, EndOff }

/// What the switches showed, read over USB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Telemetry {
    pub switched_on: u16,
    /// Requests in the middle of a switch.
    pub waited: u16,
    /// Lists that stock's timer had no place for.
    pub refused: u16,
    /// Switches to on without a clock.
    pub without_clock: u16,
    /// Requests that found the main supply's pin low while it was on, and high while it was off.
    pub low_while_on: u16,
    pub high_while_off: u16,
}
#[derive(Debug)]
#[repr(C)]
pub struct State { pub telemetry: Telemetry, phase: Phase, clocked: bool, told: [Option<Callback>; 2], waiting: Option<Request> }
impl State {
    pub const fn new() -> Self {
        Self {
            telemetry: Telemetry { switched_on: 0, waited: 0, refused: 0, without_clock: 0, low_while_on: 0, high_while_off: 0 },
            phase: Phase::Off, clocked: false, told: [None; 2], waiting: None,
        }
    }
    const fn settled(&self) -> bool { matches!(self.phase, Phase::Off | Phase::On) }
}
fn count(counter: &mut u16) { *counter = counter.saturating_add(1); }

pub trait Board {
    fn exclusively<T>(&mut self, act: impl FnOnce(&mut State) -> T) -> T;
    fn store(&mut self, stores: &'static [Store]);
    fn inputs(&mut self, pin: Pin) -> u32;
    /// Whether the clock runs.
    fn start_clock(&mut self) -> bool;
    fn stop_clock(&mut self);
    /// Whether the list will run.
    fn run(&mut self, list: List) -> bool;
    fn tell(&mut self, callback: Callback);
}

/// Switches the sensor, after the switch that runs. Of several requests that wait the last one counts.
#[inline(never)]
pub fn request(board: &mut impl Board, request: Request) {
    let high = Pin::MAIN.reads_high(board.inputs(Pin::MAIN));
    board.exclusively(|state| {
        match (state.phase, high) {
            (Phase::On, false) => count(&mut state.telemetry.low_while_on),
            (Phase::Off, true) => count(&mut state.telemetry.high_while_off),
            _ => {}
        }
        if !state.settled() { count(&mut state.telemetry.waited); }
        state.waiting = Some(request);
    });
    advance(board);
}
/// Whether the sensor will be on when what runs and what waits has ended.
#[inline(never)]
pub fn is_on(board: &mut impl Board) -> bool {
    board.exclusively(|state| state.waiting.map_or(matches!(state.phase, Phase::SwitchingOn | Phase::On), |request| request.wanted != Wanted::Off))
}

/// Begins what waits, unless a switch runs.
#[inline(never)]
fn advance(board: &mut impl Board) {
    let Some((request, before, clocked)) = board.exclusively(|state| {
        if !state.settled() { return None; }
        let (request, before) = (state.waiting.take()?, state.phase);
        if (request.wanted == Wanted::Off) != (before == Phase::Off) {
            (state.phase, state.told) = (if before == Phase::Off { Phase::SwitchingOn } else { Phase::SwitchingOff }, request.told);
        }
        Some((request, before, state.clocked))
    }) else { return };
    let (list, there) = match request.wanted {
        Wanted::On => (List::On, Phase::On),
        Wanted::OnInReset => (List::OnInReset, Phase::On),
        Wanted::Off => (List::Off, Phase::Off),
    };
    if before != there { return run(board, list, before); }
    // The list that switches a sensor without a clock off found no place.
    if there == Phase::On && !clocked { return; }
    // It is so already. Stock tells the end of a switch to off first, and off has one callback, which comes first.
    for callback in request.told.into_iter().flatten() { board.tell(callback); }
}
#[inline(never)]
fn run(board: &mut impl Board, list: List, before: Phase) {
    if board.run(list) { return; }
    board.exclusively(|state| {
        state.phase = before;
        count(&mut state.telemetry.refused);
    });
}

const MAIN_ON: [Store; 8] = {
    let [first, second] = Pin::CLOCKS;
    [ Pin::UNKNOWN.drive(false), Pin::MAIN.drive(true), first.give_to(Owner::Port), second.give_to(Owner::Port), first.drive(true), second.drive(true)
    , first.give_to(Owner::ImageUnit), second.give_to(Owner::ImageUnit) ]
};
const LINK_OFF: [Store; 12] = {
    let ([first, second], [a, b, c, d]) = (Pin::CLOCKS, Pin::LINK);
    [ first.give_to(Owner::Port), second.give_to(Owner::Port), a.give_to(Owner::Port), b.give_to(Owner::Port), c.give_to(Owner::Port), d.give_to(Owner::Port)
    , second.drive(false), first.drive(false), a.drive(false), b.drive(false), c.drive(false), d.drive(false) ]
};

/// The waits before the steps are the lists' own. A sensor without a clock gets no further than its main supply, and goes off
/// again when the list has ended. Nobody hears of it.
#[inline(never)]
pub fn step(board: &mut impl Board, step: Step) {
    let clocked = board.exclusively(|state| state.clocked);
    match step {
        Step::MainOn => {
            board.store(&MAIN_ON);
            let clocked = board.start_clock();
            board.exclusively(|state| {
                state.clocked = clocked;
                count(if clocked { &mut state.telemetry.switched_on } else { &mut state.telemetry.without_clock });
            });
        }
        Step::SecondOn | Step::LetGo | Step::TellBegin if !clocked => {}
        Step::SecondOn => board.store(const { &[Pin::SECOND.drive(true)] }),
        Step::LetGo => board.store(const { &[Pin::RESET.drive(true)] }),
        Step::TellBegin => tell(board, 0),
        Step::EndOn | Step::EndOnInReset if !clocked => {
            board.exclusively(|state| (state.phase, state.told[0]) = (Phase::SwitchingOff, None));
            run(board, List::Off, Phase::On);
        }
        Step::EndOn => end(board, Phase::On, 1),
        Step::EndOnInReset => end(board, Phase::On, 0),
        Step::Reset => board.store(const { &[Pin::RESET.drive(false)] }),
        Step::LinkOff => {
            board.store(&LINK_OFF);
            board.stop_clock();
        }
        Step::SecondOff => board.store(const { &[Pin::SECOND.drive(false)] }),
        Step::MainOff => board.store(const { &[Pin::MAIN.drive(false)] }),
        Step::EndOff => end(board, Phase::Off, 0),
    }
}
fn tell(board: &mut impl Board, which: usize) {
    if let Some(callback) = board.exclusively(|state| state.told.get(which).copied().flatten()) { board.tell(callback); }
}
#[inline(never)]
fn end(board: &mut impl Board, phase: Phase, last: usize) {
    let callback = board.exclusively(|state| {
        state.phase = phase;
        state.told.get(last).copied().flatten()
    });
    if let Some(callback) = callback { board.tell(callback); }
    advance(board);
}
