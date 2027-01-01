use crate::identify::Step;
use crate::memory::{Camera as Settings, Class, Description, Header, LastLens, Order, Payload, Public, Watch, PAYLOAD_BYTES};
use crate::shared::{Callback, Shared};
use crate::supply::{self, Pins, Register, Ticks};
use crate::watch::{CLOSED_BY, Ask, Edge, Key, Memory, Page, Repeats, Request, Services, State, Status, Timer, Value, Watching};
use core::ptr::{read_volatile, write_volatile};

const WATCH_TASK: u8 = 0x63;
const FOREVER: i32 = -1;
/// Pin 0.4 rises when the lens leaves.
const REMOVAL_INTERRUPT: u32 = 0x78;
const BOOT_POWER: u32 = 0x400a_0140;
/// Core 0's waiting interrupts, 32 to 63.
const WAITING_INTERRUPTS: u32 = 0xfffb_3040;
const ATTENTION_FELL: u32 = 1 << 15;
const ERRORS: u32 = 2;
/// What each question about a value carries.
const QUESTION: [u8; 3] = [0, 0, 1];

#[repr(C)]
struct Exchange { head: u32, words: [u32; 3] }
/// A page's length and its two flags, as stock always gives them.
const EXCHANGED: [u32; 3] = [7, 1, 1];

#[repr(C)]
struct QueueShape { places: u32, options: u32 }
#[repr(C)]
struct TaskShape { task: u32, name: *const u8, priority: u32, stack: u32, entry: unsafe extern "C" fn() -> !, argument: u32 }

type Answered = extern "C" fn(u32, *const u8);
type PageAnswered = extern "C" fn(u32, *const u8) -> u32;
type Called = extern "C" fn();

extern "C" {
    static xm1_lens_watch_memory: Watch;
    static xm1_lens_public: Public;
    static xm1_lens_camera_page: Settings;
    static xm1_lens_boot_power: Shared<u32>;
    static xm1_lens_description: Description;
    static xm1_lens_second_page: Description;
    static xm1_lens_class: Class;
    static xm1_lens_last: LastLens;
    fn xm1_lens_enter_critical() -> u32;
    fn xm1_lens_leave_critical(saved: u32);
    fn xm1_lens_mask() -> u32;
    fn xm1_lens_unmask(saved: u32);
    fn xm1_lens_current_task() -> u32;
    fn xm1_lens_send(task: u32, message: *const Header) -> i32;
    fn xm1_lens_receive(task: u32, message: *const Header, timeout: i32) -> i32;
    fn xm1_lens_notify(task: u32, bits: u32);
    fn xm1_lens_delay(ticks: u32);
    fn xm1_lens_open_queue(task: u32, shape: *const QueueShape) -> i32;
    fn xm1_lens_start_task(shape: *const TaskShape) -> i32;
    fn xm1_lens_key(key: u32, value: u32);
    fn xm1_lens_error_event(group: u32, event: u32);
    fn xm1_lens_setting(key: u32) -> u32;
    fn xm1_lens_timer_start(ticks: u32, repeats: u32, end: Called, word: *const u8);
    fn xm1_lens_timer_cancel(word: u32);
    fn xm1_lens_register_interrupt(source: u32, handler: Called, word: *const u8) -> i32;
    fn xm1_lens_release_interrupt(word: u32) -> i32;
    fn xm1_lens_hold_pin(held: u32);
    fn xm1_lens_wait_for_edge(edge: u32, end: Option<Called>);
    fn xm1_lens_ask_open(opened: Called, failed: Answered);
    fn xm1_lens_ask_close(end: Called);
    fn xm1_lens_ask_7202(end: Answered);
    fn xm1_lens_ask_suspend(end: Answered);
    fn xm1_lens_ask_resume(end: Answered);
    fn xm1_lens_use_tables();
    fn xm1_lens_ask_7207(request: *const Exchange, end: Answered);
    fn xm1_lens_ask_725c(request: *const Exchange, end: Answered);
    fn xm1_lens_ask_page(request: *const Exchange, end: PageAnswered);
    fn xm1_lens_give_page(request: *const Exchange, end: PageAnswered);
    fn xm1_lens_ask_7208(request: *const Exchange, end: Answered);
    fn xm1_lens_ask_7209(end: Answered);
    fn xm1_lens_ask_720c(end: Answered);
    fn xm1_lens_ask_720d(question: *const u8, end: Answered);
    fn xm1_lens_ask_720e(question: *const u8, end: Answered);
    fn xm1_lens_ask_720f(question: *const u8, end: Answered);
    fn xm1_lens_ask_7210(question: *const u8, end: Answered);
    fn xm1_lens_ask_7211(end: Answered);
    fn xm1_lens_ask_7214(end: Answered);
    fn xm1_lens_ask_7215(end: Answered);
    fn xm1_lens_ask_7216(end: Answered);
    fn xm1_lens_ask_7217(end: Answered);
    fn xm1_lens_version(version: *const u8) -> u32;
    fn xm1_lens_named();
    fn xm1_lens_forget_class() -> u32;
    fn xm1_lens_accepted() -> u32;
    fn xm1_lens_watch_value(place: u32, ticks: u32, changes: u32, caller: u32) -> i32;
    fn xm1_lens_forget_value(place: u32) -> i32;
    fn xm1_lens_note_error(bytes: *const u8);
    fn xm1_lens_stop_stabilizer();
}

