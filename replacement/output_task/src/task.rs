use core::cell::Cell;

use crate::{selection::Selection, stock::{self, Completion, Panel, Received}};

pub mod operation {
    pub const SWITCH: u16 = 0x3800;
    pub const PANEL_READY: u16 = 0x3802;
    pub const FORMATTED: u16 = 0x3803;
    pub const REPLY: u16 = 0x3804;
    pub const COMMIT: u16 = 0x3805;
    pub const COMMITTED: u16 = 0x3806;
}

#[derive(Clone, Copy)]
#[repr(u32)]
pub enum Waiting { Nothing, PanelOff, Formatter, PanelOn, Commit }

/// All of the task's memory. Zero bytes are its state before the start.
#[repr(C)]
pub struct State {
    pub received: Received,
    pub waiting: Cell<Waiting>,
    /// Whether the panel comes on at the end of the running switch.
    shows: Cell<bool>,
    completion: Cell<Option<Completion>>,
    /// The six words of a request, and the seventh that the formatter reads: 0, as in stock.
    requested: [Cell<u32>; 7],
    committed: Cell<u32>,
    pub selection: Selection,
}

pub fn turn(state: &'static State) {
    stock::receive(&state.received);
    let word = |index: usize| state.received.words[index].get();
    let operation = state.received.operation.get();
    if operation == operation::REPLY { stock::reply(word(0)); }
    match (state.waiting.get(), operation) {
        (Waiting::Nothing, operation::SWITCH) => {
            for (kept, received) in state.requested.iter().zip(&state.received.words[..6]) { kept.set(received.get()); }
            state.completion.set(state.received.completion.get());
            begin(state, word(7));
        }
        (Waiting::PanelOff, operation::PANEL_READY) => {
            state.waiting.set(Waiting::Formatter);
            stock::format(&state.requested);
        }
        (Waiting::Formatter, operation::FORMATTED) if state.shows.get() => show(state),
        (Waiting::Formatter, operation::FORMATTED) | (Waiting::PanelOn, operation::PANEL_READY) => finish(state, 0),
        (Waiting::Nothing, operation::COMMIT) => {
            state.completion.set(stock::completion(word(1)));
            state.committed.set(word(0));
            state.waiting.set(Waiting::Commit);
            stock::submit();
        }
        (Waiting::Commit, operation::COMMITTED) => finish(state, stock::commit(state.committed.get())),
        _ => {}
    }
}

/// Kind 1 leaves the panel off, 2 only turns it on, every other one does both around the change.
fn begin(state: &State, kind: u32) {
    let [_, _, route, enabled, scan, last, _] = state.requested.each_ref().map(Cell::get);
    if kind == 2 { return show(state); }
    state.shows.set(kind != 1);
    state.waiting.set(Waiting::PanelOff);
    stock::set_scan(scan);
    stock::set_last(last);
    stock::enable(enabled == 1);
    stock::set_route(if route == 2 { 2 } else { 1 });
    stock::switch_panel(Panel::Off);
}

fn show(state: &State) {
    state.waiting.set(Waiting::PanelOn);
    stock::switch_panel(Panel::On);
}

fn finish(state: &State, result: i32) {
    if let Some(completion) = state.completion.get() { completion(result); }
    state.completion.set(None);
    state.waiting.set(Waiting::Nothing);
}
