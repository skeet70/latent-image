use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::mem::MaybeUninit;
use core::ptr::null;
use xm1_calendar::{text, Board, Clock, Epoch, Fields, Mode, Order, Part, Since1990, Zone, MIDNIGHT_2000, TEXT_BYTES};
use xm1_clock_chip::calendar::{DateTime, Difference};

const TASK: u32 = 8;
const PRIORITY: u32 = 4;
const STACK_BYTES: u32 = 3072;
const MESSAGE_BYTES: u32 = 48;
const MESSAGES: u32 = 24;
const REFUSED: i32 = -255;
const FOREVER: i32 = -1;
const SECOND: u32 = 1000;

const SET: u16 = 0x1800;
const SHUT_DOWN: u16 = 0x1801;
const TICK: u16 = 0x1802;
const PAUSE: u16 = 0x1803;
const RESUME: u16 = 0x1804;

type Stopped = Option<extern "C" fn()>;
type Done = Option<extern "C" fn(u32)>;

/// Which part is meant is the message's.
#[repr(C)]
#[derive(Clone, Copy)]
struct Body { fields: Fields, selection: u16, done: Done, stopped: Stopped }
impl Body { const EMPTY: Self = Self { fields: [0; 6], selection: 0, done: None, stopped: None }; }
#[repr(C)]
struct Message { code: u16, from: u8, to: u8, bytes: u32, body: *const Body }
#[repr(C)]
struct Queue { bytes: u32, count: u32 }
#[repr(C)]
struct Task { number: u32, name: u32, priority: u32, stack: u32, entry: extern "C" fn(*const c_void) -> !, argument: *const c_void }

extern "C" {
    fn xm1_calendar_queue_create(number: u32, queue: *const Queue) -> i32;
    fn xm1_calendar_queue_delete(number: u32) -> i32;
    fn xm1_calendar_task_create(task: *const Task) -> i32;
    fn xm1_calendar_task_delete(number: u32) -> i32;
    fn xm1_calendar_post(queue: u32, message: *const Message) -> i32;
    fn xm1_calendar_receive(queue: u32, message: *mut Message, timeout: i32) -> i32;
    fn xm1_calendar_current_task() -> u32;
    fn xm1_calendar_timer_start(milliseconds: u32, repeats: u32, ended: extern "C" fn(), handle: *mut u32) -> i32;
    fn xm1_calendar_timer_cancel(handle: u32) -> i32;
    fn xm1_calendar_enter_critical() -> u32;
    fn xm1_calendar_leave_critical(saved: u32);
    fn xm1_calendar_chip_read(part: u32) -> u32;
    fn xm1_calendar_chip_write(fields: *const Fields) -> i32;
    fn xm1_calendar_shows_local() -> u32;
    fn xm1_calendar_difference(behind: *mut u32, hours: *mut u32, minutes: *mut u32);
}

struct Shared { clock: Clock, timer: u32 }
struct Cell(UnsafeCell<MaybeUninit<Shared>>);
// SAFETY: the clock is copied inside the cross-core critical section, and the timer's handle is the task's.
unsafe impl Sync for Cell {}
/// Zero bytes at the start: `Mode::New`.
static STATE: Cell = Cell(UnsafeCell::new(MaybeUninit::uninit()));
fn shared() -> *mut Shared { STATE.0.get().cast() }

fn critical<T>(work: impl FnOnce() -> T) -> T {
    unsafe {
        let saved = xm1_calendar_enter_critical();
        let result = work();
        xm1_calendar_leave_critical(saved);
        result
    }
}
fn clock() -> Clock {
    let clock = critical(|| unsafe { (&raw const (*shared()).clock).read() });
    if clock.mode == Mode::New { Clock::NEW } else { clock }
}
fn change<T>(work: impl FnOnce(&mut Clock) -> T) -> T {
    let mut clock = clock();
    let result = work(&mut clock);
    critical(|| unsafe { (&raw mut (*shared()).clock).write(clock) });
    result
}

struct Chip;
impl Board for Chip {
    fn read(&mut self, part: Part) -> u8 { unsafe { xm1_calendar_chip_read(part as u32) as u8 } }
    fn write(&mut self, date: DateTime) { unsafe { xm1_calendar_chip_write(&date.fields()) }; }
    fn start_timer(&mut self) { unsafe { xm1_calendar_timer_start(SECOND, 1, second_ended, &raw mut (*shared()).timer) }; }
    fn stop_timer(&mut self) { unsafe { xm1_calendar_timer_cancel((*shared()).timer) }; }
}

