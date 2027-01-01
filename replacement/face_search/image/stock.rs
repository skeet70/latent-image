use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::mem::MaybeUninit;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use xm1_face_search::aim::{Held, Quiet};
use xm1_face_search::areas::{Purpose, Query, Rectangle};
use xm1_face_search::block::{Block, Device, Register, Search};
use xm1_face_search::hit::Angle;
use xm1_face_search::session::{Camera, Refusal, Request, Session, State};
use xm1_face_search::settings::{Classifiers, Item};
use xm1_face_search::{answer, Pair};

const TASK: u32 = 55;
/// Not a task.
const HANDLER: u8 = 0xff;
const FOREVER: i32 = -1;

const BLOCK: usize = 0xfff1_4000;
const INTERRUPT: u32 = 63;
const CLOCK: u32 = 0x207;
const CLOCK_FIELD: u32 = 23;
const CLOCK_ON: u32 = 11;
const GATE: u32 = 25;
/// The assets that hold the classifiers.
const ASSETS: u32 = 8;

/// In the kernel's ticks of 10 ms.
const LONGEST_SEARCH: u32 = 50;
/// In microseconds.
const LONGEST_STOP: u32 = 10_000;
const STOP_STEP: u32 = 10;

const DONE: i32 = 0;
const REFUSED: i32 = -255;
const COLLECTING: i32 = -12;
const NOTHING_YET: i32 = -11;

#[repr(C)]
struct Post { code: u16, from: u8, to: u8, bytes: u32, body: *const c_void }
/// The kernel copies the message's body to `body`.
#[repr(C)]
struct Received { code: u16, from: u8, to: u8, bytes: u32, body: *mut Body }
/// The longest one, `Start`.
type Body = [u32; 4];

extern "C" {
    fn xm1_faces_current_task() -> u32;
    fn xm1_faces_post(queue: u32, post: *const Post) -> i32;
    fn xm1_faces_receive(queue: u32, message: *mut Received, ticks: i32) -> i32;
    fn xm1_faces_enter_critical() -> u32;
    fn xm1_faces_leave_critical(saved: u32);
    fn xm1_faces_sleep_ticks(ticks: u32);
    fn xm1_faces_hold(microseconds: u32);
    fn xm1_faces_ticks(now: *mut u32);
    fn xm1_faces_settle_memory(from: u32, bytes: u32);
    fn xm1_faces_configuration(item: u32) -> u32;
    fn xm1_faces_held(held: *mut u32) -> i32;
    fn xm1_faces_await_assets(assets: u32) -> i32;
    fn xm1_faces_load_classifiers(set: u32) -> i32;
    fn xm1_faces_set_clock(register: u32, field: u32, value: u32);
    fn xm1_faces_open_gate(gate: u32, handle: *mut u32) -> i32;
    fn xm1_faces_close_gate(handle: u32) -> i32;
    fn xm1_faces_attach(source: u32, handler: extern "C" fn(), handle: *mut u32) -> i32;
    fn xm1_faces_detach(handle: u32) -> i32;
    fn xm1_faces_timer_start(milliseconds: u32, repeats: u32, ended: extern "C" fn(), handle: *mut u32) -> i32;
    fn xm1_faces_timer_cancel(handle: u32) -> i32;
}

/// Called once for each request, with the result.
type Completion = Option<extern "C" fn(i32)>;

struct Shared {
    session: Session,
    completion: Completion,
    interrupt: u32,
    gate: u32,
    timer: u32,
    loaded: Option<Classifiers>,
    assets: bool,
}

/// For the USB read.
#[repr(C)]
struct Telemetry {
    /// Microseconds that a channel took to stop, at most.
    longest_stop: u32,
    /// Ticks from a search to its interrupt, at most.
    longest_search: u32,
    searches: u32,
    given_up: u32,
}

#[repr(C)]
struct Cells {
    telemetry: UnsafeCell<Telemetry>,
    shared: UnsafeCell<MaybeUninit<Shared>>,
    ready: AtomicBool,
    /// Another task or Task 55 uses `shared`.
    taken: AtomicBool,
    finished: AtomicBool,
    quiet: AtomicBool,
    searching: AtomicBool,
    /// A search has begun since the start or the last reset: from then on stock has a list, or says that it collects.
    begun: AtomicBool,
    /// The ticks at the last search's start.
    started: AtomicU32,
}
// SAFETY: core 0 alone. `Guard` gives `shared` to one task at a time; the handlers use the marks.
unsafe impl Sync for Cells {}
static STATE: Cells = Cells {
    telemetry: UnsafeCell::new(Telemetry { longest_stop: 0, longest_search: 0, searches: 0, given_up: 0 }),
    shared: UnsafeCell::new(MaybeUninit::uninit()),
    ready: AtomicBool::new(false),
    taken: AtomicBool::new(false),
    finished: AtomicBool::new(false),
    quiet: AtomicBool::new(false),
    searching: AtomicBool::new(false),
    begun: AtomicBool::new(false),
    started: AtomicU32::new(0),
};

