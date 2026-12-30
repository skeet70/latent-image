use crate::clocks::{AvUser, Board, Clock, Clocks, Error, Handle, Level, PerformanceUser, Register, Requester};
use crate::gates::{Gate, LINES};
use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use core::ptr::{read_volatile, write_volatile};

const REGISTERS: u32 = 0xfff8_8000;
/// The kernel's tick timer counts up to its reload value.
const TIMER_COUNT: u32 = 0xfff9_1000;
const TIMER_RELOAD: u32 = 0xfff9_1004;
const KEEP_GATES_OPEN: u32 = 0x1979_0515;

extern "C" {
    static xm1_clocks_keep_gates_open: u32;
    fn xm1_clocks_enter_critical() -> u32;
    fn xm1_clocks_leave_critical(saved: u32);
    fn xm1_clocks_allocate_handle(index: u32, count: u32, handles: *mut u32) -> i32;
}

struct Camera;
impl Board for Camera {
    fn read(&mut self, register: Register) -> u32 { unsafe { read_volatile((REGISTERS + register.offset()) as *const u32) } }
    fn write(&mut self, register: Register, value: u32) { unsafe { write_volatile((REGISTERS + register.offset()) as *mut u32, value) } }
    fn allocate(&mut self, gate: Gate, handles: &mut [Handle; LINES.len()]) {
        unsafe { xm1_clocks_allocate_handle(gate.index() as u32, LINES.len() as u32, handles.as_mut_ptr()) };
    }
    fn keeps_gates_open(&mut self) -> bool { unsafe { read_volatile(&raw const xm1_clocks_keep_gates_open) == KEEP_GATES_OPEN } }
    fn count(&mut self) -> u32 { unsafe { read_volatile(TIMER_COUNT as *const u32) } }
    fn elapsed(&mut self, earlier: u32) -> (u32, u32) {
        let now = self.count();
        let reload = if now < earlier { unsafe { read_volatile(TIMER_RELOAD as *const u32) } } else { 0 };
        (now.wrapping_sub(earlier).wrapping_add(reload), now)
    }
}

#[repr(transparent)]
struct Shared(UnsafeCell<MaybeUninit<Clocks>>);
// SAFETY: every access is inside the cross-core critical section.
unsafe impl Sync for Shared {}
static STATE: Shared = Shared(UnsafeCell::new(MaybeUninit::uninit()));

/// After `xm1_clocks_start`.
fn exclusively<T>(act: impl FnOnce(&mut Clocks) -> T) -> T {
    unsafe {
        let saved = xm1_clocks_enter_critical();
        let result = act((*STATE.0.get()).assume_init_mut());
        xm1_clocks_leave_critical(saved);
        result
    }
}
fn status(result: Option<Result<(), Error>>) -> i32 {
    match result { Some(Ok(())) => 0, Some(Err(error)) => error as i32, None => Error::Argument as i32 }
}

#[no_mangle]
extern "C" fn xm1_clocks_start() {
    unsafe {
        let saved = xm1_clocks_enter_critical();
        // All zero is a cleared state.
        STATE.0.get().write_bytes(0, 1);
        (*STATE.0.get()).assume_init_mut().start();
        xm1_clocks_leave_critical(saved);
    }
}

#[no_mangle]
extern "C" fn xm1_clocks_request_performance(user: u32, level: u32) -> i32 {
    let (Some(user), Some(level)) = (PerformanceUser::new(user), Level::new(level).filter(|level| *level <= Level::FULL)) else { return Error::Argument as i32 };
    exclusively(|clocks| clocks.request_performance(&mut Camera, user, level));
    0
}
/// # Safety
///
/// `level` is writable.
#[no_mangle]
unsafe extern "C" fn xm1_clocks_performance_limit(level: *mut u32) -> i32 {
    unsafe { level.write(8) };
    0
}

/// `place` holds the clock in its second byte and a number below 19 in its first, which selects nothing.
#[no_mangle]
extern "C" fn xm1_clocks_request_level(place: u32, requester: u32, level: u32) -> i32 {
    if place & 0xff > 18 { return Error::Argument as i32; }
    status((|| {
        let (clock, requester, level) = (Clock::new(place >> 8 & 0xff)?, Requester::new(requester)?, Level::new(level)?);
        Some(exclusively(|clocks| clocks.request(&mut Camera, clock, requester, level)))
    })())
}
#[no_mangle]
extern "C" fn xm1_clocks_set_limit(clock: u32, level: u32) -> i32 {
    status((|| {
        let (clock, level) = (Clock::new(clock)?, Level::new(level)?);
        Some(exclusively(|clocks| clocks.set_limit(&mut Camera, clock, level)))
    })())
}

/// # Safety
///
/// `handle` is writable.
#[no_mangle]
unsafe extern "C" fn xm1_clocks_open_gate(gate: u32, handle: *mut Handle) -> i32 {
    status(Gate::new(gate).map(|gate| exclusively(|clocks| clocks.open(&mut Camera, gate).map(|opened| unsafe { handle.write(opened) }))))
}
#[no_mangle]
extern "C" fn xm1_clocks_close_gate(handle: Handle) -> i32 { status(Some(exclusively(|clocks| clocks.close(&mut Camera, handle)))) }

/// Stock's callers drop the result. Its display takes `user` from a table and would go on without a clock; its sensor passes 0.
#[no_mangle]
extern "C" fn xm1_clocks_set_av_clock(user: u32, on: u32) -> i32 {
    let user = AvUser::new(user);
    match user.map(|user| exclusively(|clocks| clocks.set_av_clock(&mut Camera, user, on == 1))) {
        Some(Ok(())) => 0,
        Some(Err(error)) if user == Some(AvUser::Sensor) => error as i32,
        _ => panic!(),
    }
}
