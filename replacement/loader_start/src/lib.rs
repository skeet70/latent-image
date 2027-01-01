//! Both loaders' starts in owned code: from the boot record's hand-over to the first dispatch (stock `0x40020` and
//! `0x409ac` on core 0, `0xd0020` and `0xd09ac` on core 1).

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
use page::Step;
use startup::layout::{GuestAddress, Task, TaskDefinition, TaskSlot};
use startup::{shared, CodeAddress, Machine, Phase, PhaseRoutine, Startup, DISPATCH_CODE};

pub const DOORBELL_LINE: i32 = 120;
/// The only task phase 1 creates. It starts all others.
const FIRST_TASK: TaskSlot = match TaskSlot::new(104) {
    Some(slot) => slot,
    None => panic!(),
};

/// One loader's words beside those of [`Startup`].
#[derive(Clone, Copy)]
pub struct Loader {
    pub startup: Startup,
    pub controller: Controller,
    pub doorbell_handler: CodeAddress,
    /// Called with an exception's kind and pc by the fault dispatcher.
    pub exception_hook: GuestAddress,
    /// The start page's step word of the core that runs this loader.
    pub step: GuestAddress,
}

/// The parts of the start that are not memory accesses or calls of kernel routines.
pub trait Board: Machine + irq::Backend {
    /// Gives the executing core access to the floating-point unit and leaves the unit off, for the lazy switch.
    fn allow_floating_point(&self);
    /// Paints the interrupt stack and leaves SYS mode, whose stack is part of it, a stack pointer that faults.
    fn claim_interrupt_stack(&self);
    fn dispatch(&self, reason: u32) -> !;
}

pub trait PrimaryBoard: Board + meeting::Lamp {
    fn darken_lamp(&self);
    /// Blinks code 6, or 7 once core 1 has faulted, until the POWER switch stays off.
    fn report_missing_peer(&self) -> !;
    /// Blinks code 8 until the POWER switch stays off.
    fn report_missing_first_task(&self) -> !;
}

#[inline(always)]
fn begin<B: Board>(board: &B, loader: &Loader, step: Step) {
    board.store(loader.step, step as u32);
}

/// Line 120, the other core's doorbell.
#[inline(always)]
fn connect_doorbell<B: Board>(board: &B, loader: &Loader) {
    let table = loader.controller.table;
    let entry = table.base().offset(DOORBELL_LINE as u32 * irq::ENTRY_SIZE);
    board.store_word(entry, loader.doorbell_handler.0);
    board.store_word(entry.offset(0x08), 0);
    let _ = irq::enable_raw(board, table, DOORBELL_LINE);
}

#[inline(always)]
fn prepare<B: Board>(board: &B, loader: &Loader) {
    begin(board, loader, Step::Publish);
    board.claim_interrupt_stack();
    board.publish_interfaces();
    board.call(loader.startup.routines.syslog_initialize, [0; 3]);
    begin(board, loader, Step::Controller);
    // Task services refuse to wait until the first dispatch.
    board.store(loader.startup.words.handler_context, 1);
    controller::initialize(board, loader.controller);
    board.allow_floating_point();
    connect_doorbell(board, loader);
}

#[inline(always)]
fn create_objects<B: Board>(board: &B, loader: &Loader) {
    let startup = &loader.startup;
    begin(board, loader, Step::Objects);
    startup::configure_core(board, startup);
    board.call(startup.routines.initialize_timers, [0; 3]);
    startup::initialize_objects(board, startup);
    begin(board, loader, Step::Meeting);
}

#[inline(always)]
fn run<B: Board>(board: &B, loader: &Loader, phase: PhaseRoutine) -> ! {
    let startup = &loader.startup;
    let hook = board.phase(phase, Phase::Diagnostic);
    board.store(loader.exception_hook, hook);
    begin(board, loader, Step::Autostart);
    startup::autostart_tasks(board, startup);
    board.call(startup.routines.initialize_cyclics, [0; 3]);
    board.call(startup.routines.syslog_initialize, [1, 0, 0]);
    begin(board, loader, Step::Dispatch);
    board.store(startup.started, 1);
    board.dispatch(DISPATCH_CODE)
}

