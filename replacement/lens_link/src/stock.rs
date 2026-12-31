use crate::attention::{Edge, Waits as WaitsFor};
use crate::driver::{Answer, Board, Check, Commands, Memory as DriverMemory, PageLength, Refused, Registers, Source, States, Steps, Wait, Words, MARKER};
use crate::frame::{CommandWord, PageId};
use crate::link::{Header, Key, LensVersion, Link, LinkStates, LinkSteps, Memory, Ring, Services, Status, Task};
use crate::reply::Request;
use crate::shared::{Callback, Shared};
use core::ptr::{read_volatile, write_volatile};

/// Serial port 2 at its lens rate, 8 bits and DMA.
const LENS_PORT: u32 = 13;
const LENS_TIMER: u32 = 39;
const LEVEL_REQUESTER: u32 = 17;
const LEVEL: u32 = 8;
const TIMER_INTERRUPT: u32 = 0x73;
const MICROSECONDS: u32 = 1;
const SINGLE: u32 = 1;
const FOREVER: i32 = -1;
const LINK_TASK: u8 = 0x62;
const SENT: u32 = 0x4096_d000;
const RECEIVED: u32 = 0x4096_d820;
const PIN_LEVEL: u32 = 0xfff8_9000;
const PIN_DIRECTION: u32 = 0xfff8_9004;
const PIN_INPUT: u32 = 0xfff8_9014;
const PIN: u32 = 1 << 7;
/// The port's four pins.
const PORT_PINS: [(u32, u32); 2] = [(0xfff8_9350, 0x3_0001), (0xfff8_934c, 0x30_0010)];

#[repr(C)]
struct TimerRequest {
    period: u32,
    units: u32,
    mode: u32,
    polarity: u32,
    shared_route: u32,
    interrupt: u32,
    end: unsafe extern "C" fn(),
}

extern "C" {
    static xm1_lens_task_memory: Task;
    static xm1_lens_ring: Ring;
    static xm1_lens_link_states: LinkStates;
    static xm1_lens_link_steps: LinkSteps;
    static xm1_lens_registers: Registers;
    static xm1_lens_commands: Commands;
    static xm1_lens_driver_states: States;
    static xm1_lens_driver_steps: Steps;
    static xm1_lens_words: Words;
    fn xm1_lens_enter_critical() -> u32;
    fn xm1_lens_leave_critical(saved: u32);
    fn xm1_lens_current_task() -> u32;
    fn xm1_lens_send(task: u32, message: *const Header) -> i32;
    fn xm1_lens_receive(task: u32, message: *mut Header, timeout: i32) -> i32;
    fn xm1_lens_setting(key: u32) -> u32;
    fn xm1_lens_version(version: *mut u16) -> u32;
    fn xm1_lens_request_level(requester: u32, level: u32, unused: u32) -> i32;
    fn xm1_lens_register_interrupt(source: u32, handler: unsafe extern "C" fn(), handle: *const u8) -> i32;
    fn xm1_lens_release_interrupt(handle: u32) -> i32;
    fn xm1_lens_port_open(descriptor: u32, mode: u32, handle: *mut u32) -> i32;
    fn xm1_lens_port_start(handle: u32, delay: u32) -> i32;
    fn xm1_lens_port_exchange(handle: u32, sent: u32, received: u32, bytes: u32, end: unsafe extern "C" fn()) -> i32;
    fn xm1_lens_port_stop(handle: u32) -> i32;
    fn xm1_lens_port_close(handle: u32) -> i32;
    fn xm1_lens_timer_open(selection: u32, handle: *mut u32) -> i32;
    fn xm1_lens_timer_start(handle: u32, request: *const TimerRequest) -> i32;
    fn xm1_lens_timer_stop(handle: u32) -> i32;
    fn xm1_lens_timer_close(handle: u32) -> i32;
}

static MEMORY: Memory = unsafe {
    Memory { task: &xm1_lens_task_memory, ring: &xm1_lens_ring, states: &xm1_lens_link_states, steps: &xm1_lens_link_steps,
        driver: DriverMemory { registers: &xm1_lens_registers, commands: &xm1_lens_commands, states: &xm1_lens_driver_states, steps: &xm1_lens_driver_steps, words: &xm1_lens_words } }
};
fn link(camera: &mut Camera) -> Link<'_, Camera> { Link { memory: &MEMORY, services: camera } }