// SAFETY: stock never moves these, and every access goes through `Shared`.
static MEMORY: Memory = unsafe {
    Memory { watch: &xm1_lens_watch_memory, public: &xm1_lens_public, camera: &xm1_lens_camera_page, boot_power: &xm1_lens_boot_power, description: &xm1_lens_description,
        second: &xm1_lens_second_page, class: &xm1_lens_class, last: &xm1_lens_last }
};
fn memory() -> &'static Memory { &MEMORY }
fn watching(camera: &mut Camera) -> Watching<'_, Camera> { Watching { memory: memory(), services: camera } }

extern "C" fn answered<const NUMBER: u32, const BYTES: usize>(status: u32, data: *const u8) { watching(&mut Camera).pass_on(NUMBER, status, data, BYTES); }
extern "C" fn page_answered<const NUMBER: u32, const BYTES: usize, const MARKER: u16>(status: u32, data: *const u8) -> u32 { judge_page(NUMBER, BYTES, MARKER, status, data) }
#[inline(never)]
fn judge_page(number: u32, bytes: usize, expected: u16, status: u32, data: *const u8) -> u32 {
    watching(&mut Camera).pass_on(number, status, data, bytes);
    if status != Status::DONE.0 { return 2; }
    let marker = u16::from_le_bytes([0, 1].map(|at| unsafe { data.add(at).read_volatile() }));
    u32::from(marker == expected)
}
extern "C" fn switched<const NUMBER: u32>(status: u32, _: *const u8) { pass(Request::SWITCHED, NUMBER, status); }
#[inline(never)]
fn pass(request: Request, first: u32, second: u32) { Camera.post(request, Some([first, second, 0, 0, 0, 0])); }
extern "C" fn first_720f(_: u32, data: *const u8) {
    for (at, byte) in (0..).zip(Value::Asked720f.bytes(&memory().watch.status)) { byte.set(Camera.received(data as u32 + at)); }
}
extern "C" fn opened() { pass(Request::ANSWER, Step::Opened as u32, 0); }
extern "C" fn link_closed() { pass(Request::CLOSED, CLOSED_BY, 0); }
extern "C" fn pulled() { watching(&mut Camera).edge(Edge::Pulled); }
extern "C" fn released() { watching(&mut Camera).edge(Edge::Released); }
extern "C" fn pull_awaited() { watching(&mut Camera).wait_ended(Edge::Pulled); }
extern "C" fn release_awaited() { watching(&mut Camera).wait_ended(Edge::Released); }
extern "C" fn poll_tick() { pass(Request::TICK, 1, 0); }
extern "C" fn detection_tick() { watching(&mut Camera).detection_tick(); }
extern "C" fn lens_removed() { watching(&mut Camera).removal(); }

/// The deadline of the lens's movements in the fault path, and its bit for one that passed.
const DEADLINE: u32 = 0x40b2_0fc4;
const EXPIRED: u32 = 1 << 30;
struct Camera;
impl Pins for Camera {
    fn load(&mut self, register: Register) -> u32 { unsafe { read_volatile(register as u32 as *const u32) } }
    fn store(&mut self, register: Register, value: u32) { unsafe { write_volatile(register as u32 as *mut u32, value) } }
    fn update(&mut self, register: Register, clear: u32, set: u32) {
        let saved = unsafe { xm1_lens_mask() };
        let value = self.load(register);
        self.store(register, value & !clear | set);
        unsafe { xm1_lens_unmask(saved) };
    }
    fn wait(&mut self, ticks: Ticks) { unsafe { xm1_lens_delay(ticks.0) } }
}