#[inline(always)]
pub fn start_primary<B: PrimaryBoard>(board: &B, loader: &Loader, phase: PhaseRoutine) -> ! {
    let startup = &loader.startup;
    board.call(startup.routines.zero_words, [shared::SYSLOG_AREA.0, shared::SYSLOG_AREA_BYTES, 0]);
    prepare(board, loader);
    begin(board, loader, Step::Setup);
    board.phase(phase, Phase::Setup);
    begin(board, loader, Step::ReleasePeer);
    meeting::open(board);
    create_objects(board, loader);
    if meeting::meet(board).is_err() {
        begin(board, loader, Step::PeerMissing);
        meeting::take_lamp(board);
        board.report_missing_peer();
    }
    begin(board, loader, Step::Contexts);
    startup::initialize_owner_contexts(board, startup);
    begin(board, loader, Step::Tick);
    board.darken_lamp();
    startup::start_tick_timer(board, startup);
    begin(board, loader, Step::FirstTasks);
    board.phase(phase, Phase::Root);
    if board.load(startup.words.task_definition(FIRST_TASK).exists()) != 1 {
        begin(board, loader, Step::FirstTaskMissing);
        meeting::take_lamp_after_tick(board);
        board.report_missing_first_task();
    }
    board.phase(phase, Phase::Idle);
    run(board, loader, phase)
}

/// Core 1 touches no device before core 0 releases it, and reports no timeout.
#[inline(always)]
pub fn start_peer<B: Board>(board: &B, loader: &Loader, phase: PhaseRoutine) -> ! {
    let startup = &loader.startup;
    begin(board, loader, Step::AwaitRelease);
    meeting::await_word(board, shared::CORE1_RELEASE, 1);
    prepare(board, loader);
    begin(board, loader, Step::AwaitOpening);
    meeting::await_word(board, meeting::OPEN, meeting::KEY);
    create_objects(board, loader);
    meeting::arrive(board);
    begin(board, loader, Step::Contexts);
    startup::initialize_owner_contexts(board, startup);
    begin(board, loader, Step::Tick);
    startup::start_tick_timer(board, startup);
    begin(board, loader, Step::FirstTasks);
    board.phase(phase, Phase::PeerTasks);
    run(board, loader, phase)
}

/// Stock `0xdbdfc`: the executing core's config record names the cyclic controls, their count and the expiry routine.
#[inline(always)]
pub fn configure_cyclics<M: Machine>(machine: &M, startup: &Startup, expire: CodeAddress) {
    let config = GuestAddress(machine.load(startup.config_pointer));
    machine.store(config.offset(0x6c), expire.0);
    machine.store(config.offset(0x60), startup.words.cyclic_controls.0);
    machine.store(config.offset(0x64), machine.load(startup.cyclic_count().0));
}

/// Stock `0xd3d8c`: the task is dormant at its first priority, with nothing pending.
#[inline(always)]
pub fn reset_task<M: Machine>(machine: &M, task: Task) {
    const WAKEUP_QUEUED: u8 = 2;
    const EXCEPTION_ENABLED: u8 = 4;
    let definition = TaskDefinition(GuestAddress(machine.load(task.definition())));
    machine.store_byte(task.priority(), machine.load(definition.priority()) as u8);
    machine.store_byte(task.state(), 0);
    machine.store_byte(task.flags(), machine.load_byte(task.flags()) & !(WAKEUP_QUEUED | EXCEPTION_ENABLED));
    machine.store(task.exception_pattern(), 0);
    machine.store(task.priority_change_pending(), 0);
    machine.store(task.terminate_pending(), 0);
    machine.store(task.cancel_pending(), 0);
}