/// The one user of `shared`.
struct Guard;

impl Guard {
    fn take() -> Option<Self> {
        if !STATE.ready.load(Ordering::Acquire) { return None; }
        let saved = unsafe { xm1_faces_enter_critical() };
        let taken = STATE.taken.load(Ordering::Relaxed);
        STATE.taken.store(true, Ordering::Relaxed);
        unsafe { xm1_faces_leave_critical(saved) };
        (!taken).then_some(Self)
    }

    /// For Task 55. The others hold it for one call.
    fn wait() -> Self {
        loop {
            if let Some(guard) = Self::take() { return guard; }
            unsafe { xm1_faces_sleep_ticks(1) };
        }
    }

    fn shared(&mut self) -> &mut Shared {
        unsafe { (*STATE.shared.get()).assume_init_mut() }
    }

    /// The session, and the camera without it.
    fn split(&mut self) -> (&mut Session, Machine<'_>) {
        let Shared { session, interrupt, gate, timer, loaded, assets, .. } = self.shared();
        (session, Machine { interrupt, gate, timer, loaded, assets })
    }
}

impl Drop for Guard {
    fn drop(&mut self) { STATE.taken.store(false, Ordering::Release); }
}

struct Machine<'a> {
    interrupt: &'a mut u32,
    gate: &'a mut u32,
    timer: &'a mut u32,
    loaded: &'a mut Option<Classifiers>,
    assets: &'a mut bool,
}

struct Registers;
impl Device for Registers {
    fn read(&mut self, Register(at): Register) -> u32 { unsafe { read_volatile((BLOCK + usize::from(at)) as *const u32) } }
    fn write(&mut self, Register(at): Register, value: u32) { unsafe { write_volatile((BLOCK + usize::from(at)) as *mut u32, value) } }
    fn clear(&mut self, register: Register, bit: u32) -> bool {
        let mut waited = 0;
        while self.read(register) & bit != 0 {
            if waited >= LONGEST_STOP { return false; }
            unsafe { xm1_faces_hold(STOP_STEP) };
            waited += STOP_STEP;
        }
        let longest = unsafe { &raw mut (*STATE.telemetry.get()).longest_stop };
        unsafe { longest.write(longest.read().max(waited)) };
        true
    }
    fn settle_memory(&mut self) { unsafe { xm1_faces_settle_memory(0, 0) } }
}

impl Device for Machine<'_> {
    fn read(&mut self, register: Register) -> u32 { Registers.read(register) }
    fn write(&mut self, register: Register, value: u32) { Registers.write(register, value) }
    fn clear(&mut self, register: Register, bit: u32) -> bool { Registers.clear(register, bit) }
    fn settle_memory(&mut self) { Registers.settle_memory() }
}

impl Quiet for Machine<'_> {
    fn start(&mut self, setting: u8) -> bool {
        const UNIT_MILLISECONDS: u32 = 100;
        STATE.quiet.store(false, Ordering::Relaxed);
        unsafe { xm1_faces_timer_start(u32::from(setting) * UNIT_MILLISECONDS, 0, quiet_ended, self.timer) == 0 }
    }
    fn stop(&mut self) { unsafe { xm1_faces_timer_cancel(*self.timer) }; }
}

fn ticks() -> u32 {
    let mut now = 0;
    unsafe { xm1_faces_ticks(&mut now) };
    now
}

fn searched_for() -> u32 { ticks().wrapping_sub(STATE.started.load(Ordering::Relaxed)) }