fn load(address: u32) -> u32 { unsafe { read_volatile(address as *const u32) } }
fn store(address: u32, value: u32) { unsafe { write_volatile(address as *mut u32, value) } }
fn load_byte(address: u32) -> u8 { unsafe { read_volatile(address as *const u8) } }
fn store_byte(address: u32, value: u8) { unsafe { write_volatile(address as *mut u8, value) } }

fn post(request: Request, payload: [u32; 2]) {
    let sender = match unsafe { xm1_lens_current_task() } as u8 { 0 => 0xff, task => task };
    let message = Header { request, sender, receiver: LINK_TASK, bytes: 8, payload: payload.as_ptr() as u32 };
    unsafe { xm1_lens_send(u32::from(LINK_TASK), &message) };
}
const REPLIED: Request = Request(0x7251);
const WRITTEN: Request = Request(0x7253);
const HAS_READ: Request = Request(0x7255);

struct Camera;
impl Board for Camera {
    fn hold_level(&mut self, held: bool) { unsafe { xm1_lens_request_level(LEVEL_REQUESTER, if held { LEVEL } else { 0 }, 0) }; }
    fn select_pins(&mut self) { for (address, value) in PORT_PINS { store(address, value); } }
    fn open_port(&mut self) -> Result<u32, Refused> {
        let mut port = 0;
        unsafe {
            if xm1_lens_port_open(LENS_PORT, 2, &mut port) == 0 && xm1_lens_port_start(port, 0) == 0 { return Ok(port); }
            if port != 0 { xm1_lens_port_close(port); }
        }
        Err(Refused)
    }
    fn stop_port(&mut self, port: u32) { unsafe { xm1_lens_port_stop(port) }; }
    fn close_port(&mut self, port: u32) { unsafe { xm1_lens_port_close(port) }; }
    fn open_timer(&mut self) -> Result<u32, Refused> {
        let mut timer = 0;
        if unsafe { xm1_lens_timer_open(LENS_TIMER, &mut timer) } == 0 { Ok(timer) } else { Err(Refused) }
    }
    fn start_timer(&mut self, timer: u32, wait: Wait) -> Result<(), Refused> {
        let request = TimerRequest { period: wait.0, units: MICROSECONDS, mode: SINGLE, polarity: 0, shared_route: 0, interrupt: TIMER_INTERRUPT, end: waited };
        if unsafe { xm1_lens_timer_start(timer, &request) } == 0 { Ok(()) } else { Err(Refused) }
    }
    fn stop_timer(&mut self, timer: u32) { unsafe { xm1_lens_timer_stop(timer) }; }
    fn close_timer(&mut self, timer: u32) { unsafe { xm1_lens_timer_close(timer) }; }
    fn put_word(&mut self, word: CommandWord) { store(SENT, word.raw().swap_bytes()); }
    fn put_page(&mut self, page: PageId, length: PageLength, source: Option<Source>, check: Check) {
        let [high, low] = page.get().to_be_bytes();
        store_byte(SENT, high);
        store_byte(SENT + 1, low);
        let bytes = length.bytes() as u32;
        let mut sum = high.wrapping_add(low);
        for index in 0..bytes {
            let byte = source.map_or(0, |source| load_byte(source.0 + index));
            sum = sum.wrapping_add(byte);
            store_byte(SENT + 2 + index, byte);
        }
        match check {
            Check::None => {}
            Check::Zero => store_byte(SENT + 2 + bytes, 0),
            Check::Sum => store_byte(SENT + 2 + bytes, sum),
            Check::Marker => store_byte(SENT + 2 + bytes, MARKER),
        }
    }
    fn first_sent(&self) -> CommandWord { CommandWord::new(load(SENT).swap_bytes()) }
    fn exchange(&mut self, port: u32, bytes: usize) -> Result<(), Refused> {
        if unsafe { xm1_lens_port_exchange(port, SENT, RECEIVED, bytes as u32, exchanged) } == 0 { Ok(()) } else { Err(Refused) }
    }
    fn first_received(&self) -> CommandWord { CommandWord::new(load(RECEIVED).swap_bytes()) }
    fn received(&self, at: usize) -> u8 { load_byte(RECEIVED + at as u32) }
    fn replied(&mut self, reply: CommandWord) -> Answer {
        post(REPLIED, [reply.raw(), 0]);
        link(self).pace(reply)
    }
    fn failed(&mut self) { post(REPLIED, [0, 1]); }
    fn page_written(&mut self, page: PageId, confirmed: bool) { post(WRITTEN, [u32::from(page.get()), u32::from(confirmed)]); }
    fn page_read(&mut self, page: PageId) { post(HAS_READ, [u32::from(page.get()), RECEIVED + 2]); }
}

