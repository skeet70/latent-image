use core::{cell::Cell, mem::{size_of, transmute}, ptr::{read_volatile, write_volatile}};

use crate::{selection::Configuration, task::{self, State, operation}};

const TASK: u32 = 0x28;
const PRIORITY: u32 = 4;
const STACK_BYTES: u32 = 0xc00;
const PANEL_TASK: u8 = 0x22;
/// The task that stock names as the sender of its callers' requests.
const CALLER: u8 = 2;
/// The task's name in stock's data.
const NAME: u32 = 0x78_1e30;
/// Stock's own place for this state, with nothing else in it.
const STATE: u32 = 0x8e_1ff8;
const STATE_END: u32 = 0x8e_208c;
const CLOCK_REGISTER: *mut u32 = 0xfff8_8024 as *mut u32;

pub type Completion = extern "C" fn(i32);
type Callback = extern "C" fn();

pub enum Panel { Off = 0, On = 2 }

/// The queue's receive descriptor and the room for its payload.
#[repr(C)]
pub struct Received {
    pub operation: Cell<u16>,
    _sender: Cell<u16>,
    capacity: Cell<u32>,
    payload: Cell<u32>,
    pub words: [Cell<u32>; 8],
    pub completion: Cell<Option<Completion>>,
}
const PAYLOAD_BYTES: u32 = 36;

#[repr(C)]
struct Message { operation: u16, sender: u8, destination: u8, length: u32, payload: *const u32 }
#[repr(C)]
struct TaskRecord { task: u32, name: u32, priority: u32, stack: u32, entry: extern "C" fn() -> !, argument: u32 }
#[repr(C)]
struct Operation { action: Callback, argument: u32, kind: u32, next: u32 }

extern "C" {
    fn xm1_stock_queue_create(queue: u32, sizes: *const [u32; 2]) -> i32;
    fn xm1_stock_queue_delete(queue: u32) -> i32;
    fn xm1_stock_task_create(record: *const TaskRecord) -> i32;
    fn xm1_stock_task_delete(task: u32) -> i32;
    fn xm1_stock_current_task() -> u32;
    fn xm1_stock_send(queue: u32, message: *const Message) -> i32;
    fn xm1_stock_receive(queue: u32, message: *const Received, timeout: i32) -> i32;
    /// Masks interrupts and answers what `xm1_stock_unlock` takes back.
    fn xm1_stock_lock() -> u32;
    fn xm1_stock_unlock(mask: u32);
    fn xm1_stock_switch_clock(clock: u32, enabled: u32) -> i32;
    fn xm1_stock_reply(command: u32, value: u32) -> i32;
    fn xm1_stock_submit(operation: *const Operation, token: *mut u32) -> i32;
    fn xm1_stock_commit(value: u32) -> i32;
    fn xm1_stock_switch_panel(state: u32, done: Callback) -> i32;
    fn xm1_stock_format(configuration: *const Cell<u32>, done: Callback) -> i32;
    fn xm1_stock_set_route(route: u32) -> i32;
    fn xm1_stock_enable(enabled: u32) -> i32;
    fn xm1_stock_set_last(value: u32) -> i32;
    fn xm1_stock_set_scan(scan: u32) -> i32;
}

const _: () = assert!(size_of::<State>() <= (STATE_END - STATE) as usize);
fn state() -> &'static State { unsafe { &*(STATE as *const State) } }

fn post(operation: u16, sender: u8, payload: &[u32]) -> i32 {
    let message = Message { operation, sender, destination: TASK as u8, length: 4 * payload.len() as u32, payload: payload.as_ptr() };
    unsafe { xm1_stock_send(TASK, &message) }
}

pub fn receive(message: &Received) { unsafe { xm1_stock_receive(TASK, message, -1) }; }

pub fn completion(address: u32) -> Option<Completion> { unsafe { transmute::<usize, Option<Completion>>(address as usize) } }

pub fn start_clock() { unsafe { xm1_stock_switch_clock(1, 1) }; }

