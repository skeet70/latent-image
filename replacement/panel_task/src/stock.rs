use core::{cell::Cell, mem::transmute, ptr::write_volatile};

use display_scanout::panel_device::SequenceStep;

use crate::{
    block::{Action, Block, Node},
    task,
};

const TASK: u32 = 0x22;
const PRIORITY: u32 = 6;
const STACK_BYTES: u32 = 0xc00;
/// The task's name in stock's data.
const NAME: u32 = 0x78_1e38;
const BLOCK: u32 = 0x96_bd58;
/// The task's argument: the function an error calls.
const ARGUMENT: u32 = 0x8e_208c;
/// The panel's interface: `0x80008000` runs it, `0x80000000` stops it.
const INTERFACE: u32 = 0xfff8_90c0;

/// A refused request; stock's setters answer -30, its services -255.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused;

#[repr(C)]
struct Message { operation: u16, sender: u8, destination: u8, length: u32, payload: u32 }

#[repr(C)]
struct TaskRecord { task: u32, name: u32, priority: u32, stack: u32, entry: extern "C" fn(*const Cell<Option<Action>>) -> !, argument: u32 }

extern "C" {
    fn xm1_stock_queue_create(queue: u32, sizes: *const [u32; 2]) -> i32;
    fn xm1_stock_task_create(record: *const TaskRecord) -> i32;
    fn xm1_stock_current_task() -> u32;
    fn xm1_stock_send(queue: u32, message: *const Message) -> i32;
    fn xm1_stock_receive(queue: u32, message: *const Block, timeout: i32) -> i32;
    fn xm1_stock_wait_flags(flags: u32, seen: *const Cell<u32>, timeout: i32) -> i32;
    fn xm1_stock_set_flags(task: u32, flags: u32) -> i32;
    fn xm1_stock_set_priority(task: u32, priority: u32) -> i32;
    fn xm1_stock_submit(first: *const Node, token: *const Cell<u32>) -> i32;
    fn xm1_stock_configuration(key: u32) -> u8;
    fn xm1_stock_delay(ticks: u32) -> i32;
    fn xm1_stock_timer_start(ticks: u32, repeats: u32, action: Action, token: *const Cell<u32>) -> i32;
    fn xm1_stock_timer_cancel(token: u32) -> i32;
    fn xm1_stock_register_write(register: u32, value: u32) -> i32;
    fn xm1_stock_light(channel: u32, value: u32) -> i32;
    fn xm1_stock_commit_plane(plane: u32) -> i32;
    fn xm1_stock_television_on() -> i32;
    fn xm1_stock_television_off() -> i32;
    fn xm1_stock_audio(enabled: u32) -> i32;
}

/// Task 34's block, whose fields are all cells.
fn block() -> &'static Block { unsafe { &*(BLOCK as *const Block) } }

pub fn address<T>(item: &T) -> u32 { item as *const T as u32 }

fn done(status: i32) -> Result<(), Refused> { if status == 0 { Ok(()) } else { Err(Refused) } }

pub fn post(operation: u16, payload: &[u32]) -> Result<(), Refused> {
    let length = 4 * payload.len() as u32;
    let message = Message { operation, sender: unsafe { xm1_stock_current_task() } as u8, destination: TASK as u8, length, payload: if length == 0 { 0 } else { payload.as_ptr() as u32 } };
    done(unsafe { xm1_stock_send(TASK, &message) })
}

pub fn receive(block: &Block) -> Result<(), Refused> { done(unsafe { xm1_stock_receive(TASK, block, -1) }) }

pub fn wait(flags: u32, seen: &Cell<u32>) -> Result<(), Refused> { done(unsafe { xm1_stock_wait_flags(flags, seen, -1) }) }

pub fn set_flags(flags: u32) -> Result<(), Refused> { done(unsafe { xm1_stock_set_flags(TASK, flags) }) }

pub fn set_priority(priority: u32) { unsafe { xm1_stock_set_priority(TASK, priority) }; }

pub fn submit(first: &Node, token: &Cell<u32>) { unsafe { xm1_stock_submit(first, token) }; }

pub fn configuration(key: u32) -> u8 { unsafe { xm1_stock_configuration(key) } }

pub fn delay(ticks: u32) { unsafe { xm1_stock_delay(ticks) }; }

pub fn start_timer(ticks: u32, token: &Cell<u32>) -> Result<u32, i32> {
    match unsafe { xm1_stock_timer_start(ticks, 1, xm1_panel_ask_refresh, token) } { 0 => Ok(token.get()), status => Err(status) }
}

pub fn cancel_timer(token: u32) { unsafe { xm1_stock_timer_cancel(token) }; }

pub fn write_register(register: u8, value: u16) -> i32 { unsafe { xm1_stock_register_write(register.into(), value.into()) } }

pub fn set_light(value: u32) { unsafe { xm1_stock_light(0, value) }; }

pub fn set_interface(value: u32) { unsafe { write_volatile(INTERFACE as *mut u32, value) }; }

pub fn commit_plane() { unsafe { xm1_stock_commit_plane(0) }; }

pub fn enable_television(enabled: bool) { unsafe { if enabled { xm1_stock_television_on() } else { xm1_stock_television_off() } }; }