struct Locked(u32);
impl Services for Camera {
    type Locked = Locked;
    fn lock(&mut self) -> Locked { Locked(unsafe { xm1_lens_enter_critical() }) }
    fn unlock(&mut self, locked: Locked) { unsafe { xm1_lens_leave_critical(locked.0) } }
    fn setting(&mut self, key: Key) -> u8 { unsafe { xm1_lens_setting(key.0) as u8 } }
    fn lens_version(&mut self) -> LensVersion {
        let mut version = 0;
        unsafe { xm1_lens_version(&mut version) };
        LensVersion(version)
    }
    fn call(&mut self, callback: Callback, status: Status, data: *const u8) -> u32 {
        // SAFETY: a caller of the link gives the address of a function that takes these two words or fewer.
        let callback: extern "C" fn(u32, *const u8) -> u32 = unsafe { core::mem::transmute(callback.0) };
        callback(status as u32, data)
    }
    fn page_sum(&self, address: u32, length: PageLength) -> (u8, u8) {
        let bytes = length.bytes() as u32;
        ((0..bytes).fold(0, |sum: u8, index| sum.wrapping_add(load_byte(address + index))), load_byte(address + bytes))
    }
    fn clear_pin(&mut self) { store(PIN_LEVEL, PIN << 16); }
    fn pull_pin(&mut self, pulled: bool) { store(PIN_DIRECTION, PIN << 16 | if pulled { PIN } else { 0 }); }
    fn pin_high(&mut self) -> bool { load(PIN_INPUT) & PIN != 0 }
    fn register_interrupt(&mut self, edge: Edge, interrupt: &Shared<u32>) {
        let handler = match edge { Edge::Falling => fell, Edge::Rising | Edge::SecondRising => rose };
        unsafe { xm1_lens_register_interrupt(edge as u32, handler, interrupt.address()) };
    }
    fn release_interrupt(&mut self, interrupt: u32) { unsafe { xm1_lens_release_interrupt(interrupt) }; }
}

unsafe extern "C" fn exchanged() { MEMORY.driver(&mut Camera).exchanged(); }
unsafe extern "C" fn waited() { MEMORY.driver(&mut Camera).waited(); }
unsafe extern "C" fn fell() { MEMORY.task.attention.interrupted(&mut Camera, false); }
unsafe extern "C" fn rose() { MEMORY.task.attention.interrupted(&mut Camera, true); }

#[no_mangle]
unsafe extern "C" fn xm1_lens_link_task() -> ! {
    let task = MEMORY.task;
    let header = task.message.address() as *mut Header;
    let payload = task.payload[0].address() as u32;
    unsafe { (&raw mut (*header).payload).write_volatile(payload) };
    loop {
        if unsafe { xm1_lens_receive(u32::from(LINK_TASK), header, FOREVER) } == 0 { link(&mut Camera).handle_message(); }
    }
}
#[no_mangle]
extern "C" fn xm1_lens_hold_pin(held: u32) { MEMORY.task.attention.hold(&mut Camera, held != 0); }
#[no_mangle]
extern "C" fn xm1_lens_wait_for_edge(edge: u32, callback: Callback) {
    let edge = match edge { 0 => Edge::Falling, 2 => Edge::SecondRising, _ => Edge::Rising };
    MEMORY.task.attention.wait(&mut Camera, edge, callback, WaitsFor::Once);
}
#[no_mangle]
extern "C" fn xm1_lens_watch_edges(edge: u32, callback: Callback) {
    MEMORY.task.attention.wait(&mut Camera, if edge == 0 { Edge::Falling } else { Edge::Rising }, callback, WaitsFor::Each);
}
#[no_mangle]
extern "C" fn xm1_lens_use_tables() { link(&mut Camera).use_lens_tables(); }

extern "C" { fn xm1_no_panic_is_reachable() -> !; }
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { unsafe { xm1_no_panic_is_reachable() } }