impl Camera for Machine<'_> {
    fn ticks(&mut self) -> u32 { ticks() }
    fn held(&mut self) -> Held {
        let mut held = 0;
        unsafe { xm1_faces_held(&mut held) };
        let twelfths = match held { 1 => 0, 2 => 9, 3 => 6, 4 => 3, _ => return None };
        Angle::new(twelfths)
    }
    fn load(&mut self, classifiers: Classifiers) -> bool {
        if !core::mem::replace(self.assets, true) { unsafe { xm1_faces_await_assets(ASSETS) }; }
        if *self.loaded == Some(classifiers) { return true; }
        *self.loaded = (unsafe { xm1_faces_load_classifiers(classifiers as u32) } == 0).then_some(classifiers);
        self.loaded.is_some()
    }
    fn open_clock(&mut self) -> bool {
        unsafe {
            xm1_faces_set_clock(CLOCK, CLOCK_FIELD, CLOCK_ON);
            xm1_faces_open_gate(GATE, self.gate) == 0
        }
    }
    fn close_clock(&mut self) {
        unsafe {
            xm1_faces_close_gate(*self.gate);
            xm1_faces_set_clock(CLOCK, CLOCK_FIELD, 0);
        }
    }
    fn attach_interrupt(&mut self) { unsafe { xm1_faces_attach(INTERRUPT, search_ended, self.interrupt) }; }
    fn detach_interrupt(&mut self) {
        unsafe { xm1_faces_detach(*self.interrupt) };
        *self.interrupt = 0;
    }
}

#[derive(Clone, Copy, PartialEq)]
#[repr(u16)]
enum Code {
    Ended = 0x4700,
    Cancel = 0x4702,
    Start = 0x4703,
    Load = 0x4704,
    /// Ours: the task begins to count the search's time.
    Searching = 0x4705,
}

impl Code {
    fn of(code: u16) -> Option<Self> {
        [Self::Ended, Self::Cancel, Self::Start, Self::Load, Self::Searching].into_iter().find(|&known| known as u16 == code)
    }
}

fn post<Content>(code: Code, from: u8, body: &Content) -> i32 {
    const { assert!(size_of::<Content>() <= size_of::<Body>()) };
    let post = Post { code: code as u16, from, to: TASK as u8, bytes: size_of::<Content>() as u32, body: (&raw const *body).cast() };
    unsafe { xm1_faces_post(TASK, &post) }
}

fn ask<Content>(code: Code, body: &Content) -> i32 {
    let task = unsafe { xm1_faces_current_task() } as u8;
    if post(code, if task == 0 { HANDLER } else { task }, body) == 0 { DONE } else { REFUSED }
}

extern "C" fn search_ended() {
    Block::acknowledge(&mut Registers);
    STATE.finished.store(true, Ordering::Release);
    post(Code::Ended, HANDLER, &());
}

// Stock's entries, each with the space it had.
core::arch::global_asm!(
    ".arm",
    ".macro entry name, target, words",
    ".global \\name",
    "\\name:",
    "b \\target",
    ".fill \\words - 1, 4, 0xe7f0def0",
    ".endm",
    ".section .text.entries,\"ax\",%progbits",
    "entry xm1_faces_entry_start, xm1_faces_start, 16",
    "entry xm1_faces_entry_close, xm1_faces_close, 4",
    "entry xm1_faces_entry_search, xm1_faces_search, 4",
    "entry xm1_faces_entry_reset, xm1_faces_reset, 4",
    "entry xm1_faces_entry_list, xm1_faces_list, 4",
    "entry xm1_faces_entry_cancel, xm1_faces_cancel, 13",
    "entry xm1_faces_entry_find_names, xm1_faces_no_names, 4",
    "entry xm1_faces_entry_load, xm1_faces_load, 14",
    "entry xm1_faces_entry_set_name, xm1_faces_no_names, 4",
    ".section .text.task,\"ax\",%progbits",
    "entry xm1_faces_entry_task, xm1_faces_task, 1",
    ".section .text.root_list,\"ax\",%progbits",
    "entry xm1_faces_entry_root_list, xm1_faces_list, 1",
    ".section .text.root_reset,\"ax\",%progbits",
    "entry xm1_faces_entry_root_reset, xm1_faces_reset, 1",
    ".purgem entry",
    ".text",
);

extern "C" fn quiet_ended() { STATE.quiet.store(true, Ordering::Release); }

/// A request that is done, and its result. Its completion asks for the list, more than 1,700 bytes deep, so the task calls it
/// from its loop, when nothing else is on its stack.
type Ended = Option<(extern "C" fn(i32), i32)>;

fn complete(ended: Ended) {
    if let Some((completion, result)) = ended { completion(result); }
}

fn ended(completion: Completion, result: i32) -> Ended { completion.map(|completion| (completion, result)) }

fn code(result: Result<(), Refusal>) -> i32 { if result.is_ok() { DONE } else { REFUSED } }

#[repr(C)]
struct Start { completion: Completion, front_only: u32, names: u32, classifiers: u32 }
#[repr(C)]
struct Load { completion: Completion, classifiers: u32 }