fn post(code: u16, body: Option<&Body>) -> i32 {
    let (bytes, body) = body.map_or((0, null()), |body| (size_of::<Body>() as u32, body as *const Body));
    let message = Message { code, from: unsafe { xm1_calendar_current_task() } as u8, to: TASK as u8, bytes, body };
    if unsafe { xm1_calendar_post(TASK, &message) } == 0 { 0 } else { REFUSED }
}
extern "C" fn second_ended() { post(TICK, None); }

#[no_mangle]
extern "C" fn xm1_calendar_create(_: *const c_void) -> i32 {
    if !matches!(clock().mode, Mode::New | Mode::Off) || unsafe { xm1_calendar_queue_create(TASK, &Queue { bytes: MESSAGE_BYTES, count: MESSAGES }) } != 0 { return REFUSED; }
    let task = Task { number: TASK, name: 0x0078_1a54, priority: PRIORITY, stack: STACK_BYTES, entry: xm1_calendar_task, argument: null() };
    if unsafe { xm1_calendar_task_create(&task) } == 0 { 0 } else { REFUSED }
}

#[no_mangle]
extern "C" fn xm1_calendar_task(_: *const c_void) -> ! {
    change(|clock| clock.start(&mut Chip));
    loop {
        let mut body = Body::EMPTY;
        let mut message = Message { code: 0, from: 0, to: 0, bytes: size_of::<Body>() as u32, body: &raw mut body };
        if unsafe { xm1_calendar_receive(TASK, &mut message, FOREVER) } != 0 { continue; }
        match (message.code, clock().mode) {
            (TICK, Mode::Runs) => change(|clock| clock.refresh(&mut Chip)),
            (SET, Mode::Runs) => {
                let [year, month, day, hour, minute, second] = body.fields;
                if let Some(date) = DateTime::new(year, month, day, hour, minute, second) { change(|clock| clock.set(date, &mut Chip)); }
                if let Some(done) = body.done { done(body.selection.into()); }
            }
            (PAUSE, Mode::Runs) => {
                change(|clock| clock.stop(Mode::Paused, &mut Chip));
                if let Some(stopped) = body.stopped { stopped(); }
            }
            (RESUME, Mode::Paused) => change(|clock| clock.start(&mut Chip)),
            (SHUT_DOWN, Mode::Runs) => {
                change(|clock| clock.stop(Mode::Off, &mut Chip));
                if let Some(stopped) = body.stopped { stopped(); }
                unsafe {
                    xm1_calendar_queue_delete(TASK);
                    xm1_calendar_task_delete(TASK);
                }
            }
            _ => {}
        }
    }
}

fn ask_to_stop(code: u16, stopped: Stopped) -> i32 {
    if clock().mode == Mode::Runs { post(code, Some(&Body { stopped, ..Body::EMPTY })) } else { REFUSED }
}
/// `stopped` is called on the calendar's task, for the pause too.
#[no_mangle]
extern "C" fn xm1_calendar_shut_down(stopped: Stopped) -> i32 { ask_to_stop(SHUT_DOWN, stopped) }
#[no_mangle]
extern "C" fn xm1_calendar_pause(stopped: Stopped) -> i32 { ask_to_stop(PAUSE, stopped) }
#[no_mangle]
extern "C" fn xm1_calendar_resume() -> i32 { if clock().mode == Mode::Paused { post(RESUME, None) } else { REFUSED } }

/// Stock takes 0 for hours and minutes out of their range.
fn zone() -> Zone {
    let (mut behind, mut hours, mut minutes) = (0, 0, 0);
    unsafe { xm1_calendar_difference(&mut behind, &mut hours, &mut minutes) };
    let difference = Difference::new(hours as u8, (minutes / 15) as u8).unwrap_or(const { Difference::new(0, 0).unwrap() });
    if behind == 0 { Zone::Ahead(difference) } else { Zone::Behind(difference) }
}
fn shows_local() -> bool { unsafe { xm1_calendar_shows_local() == 1 } }
fn local() -> DateTime { zone().local(clock().now) }
fn shown() -> DateTime { if shows_local() { local() } else { clock().now } }