pub fn change_clock(field: u32, value: u32) {
    unsafe {
        let mask = xm1_stock_lock();
        write_volatile(CLOCK_REGISTER, read_volatile(CLOCK_REGISTER) & !field | value);
        xm1_stock_unlock(mask);
    }
}

pub fn reply(value: u32) { unsafe { xm1_stock_reply(4, value) }; }

pub fn submit() {
    let mut token = 0;
    unsafe { xm1_stock_submit(&Operation { action: report_commit, argument: 0, kind: 2, next: 0 }, &mut token) };
}

pub fn commit(value: u32) -> i32 { unsafe { xm1_stock_commit(value) } }

pub fn switch_panel(panel: Panel) { unsafe { xm1_stock_switch_panel(panel as u32, report_panel) }; }

pub fn format(configuration: &'static [Cell<u32>; 7]) { unsafe { xm1_stock_format(configuration.as_ptr(), report_format) }; }

pub fn set_route(route: u32) { unsafe { xm1_stock_set_route(route) }; }
pub fn enable(enabled: bool) { unsafe { xm1_stock_enable(enabled.into()) }; }
pub fn set_last(value: u32) { unsafe { xm1_stock_set_last(value) }; }
pub fn set_scan(scan: u32) { unsafe { xm1_stock_set_scan(scan) }; }

extern "C" fn report_panel() { post(operation::PANEL_READY, PANEL_TASK, &[0]); }
extern "C" fn report_format() { post(operation::FORMATTED, TASK as u8, &[0]); }
extern "C" fn report_commit() { post(operation::COMMITTED, TASK as u8, &[0]); }

#[no_mangle]
extern "C" fn xm1_output_task() -> ! {
    let state = state();
    state.waiting.set(task::Waiting::Nothing);
    state.received.capacity.set(PAYLOAD_BYTES);
    state.received.payload.set(state.received.words.as_ptr() as u32);
    loop { task::turn(state); }
}

fn accepted(status: i32) -> i32 { if status == 0 { 0 } else { -255 } }

#[no_mangle]
extern "C" fn xm1_output_create() -> i32 {
    static RECORD: TaskRecord = TaskRecord { task: TASK, name: NAME, priority: PRIORITY, stack: STACK_BYTES, entry: xm1_output_task, argument: 0 };
    unsafe { if xm1_stock_queue_create(TASK, &[48, 44]) != 0 { -255 } else { accepted(xm1_stock_task_create(&RECORD)) } }
}
#[no_mangle]
extern "C" fn xm1_output_delete() -> i32 {
    unsafe { if xm1_stock_queue_delete(TASK) != 0 { -255 } else { accepted(xm1_stock_task_delete(TASK)) } }
}

#[no_mangle]
extern "C" fn xm1_output_switch(configuration: &[u32; 6], kind: u32, completion: u32) -> i32 {
    let [a, b, c, d, e, f] = *configuration;
    accepted(post(operation::SWITCH, CALLER, &[a, b, c, d, e, f, 0, kind, completion]))
}
#[no_mangle]
extern "C" fn xm1_output_commit(value: u32, completion: u32) -> i32 { accepted(post(operation::COMMIT, CALLER, &[value, completion])) }
#[no_mangle]
extern "C" fn xm1_output_reply(value: u32) -> i32 { post(operation::REPLY, unsafe { xm1_stock_current_task() } as u8, &[value]) }

#[no_mangle]
extern "C" fn xm1_output_configure(configuration: &Configuration) { state().selection.configure(configuration); }
#[no_mangle]
extern "C" fn xm1_output_choose(configuration: &Configuration) -> u32 { state().selection.choose(configuration) }
#[no_mangle]
extern "C" fn xm1_output_renew() { state().selection.renew(); }
#[no_mangle]
extern "C" fn xm1_output_mode() -> u32 { state().selection.mode() }
#[no_mangle]
extern "C" fn xm1_output_nothing() {}