fn classifiers(set: u32) -> Option<Classifiers> {
    [Classifiers::First, Classifiers::Second, Classifiers::Third].into_iter().nth(set as usize)
}

#[no_mangle]
extern "C" fn xm1_faces_task(_: *const c_void) -> ! {
    begin();
    loop {
        let mut body = [0; 4];
        let mut message = Received { code: 0, from: 0, to: 0, bytes: 0, body: &mut body };
        let received = unsafe { xm1_faces_receive(TASK, &mut message, patience()) } == 0;
        let ended = if received { handle(message.code, &body) }
            // The queue was full when the search ended.
            else if STATE.finished.load(Ordering::Acquire) { collect() }
            else { None };
        complete(ended);
        complete(give_up_late());
    }
}

#[inline(never)]
fn begin() {
    let mut guard = Guard;
    // SAFETY: nobody else takes `shared` before `ready`. All of it may be zero: every enumeration has a first variant, and
    // nothing in it is a reference. Zero need not be `None`.
    unsafe { STATE.shared.get().write_bytes(0, 1) };
    let Shared { completion, interrupt, gate, timer, loaded, assets, .. } = guard.shared();
    (*completion, *interrupt, *gate, *timer, *loaded, *assets) = (None, 0, 0, 0, None, false);
    let (session, mut machine) = guard.split();
    session.begin(&|Item(item)| unsafe { xm1_faces_configuration(item.into()) } as u8, &mut machine);
    drop(guard);
    STATE.ready.store(true, Ordering::Release);
}

/// Until the search has taken too long.
fn patience() -> i32 {
    if STATE.searching.load(Ordering::Acquire) { LONGEST_SEARCH.saturating_sub(searched_for()).max(1) as i32 } else { FOREVER }
}

#[inline(never)]
fn give_up_late() -> Ended {
    if !STATE.searching.load(Ordering::Acquire) || searched_for() < LONGEST_SEARCH || STATE.finished.load(Ordering::Acquire) { return None; }
    let mut guard = Guard::wait();
    let (session, mut machine) = guard.split();
    session.cancel(&mut machine);
    STATE.searching.store(false, Ordering::Release);
    let completion = guard.shared().completion;
    drop(guard);
    unsafe { (*STATE.telemetry.get()).given_up += 1 };
    ended(completion, DONE)
}

/// `body` holds what the code's sender gave.
#[inline(never)]
fn handle(code_word: u16, body: &Body) -> Ended {
    let body: *const c_void = (&raw const *body).cast();
    match Code::of(code_word) {
        Some(Code::Ended) => collect(),
        Some(Code::Cancel) => {
            let completion = unsafe { body.cast::<Completion>().read() };
            let mut guard = Guard::wait();
            let (session, mut machine) = guard.split();
            session.cancel(&mut machine);
            STATE.searching.store(false, Ordering::Release);
            drop(guard);
            ended(completion, DONE)
        }
        Some(Code::Start) => {
            let Start { completion, front_only, classifiers: set, .. } = unsafe { body.cast::<Start>().read() };
            let mut guard = Guard::wait();
            let (session, mut machine) = guard.split();
            let result = classifiers(set).map_or(REFUSED, |set| code(session.start(&mut machine, set, front_only == 1)));
            drop(guard);
            ended(completion, result)
        }
        Some(Code::Load) => {
            let Load { completion, classifiers: set } = unsafe { body.cast::<Load>().read() };
            let mut guard = Guard::wait();
            let (session, mut machine) = guard.split();
            let result = classifiers(set).map_or(REFUSED, |set| code(session.load(&mut machine, set)));
            drop(guard);
            ended(completion, result)
        }
        Some(Code::Searching) | None => None,
    }
}

/// A search that was cancelled may still have ended: its message then finds no mark, or no search.
#[inline(never)]
fn collect() -> Ended {
    if !STATE.finished.swap(false, Ordering::AcqRel) { return None; }
    let mut guard = Guard::wait();
    if guard.shared().session.state != State::Searching { return None; }
    let took = searched_for();
    let longest = unsafe { &raw mut (*STATE.telemetry.get()).longest_search };
    unsafe { longest.write(longest.read().max(took)) };
    let (session, mut machine) = guard.split();
    if STATE.quiet.swap(false, Ordering::AcqRel) { session.quiet(); }
    session.collect(&mut machine);
    STATE.searching.store(false, Ordering::Release);
    let completion = guard.shared().completion;
    drop(guard);
    ended(completion, DONE)
}