/// # Safety
///
/// `fields` is writable, here and in the next two.
#[no_mangle]
unsafe extern "C" fn xm1_calendar_shown(fields: *mut Fields) -> i32 {
    unsafe { fields.write(shown().fields()) };
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_calendar_home(fields: *mut Fields) -> i32 {
    unsafe { fields.write(clock().now.fields()) };
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_calendar_local(fields: *mut Fields) -> i32 {
    unsafe { fields.write(local().fields()) };
    0
}

/// Sets the time shown. Fields that are no date leave it as it is, and `done` is called with `selection` all the same.
///
/// # Safety
///
/// `fields` is readable.
#[no_mangle]
unsafe extern "C" fn xm1_calendar_set(fields: *const Fields, selection: u16, done: Done) -> i32 {
    let [year, month, day, hour, minute, second] = unsafe { fields.read() };
    let shown = DateTime::new(year, month, day, hour, minute, second);
    let home = shown.map(|date| if shows_local() { zone().home(date) } else { date });
    const NO_DATE: Fields = [0; 6];
    post(SET, Some(&Body { fields: home.map_or(NO_DATE, DateTime::fields), selection, done, stopped: None }))
}

fn order(number: u32) -> Order {
    match number { 0 => Order::YearMonthDay, 1 => Order::MonthDayYear, _ => Order::DayMonthYear }
}

/// # Safety
///
/// `to` has room for `TEXT_BYTES`, and `fields` is readable.
#[no_mangle]
unsafe extern "C" fn xm1_calendar_text(to: *mut [u8; TEXT_BYTES], fields: *const Fields, number: u32) -> i32 {
    let [year, month, day, hour, minute, second] = unsafe { fields.read() };
    let date = DateTime::new(year, month, day, hour, minute, second).unwrap_or(MIDNIGHT_2000);
    unsafe { to.write(text(date, order(number))) };
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_calendar_shown_text(to: *mut [u8; TEXT_BYTES], order: u32) -> i32 {
    unsafe { xm1_calendar_text(to, &shown().fields(), order) }
}

/// # Safety
///
/// `to` has room for `TEXT_BYTES`.
#[no_mangle]
unsafe extern "C" fn xm1_calendar_seconds_text(to: *mut [u8; TEXT_BYTES], seconds: u32, number: u32) { unsafe { to.write(Since1990(seconds).text(order(number))) }; }
/// A text that is no date gives 0.
///
/// # Safety
///
/// `text` is readable and `seconds` writable.
#[no_mangle]
unsafe extern "C" fn xm1_calendar_text_seconds(text: *const [u8; TEXT_BYTES], seconds: *mut u32, number: u32) {
    let parsed = Since1990::from_text(unsafe { &*text }, order(number)).unwrap_or(Since1990(0));
    unsafe { seconds.write(parsed.0) };
}

const NO_EPOCH: i32 = -30;
/// The seconds from an epoch to the time shown.
///
/// # Safety
///
/// `seconds` is writable.
#[no_mangle]
unsafe extern "C" fn xm1_calendar_shown_seconds(epoch: u32, seconds: *mut u32) -> i32 {
    let epoch = match epoch { 0 => Epoch::Year1900, 1 => Epoch::Year1904, 2 => Epoch::Year2000, _ => return NO_EPOCH };
    unsafe { seconds.write(epoch.seconds(shown())) };
    0
}

// Stock's entries, each with the space it had.
core::arch::global_asm!(
    ".arm",
    ".section .text.entries,\"ax\",%progbits",
    ".macro entry name, target, words",
    ".global \\name",
    "\\name:",
    "b \\target",
    ".fill \\words - 1, 4, 0xe7f0def0",
    ".endm",
    "entry xm1_calendar_entry_create, xm1_calendar_create, 4",
    "entry xm1_calendar_entry_shut_down, xm1_calendar_shut_down, 4",
    "entry xm1_calendar_entry_pause, xm1_calendar_pause, 4",
    "entry xm1_calendar_entry_resume, xm1_calendar_resume, 4",
    "entry xm1_calendar_entry_shown, xm1_calendar_shown, 4",
    "entry xm1_calendar_entry_home, xm1_calendar_home, 4",
    "entry xm1_calendar_entry_local, xm1_calendar_local, 4",
    "entry xm1_calendar_entry_set, xm1_calendar_set, 11",
    ".section .text.entry_text,\"ax\",%progbits",
    "entry xm1_calendar_entry_text, xm1_calendar_text, 1",
    ".section .text.entry_shown_text,\"ax\",%progbits",
    "entry xm1_calendar_entry_shown_text, xm1_calendar_shown_text, 1",
    ".section .text.entry_seconds_text,\"ax\",%progbits",
    "entry xm1_calendar_entry_seconds_text, xm1_calendar_seconds_text, 1",
    ".section .text.entry_text_seconds,\"ax\",%progbits",
    "entry xm1_calendar_entry_text_seconds, xm1_calendar_text_seconds, 1",
    ".section .text.entry_shown_seconds,\"ax\",%progbits",
    "entry xm1_calendar_entry_shown_seconds, xm1_calendar_shown_seconds, 1",
    ".purgem entry",
    ".text",
);
