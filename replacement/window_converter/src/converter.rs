use crate::block::{self, Device, FilterSettings, Refused, SumSettings, Transfer};
use core::num::NonZeroU32;

/// The function that a run's end calls, on the interrupt.
pub type Callback = NonZeroU32;

/// Read over USB.
#[repr(C)]
pub struct Telemetry {
    /// Settings or transfers that the block cannot take.
    refused: u16,
    /// The other user did not give the block back in time.
    kept: u16,
    without_clock: u16,
    /// Something was refused since the last reset, so the block must not start.
    incomplete: bool,
}
impl Telemetry {
    pub const fn new() -> Self { Self { refused: 0, kept: 0, without_clock: 0, incomplete: false } }
}
fn count(counter: &mut u16) { *counter = counter.saturating_add(1); }

/// A kernel service's answer that is not 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failed(pub NonZeroU32);

pub trait Board: Device {
    fn telemetry(&mut self) -> &mut Telemetry;
    /// Waits for the other user, up to a limit.
    fn take(&mut self) -> bool;
    fn give_back(&mut self);
    fn open_clock(&mut self) -> bool;
    fn close_clock(&mut self);
    fn clear_state(&mut self);
    fn write_back_cache(&mut self);
    fn expect_end(&mut self, callback: Callback);
    fn take_callback(&mut self) -> Option<Callback>;
    fn attach(&mut self) -> Result<(), Failed>;
    fn detach(&mut self) -> Result<(), Failed>;
    fn call(&mut self, callback: Callback);
}

/// After the limit it goes on without asking for the clock, as stock does after any other answer of the kernel.
#[inline(never)]
fn acquire(board: &mut impl Board) {
    if !board.take() { count(&mut board.telemetry().kept); }
    else if !board.open_clock() { count(&mut board.telemetry().without_clock); }
}
#[inline(never)]
pub fn release(board: &mut impl Board) {
    board.close_clock();
    board.give_back();
}
pub fn prepare(board: &mut impl Board) {
    acquire(board);
    reset(board);
}
pub fn initialize(board: &mut impl Board) {
    acquire(board);
    board.clear_state();
    reset(board);
}
#[inline(never)]
fn reset(board: &mut impl Board) {
    block::reset(board);
    board.telemetry().incomplete = false;
}

fn noted(board: &mut impl Board, result: Result<(), Refused>) -> Result<(), Refused> {
    if result.is_err() {
        let telemetry = board.telemetry();
        count(&mut telemetry.refused);
        telemetry.incomplete = true;
    }
    result
}
/// A refusal keeps the next run from starting.
#[inline(never)]
pub fn sum(board: &mut impl Board, settings: &SumSettings) {
    let result = block::sum(board, settings);
    let _ = noted(board, result);
}
/// A refusal keeps the next run from starting.
#[inline(never)]
pub fn filter(board: &mut impl Board, settings: &FilterSettings) {
    let result = block::filter(board, settings);
    let _ = noted(board, result);
}
#[inline(never)]
pub fn configure(board: &mut impl Board, transfer: &Transfer) -> Result<(), Refused> {
    let result = block::configure(board, transfer);
    noted(board, result)
}
#[inline(never)]
pub fn begin(board: &mut impl Board, users: [u32; 2]) {
    board.write_back_cache();
    if !board.telemetry().incomplete { block::start(board, users); }
}

/// Why a run did not start.
pub enum NotStarted { Refused, Failed(Failed) }
impl From<Refused> for NotStarted { fn from(_: Refused) -> Self { Self::Refused } }
impl From<Failed> for NotStarted { fn from(failed: Failed) -> Self { Self::Failed(failed) } }

pub fn submit(board: &mut impl Board, transfers: [&Transfer; 2], users: [u32; 2], callback: Option<Callback>) -> Result<(), NotStarted> {
    if let Some(callback) = callback {
        board.expect_end(callback);
        board.attach()?;
    }
    for transfer in transfers { configure(board, transfer)?; }
    begin(board, users);
    Ok(())
}
pub fn complete(board: &mut impl Board) {
    reset(board);
    if let Some(callback) = board.take_callback() { board.call(callback); }
}
pub fn finish(board: &mut impl Board) -> Result<(), Failed> {
    board.take_callback();
    reset(board);
    board.detach()
}