/// # Safety
///
/// `request` has the three words of stock's callers: front only, names, classifiers.
#[no_mangle]
unsafe extern "C" fn xm1_faces_start(request: *const [u32; 3], completion: Completion) -> i32 {
    let [front_only, names, classifiers] = unsafe { request.read() };
    ask(Code::Start, &Start { completion, front_only, names, classifiers })
}

#[no_mangle]
extern "C" fn xm1_faces_load(classifiers: u32, completion: Completion) -> i32 { ask(Code::Load, &Load { completion, classifiers }) }

#[no_mangle]
extern "C" fn xm1_faces_cancel(completion: Completion) -> i32 { ask(Code::Cancel, &completion) }

#[repr(C)]
pub struct StockRequest { still: u32, together: u32, unused: u32, score: u8 }
#[repr(C)]
pub struct StockPicture { address: u32, origin: [u16; 2], size: [u16; 2], gain: u16, threshold: u8 }

/// # Safety
///
/// Both are null or as stock's callers make them.
#[no_mangle]
unsafe extern "C" fn xm1_faces_search(request: *const StockRequest, picture: *const StockPicture, completion: Completion) -> i32 {
    let (Some(request), Some(picture)) = (unsafe { request.as_ref() }, unsafe { picture.as_ref() }) else { return REFUSED };
    if request.still > 1 || request.together > 1 { return REFUSED; }
    let Some(mut guard) = Guard::take() else { return REFUSED };
    let pair = |[x, y]: [u16; 2]| Pair { x, y };
    let request = Request {
        search: Search { picture: picture.address, origin: pair(picture.origin), size: pair(picture.size), gain: picture.gain, threshold: picture.threshold },
        still: request.still != 0,
        together: request.together != 0,
        score: request.score,
    };
    let shared = guard.shared();
    if !matches!(shared.session.state, State::Ready | State::Done) { return REFUSED; }
    shared.completion = completion;
    STATE.started.store(ticks(), Ordering::Relaxed);
    STATE.finished.store(false, Ordering::Release);
    let (session, mut machine) = guard.split();
    let result = session.search(&mut machine, request);
    if result.is_ok() {
        STATE.begun.store(true, Ordering::Release);
        STATE.searching.store(true, Ordering::Release);
    }
    drop(guard);
    if result.is_err() { return REFUSED; }
    unsafe { (*STATE.telemetry.get()).searches += 1 };
    ask(Code::Searching, &());
    DONE
}

#[no_mangle]
extern "C" fn xm1_faces_reset() -> i32 {
    let Some(mut guard) = Guard::take() else { return REFUSED };
    let (session, mut machine) = guard.split();
    let result = session.reset(&mut machine);
    if result.is_ok() { STATE.begun.store(false, Ordering::Release); }
    code(result)
}

#[no_mangle]
extern "C" fn xm1_faces_close() -> i32 {
    let Some(mut guard) = Guard::take() else { return REFUSED };
    let (session, mut machine) = guard.split();
    let result = session.close(&mut machine);
    if result.is_ok() { STATE.begun.store(false, Ordering::Release); }
    code(result)
}

/// # Safety
///
/// `query` and `answer` are as stock's callers make them.
#[no_mangle]
unsafe extern "C" fn xm1_faces_list(purpose: u32, query: *const [u16; 12], answer: *mut [u8; answer::BYTES]) -> i32 {
    let Some(mut guard) = Guard::take() else { return if STATE.begun.load(Ordering::Acquire) { COLLECTING } else { NOTHING_YET } };
    let Some(purpose) = Purpose::new(purpose) else { return REFUSED };
    let [x, y, width, height, all, down, left, top, wide, high, cut, cut_down] = unsafe { query.read_unaligned() };
    let part = |x, y, width, height| Rectangle { corner: Pair { x, y }, extent: Pair { x: width, y: height } };
    let query = Query { visible: part(x, y, width, height), size: Pair { x: all, y: down }, enlarged: part(left, top, wide, high), cut_to: Pair { x: cut, y: cut_down } };
    match guard.shared().session.list(purpose, &query) {
        Ok(faces) => {
            answer::write(faces, purpose, unsafe { &mut *answer });
            DONE
        }
        Err(Refusal::NothingYet) => NOTHING_YET,
        Err(Refusal::State | Refusal::Setting | Refusal::Camera) => REFUSED,
    }
}

/// Recognition by name is not in the camera.
#[no_mangle]
extern "C" fn xm1_faces_no_names() -> i32 { REFUSED }