struct Locked(u32);
impl Services for Camera {
    type Locked = Locked;
    fn lock(&mut self) -> Locked { Locked(unsafe { xm1_lens_enter_critical() }) }
    fn unlock(&mut self, locked: Locked) { unsafe { xm1_lens_leave_critical(locked.0) } }
    fn post(&mut self, request: Request, payload: Option<Payload>) {
        let (bytes, payload) = payload.as_ref().map_or((0, 0), |payload| (PAYLOAD_BYTES as u32, payload.as_ptr() as u32));
        send(request, payload, bytes);
    }
    fn key(&mut self, key: Key) { unsafe { xm1_lens_key(key.0, 0) }; }
    fn error_event(&mut self, event: u32) { unsafe { xm1_lens_error_event(ERRORS, event) }; }
    fn notify(&mut self, task: u32, bits: u32) { unsafe { xm1_lens_notify(task, bits) }; }
    fn start_timer(&mut self, ticks: Ticks, repeats: Repeats, timer: Timer, word: Option<&Shared<u32>>) {
        let end = match timer { Timer::Poll => poll_tick, Timer::Detection => detection_tick, Timer::Pulled => pull_awaited, Timer::Released => release_awaited };
        let mut unkept = 0u32;
        unsafe { xm1_lens_timer_start(ticks.0, u32::from(repeats == Repeats::Always), end, word.map_or((&raw mut unkept).cast_const().cast(), Shared::address)) };
    }
    fn cancel_timer(&mut self, word: u32) { unsafe { xm1_lens_timer_cancel(word) }; }
    fn call(&mut self, callback: Callback, status: Option<Status>) {
        // SAFETY: a caller of the watch gives the address of a function that takes this word or none.
        let callback: extern "C" fn(u32) = unsafe { core::mem::transmute(callback.0) };
        callback(status.map_or(0, |status| status.0));
    }
    fn call_with(&mut self, callback: Callback, status: Status, data: *const u8) {
        // SAFETY: as in `call`, with these two words.
        let callback: extern "C" fn(u32, *const u8) = unsafe { core::mem::transmute(callback.0) };
        callback(status.0, data);
    }
    fn hold_attention(&mut self, held: bool) { unsafe { xm1_lens_hold_pin(u32::from(held)) }; }
    fn wait_for(&mut self, edge: Edge) { unsafe { xm1_lens_wait_for_edge(edge as u32, Some(match edge { Edge::Pulled => pulled, Edge::Released => released })) }; }
    fn forget_edge(&mut self, edge: Edge) { unsafe { xm1_lens_wait_for_edge(match edge { Edge::Pulled => 0, Edge::Released => 1 }, None) }; }
    fn ask(&mut self, ask: Ask) {
        let exchange = |head: u32| Exchange { head, words: EXCHANGED };
        let question = QUESTION.as_ptr();
        unsafe {
            match ask {
                Ask::Open => xm1_lens_ask_open(opened, answered::<{ Step::OpenFailed as u32 }, 9>),
                Ask::Close => xm1_lens_ask_close(link_closed),
                Ask::Greet => xm1_lens_ask_7202(answered::<{ Step::Greeted as u32 }, 0>),
                Ask::Suspend => xm1_lens_ask_suspend(switched::<16>),
                Ask::Resume => xm1_lens_ask_resume(switched::<15>),
                Ask::UseTables => xm1_lens_use_tables(),
                Ask::Description => xm1_lens_ask_7207(&exchange(1), answered::<{ Step::DescriptionAllowed as u32 }, 0>),
                Ask::SecondPage => xm1_lens_ask_725c(&exchange(1), answered::<{ Step::SecondAllowed as u32 }, 0>),
                Ask::Page(step, page) => {
                    memory().camera.marker.set(step as u16);
                    xm1_lens_ask_page(&exchange(step as u32), match page {
                        Page::Description => page_answered::<{ Step::Description as u32 }, 8, 0xffff>,
                        Page::Second => page_answered::<{ Step::Second as u32 }, 8, 0xffff>,
                    });
                }
                Ask::CameraPage(step) => xm1_lens_give_page(&Exchange { head: step as u32, words: [memory().camera.page[0].address() as u32, 7, 1] },
                    page_answered::<{ Step::CameraPage as u32 }, 2, 0xff00>),
                Ask::Restrict => xm1_lens_ask_7208(&exchange(1), answered::<{ Step::Restricted as u32 }, 0>),
                Ask::Verdict => xm1_lens_ask_7209(answered::<{ Step::Verdict as u32 }, 3>),
                Ask::First720f => xm1_lens_ask_720f(question, first_720f),
                Ask::Value(Value::Status) => xm1_lens_ask_720c(answered::<{ Value::Status as u32 }, 14>),
                Ask::Value(Value::Focus) => xm1_lens_ask_720d(question, answered::<{ Value::Focus as u32 }, 2>),
                Ask::Value(Value::RingCount) => xm1_lens_ask_7216(answered::<{ Value::RingCount as u32 }, 2>),
                Ask::Value(Value::Iris) => xm1_lens_ask_720e(question, answered::<{ Value::Iris as u32 }, 4>),
                Ask::Value(Value::Asked720f) => xm1_lens_ask_720f(question, answered::<{ Value::Asked720f as u32 }, 4>),
                Ask::Value(Value::Asked7210) => xm1_lens_ask_7210(question, answered::<{ Value::Asked7210 as u32 }, 3>),
                Ask::Value(Value::Asked7211) => xm1_lens_ask_7211(answered::<{ Value::Asked7211 as u32 }, 2>),
                Ask::Value(Value::Asked7214) => xm1_lens_ask_7214(answered::<{ Value::Asked7214 as u32 }, 2>),
                Ask::Value(Value::Asked7215) => xm1_lens_ask_7215(answered::<{ Value::Asked7215 as u32 }, 16>),
                Ask::Value(Value::Asked7217) => xm1_lens_ask_7217(answered::<{ Value::Asked7217 as u32 }, 9>),
            }
        }
    }
    fn await_removal(&mut self, awaited: bool, interrupt: &Shared<u32>) {
        if awaited {
            unsafe { xm1_lens_register_interrupt(REMOVAL_INTERRUPT, lens_removed, interrupt.address()) };
        } else if interrupt.get() != 0 {
            unsafe { xm1_lens_release_interrupt(interrupt.get()) };
            interrupt.set(0);
        }
    }
    fn already_pulled(&mut self) -> bool { unsafe { read_volatile(WAITING_INTERRUPTS as *const u32) & ATTENTION_FELL != 0 } }
    fn take_boot_power(&mut self) -> bool {
        let word = BOOT_POWER as *mut u32;
        let powered = unsafe { read_volatile(word) } != 0;
        if powered { unsafe { write_volatile(word, 0) }; }
        powered
    }
    fn setting(&mut self, key: u16) -> u8 { unsafe { xm1_lens_setting(u32::from(key)) as u8 } }
    fn received(&self, address: u32) -> u8 { unsafe { read_volatile(address as *const u8) } }
    fn lens_version(&mut self, version: &Shared<u16>) { unsafe { xm1_lens_version(version.address()) }; }
    fn lens_named(&mut self) { unsafe { xm1_lens_named() }; }
    fn forget_class(&mut self) { unsafe { xm1_lens_forget_class() }; }
    fn accepted(&mut self) -> bool { unsafe { xm1_lens_accepted() == 1 } }
    fn watch_value(&mut self, value: Value, ticks: Ticks, changes: u32) { unsafe { xm1_lens_watch_value(value.place() as u32, ticks.0, changes, 0) }; }
    fn forget_value(&mut self, value: Value) { unsafe { xm1_lens_forget_value(value.place() as u32) }; }
    fn note_error(&mut self, bytes: *const u8) { unsafe { xm1_lens_note_error(bytes) }; }
    fn cut_off(&mut self) -> bool { unsafe { read_volatile(DEADLINE as *const u32) & EXPIRED != 0 } }
    fn stop_stabilizer(&mut self) { unsafe { xm1_lens_stop_stabilizer() }; }
}

