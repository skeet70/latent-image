//! Loader A's start in owned code: from the boot record's hand-over to the first dispatch (stock `0x40020`, `0x409ac`).

#![cfg_attr(not(test), no_std)]
#![cfg_attr(not(test), allow(dead_code))]

#[path = "../../rtos_kernel_init/src/lib.rs"]
#[cfg_attr(test, allow(dead_code))]
pub mod startup;
#[path = "../../rtos_irq_control/src/lib.rs"]
#[cfg_attr(test, allow(dead_code))]
pub mod irq;

pub mod meeting;
pub mod page;

#[cfg(all(not(test), target_arch = "arm"))]
mod target;

#[cfg(test)]
mod start_tests;

use irq::controller::{self, Controller};
use irq::{Handler, Table};
use page::{Step, PRIMARY_STEP};
use startup::layout::GuestAddress;
use startup::{shared, Machine, Phase, PhaseRoutine, Startup, DISPATCH_CODE};

/// The empty handler, whose address marks a line without a handler.
pub const UNHANDLED: u32 = 0x4_2840;
pub const CONTROLLER: Controller = Controller {
    table: Table::new(irq::layout::GuestAddress(0x4005_38fc), Handler::from_static(UNHANDLED)),
    active: irq::layout::GuestAddress(0x4005_4500),
    unhandled: irq::layout::GuestAddress(0x4005_44fc),
};

/// Called with an exception's kind and pc by the fault dispatcher.
pub const EXCEPTION_HOOK: GuestAddress = GuestAddress(0x4004_f114);
pub const DOORBELL_LINE: i32 = 120;
pub const DOORBELL_HANDLER: u32 = 0x4_0b00;

/// The parts of the start that are not memory accesses or calls of kernel routines.
pub trait Board: Machine + irq::Backend + meeting::Lamp {
    /// Gives the executing core access to the floating-point unit and leaves the unit off, for the lazy switch.
    fn allow_floating_point(&self);
    fn darken_lamp(&self);
    /// Blinks code 6, or 7 once core 1 has faulted, until the POWER switch stays off.
    fn report_missing_peer(&self) -> !;
    fn dispatch(&self, reason: u32) -> !;
}

#[inline(always)]
fn begin<B: Board>(board: &B, step: Step) {
    board.store(PRIMARY_STEP, step as u32);
}

/// Line 120, the other core's doorbell.
#[inline(always)]
fn connect_doorbell<B: Board>(board: &B) {
    let entry = CONTROLLER.table.base().offset(DOORBELL_LINE as u32 * irq::ENTRY_SIZE);
    board.store_word(entry, DOORBELL_HANDLER);
    board.store_word(entry.offset(0x08), 0);
    let _ = irq::enable_raw(board, CONTROLLER.table, DOORBELL_LINE);
}

#[inline(always)]
pub fn start<B: Board>(board: &B, startup: &Startup, phase: PhaseRoutine) -> ! {
    let routines = &startup.routines;
    begin(board, Step::Publish);
    board.call(routines.zero_words, [shared::SYSLOG_AREA.0, shared::SYSLOG_AREA_BYTES, 0]);
    board.publish_interfaces();
    board.call(routines.syslog_initialize, [0; 3]);
    begin(board, Step::Controller);
    // Task services refuse to wait until the first dispatch.
    board.store(startup.words.handler_context, 1);
    controller::initialize(board, CONTROLLER);
    board.allow_floating_point();
    connect_doorbell(board);
    begin(board, Step::Setup);
    board.phase(phase, Phase::Setup);
    begin(board, Step::ReleasePeer);
    meeting::open(board);
    begin(board, Step::Objects);
    startup::configure_core(board, startup);
    board.call(routines.initialize_timers, [0; 3]);
    startup::initialize_objects(board, startup);
    begin(board, Step::Meeting);
    if meeting::meet(board).is_err() {
        meeting::take_lamp(board);
        board.report_missing_peer();
    }
    begin(board, Step::Contexts);
    startup::initialize_owner_contexts(board, startup);
    begin(board, Step::Tick);
    board.darken_lamp();
    startup::start_tick_timer(board, startup);
    begin(board, Step::FirstTasks);
    board.phase(phase, Phase::Root);
    board.phase(phase, Phase::Idle);
    let hook = board.phase(phase, Phase::Diagnostic);
    board.store(EXCEPTION_HOOK, hook);
    begin(board, Step::Autostart);
    startup::autostart_tasks(board, startup);
    board.call(routines.initialize_cyclics, [0; 3]);
    board.call(routines.syslog_initialize, [1, 0, 0]);
    begin(board, Step::Dispatch);
    board.store(startup.started, 1);
    board.dispatch(DISPATCH_CODE)
}