pub fn enable_audio(enabled: bool) { unsafe { xm1_stock_audio(enabled.into()) }; }

/// Reports the end of a list.
pub const ARRIVAL: Action = arrive;
extern "C" fn arrive() { task::arrive(block()); }

extern "C" fn nothing() {}

macro_rules! actions {
    ($($step:ident => $action:ident),* $(,)?) => {
        $(extern "C" fn $action() { task::perform(block(), SequenceStep::$step); })*

        /// The function that does `step`, for the operation service.
        pub fn action(step: SequenceStep) -> Action {
            match step {
                $(SequenceStep::$step => $action,)*
                SequenceStep::GraphicEnable | SequenceStep::GraphicDisable | SequenceStep::AudioGateOn | SequenceStep::AudioGateOff | SequenceStep::Noop => nothing,
                SequenceStep::Complete(_) => ARRIVAL,
            }
        }
    };
}

actions! {
    SignalEvent2 => signal_continue,
    SignalEvent4 => signal_step,
    DisablePanel => disable_panel,
    EnableHdmi => enable_hdmi,
    DisableHdmi => disable_hdmi,
    EnableAudio => audio_on,
    DisableAudio => audio_off,
    InitializePanel => initialize_panel,
    StopPanel => stop_panel,
    ProgramLevel => program_level,
}

#[no_mangle]
extern "C" fn xm1_panel_ask_refresh() { task::ask_refresh(block()); }

#[no_mangle]
extern "C" fn xm1_panel_task(argument: *const Cell<Option<Action>>) -> ! {
    task::start(block(), unsafe { (*argument).get() });
    loop { task::turn(block()); }
}

#[no_mangle]
extern "C" fn xm1_panel_create(error: u32) -> i32 {
    unsafe {
        if xm1_stock_queue_create(TASK, &[48, 16]) != 0 { return -255; }
        (*(ARGUMENT as *const Cell<Option<Action>>)).set(transmute::<usize, Option<Action>>(error as usize));
        let record = TaskRecord { task: TASK, name: NAME, priority: PRIORITY, stack: STACK_BYTES, entry: xm1_panel_task, argument: ARGUMENT };
        if xm1_stock_task_create(&record) == 0 { 0 } else { -255 }
    }
}

fn setter(result: Result<(), Refused>) -> i32 { if result.is_ok() { 0 } else { -30 } }

#[no_mangle]
extern "C" fn xm1_panel_request(command: u32, completion: u32) -> i32 {
    match task::request(command, completion) { Ok(()) => 0, Err(Refused) if command > 6 => -30, Err(Refused) => -255 }
}
#[no_mangle]
extern "C" fn xm1_panel_set_source(source: u32) -> i32 { setter(task::set_source(block(), source)) }
#[no_mangle]
extern "C" fn xm1_panel_set_channel(channel: u32, value: u32) -> i32 { setter(task::set_channel(block(), channel, value)) }
#[no_mangle]
extern "C" fn xm1_panel_set_alternate(alternate: u32) -> i32 { setter(task::set_alternate(block(), alternate)) }
#[no_mangle]
extern "C" fn xm1_panel_set_timing(timing: u32) -> i32 { setter(task::set_timing(block(), timing)) }
#[no_mangle]
extern "C" fn xm1_panel_set_enabled(enabled: u32) -> i32 { setter(task::set_enabled(block(), enabled)) }
#[no_mangle]
extern "C" fn xm1_panel_configure(format: u32, second: u32, third: u32, fourth: u32, fifth: u32, sixth: u32) -> i32 {
    setter(task::configure(block(), format, second, third, [fourth, fifth, sixth]))
}
#[no_mangle]
extern "C" fn xm1_panel_set_second_flag(flag: u32) -> i32 { setter(task::set_second_flag(block(), flag)) }
#[no_mangle]
extern "C" fn xm1_panel_set_transition(transition: u32) -> i32 { setter(task::set_transition(block(), transition)) }
/// Stores `value` at `output`; a null pointer is refused.
fn getter(output: *mut u32, value: u32) -> i32 {
    if output.is_null() { return -30; }
    unsafe { *output = value };
    0
}

#[no_mangle]
extern "C" fn xm1_panel_output_class(class: *mut u32) -> i32 { getter(class, task::output_class(block())) }
#[no_mangle]
extern "C" fn xm1_panel_source(source: *mut u32) -> i32 { getter(source, block().source.get()) }
#[no_mangle]
extern "C" fn xm1_panel_alternate(alternate: *mut u32) -> i32 { getter(alternate, block().alternate.get()) }
#[no_mangle]
extern "C" fn xm1_panel_enabled(enabled: *mut u32) -> i32 { getter(enabled, block().enabled.get()) }
#[no_mangle]
extern "C" fn xm1_panel_reset() { task::reset(block()); }
#[no_mangle]
extern "C" fn xm1_panel_hold_refresh() { block().refreshes.set(0); }
#[no_mangle]
extern "C" fn xm1_panel_allow_refresh() { block().refreshes.set(1); }
#[no_mangle]
extern "C" fn xm1_panel_accept() -> i32 { 0 }