#[inline(never)]
fn send(request: Request, payload: u32, bytes: u32) -> i32 {
    let message = Header { request, sender: unsafe { xm1_lens_current_task() } as u8, receiver: WATCH_TASK, bytes, payload };
    unsafe { xm1_lens_send(u32::from(WATCH_TASK), &message) }
}
fn result(status: i32) -> Status { if status == 0 { Status::DONE } else { Status::REFUSED } }

#[no_mangle]
unsafe extern "C" fn xm1_lens_watch_task() -> ! {
    let watch = memory().watch;
    let bytes = (watch as *const Watch).cast::<Shared<u8>>();
    for at in 0..core::mem::size_of::<Watch>() { unsafe { (*bytes.add(at)).set(0) }; }
    watch.message.set(Header { request: Request(0), sender: 0, receiver: 0, bytes: PAYLOAD_BYTES as u32, payload: watch.payload[0].address() as u32 });
    watching(&mut Camera).begin();
    let header = watch.message.address().cast::<Header>();
    loop {
        if unsafe { xm1_lens_receive(u32::from(WATCH_TASK), header, FOREVER) } == 0 { watching(&mut Camera).handle_message(); }
    }
}
#[no_mangle]
extern "C" fn xm1_lens_watch_create() -> Status {
    let queue = QueueShape { places: 0x30, options: 0x20 };
    if unsafe { xm1_lens_open_queue(u32::from(WATCH_TASK), &queue) } != 0 { return Status::REFUSED; }
    let task = TaskShape { task: u32::from(WATCH_TASK), name: c"lswatch".as_ptr().cast(), priority: 4, stack: 0xc00, entry: xm1_lens_watch_task, argument: 0 };
    result(unsafe { xm1_lens_start_task(&task) })
}
#[no_mangle]
extern "C" fn xm1_lens_alternate_pulled() -> u32 { u32::from(watching(&mut Camera).state() == State::Alternate && supply::attention_low(&mut Camera)) }
#[no_mangle]
unsafe extern "C" fn xm1_lens_set_order(place: u32, order: *const Order) { unsafe { set_order(place, order) } }
#[inline(never)]
unsafe fn set_order(place: u32, order: *const Order) {
    let locked = Camera.lock();
    if let Some(value) = memory().watch.values.get(place as usize) { value.order(unsafe { order.read_volatile() }); }
    Camera.unlock(locked);
}
#[no_mangle]
unsafe extern "C" fn xm1_lens_status(to: *mut u8) -> u32 { unsafe { status(to) } }
#[inline(never)]
unsafe fn status(to: *mut u8) -> u32 {
    let locked = Camera.lock();
    for (at, byte) in memory().watch.status.iter().enumerate() { unsafe { to.add(at).write_volatile(byte.get()) }; }
    Camera.unlock(locked);
    1
}
#[no_mangle]
extern "C" fn xm1_lens_phase() -> u32 { memory().public.phase.get() }
#[no_mangle]
extern "C" fn xm1_lens_want_ring(wanted: u16) { memory().watch.ring_wanted.set(wanted); }
#[no_mangle]
unsafe extern "C" fn xm1_lens_camera_version(major: *mut u8, minor: *mut u8) {
    let page = &memory().camera.page;
    unsafe {
        major.write_volatile(page[0x53].get());
        minor.write_volatile(page[0x54].get());
    }
}
#[no_mangle]
extern "C" fn xm1_lens_answer_7210(status: u32, data: *const u8) { watching(&mut Camera).answered_once(Value::Asked7210, status, data); }
#[no_mangle]
extern "C" fn xm1_lens_answer_7217(status: u32, data: *const u8) { watching(&mut Camera).answered_once(Value::Asked7217, status, data); }
#[no_mangle]
extern "C" fn xm1_lens_answer_7211(status: u32, data: *const u8) { watching(&mut Camera).answered_once(Value::Asked7211, status, data); }
#[no_mangle]
extern "C" fn xm1_lens_watch_send(request: Request, payload: u32, bytes: u32) -> Status { result(send(request, payload, bytes)) }
#[no_mangle]
extern "C" fn xm1_lens_look(present: u32, caller: Callback) { look(present, caller); }
fn look(present: u32, caller: Callback) { pass(Request::LOOK, present, caller.0); }
#[no_mangle]
extern "C" fn xm1_lens_attach(caller: Callback, mode: u32, polling: u32, first: u32) { attach(caller, mode, polling, first); }
#[inline(never)]
fn attach(caller: Callback, mode: u32, polling: u32, first: u32) {
    Camera.post(Request::ATTACH, Some([first, u32::from(polling == 1), u32::from(mode == 1), u32::from(mode == 2), caller.0, 0]));
}
#[no_mangle]
extern "C" fn xm1_lens_stop(caller: Callback) { stop(caller); }
fn stop(caller: Callback) { pass(Request::STOP, caller.0, 0); }

extern "C" { fn xm1_no_panic_is_reachable() -> !; }
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { unsafe { xm1_no_panic_is_reachable() } }
