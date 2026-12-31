use crate::control::{self, Grade};
use core::cell::UnsafeCell;
use image_blocks::imaging::{self, logged, on_request, Blocks, Place, SessionWords};
use image_blocks::{await_device, Handle, Telemetry};
use xm1_saclac_imaging::driver::{Client, Exclusion, ParameterFault, Unit};
use xm1_saclac_imaging::raid0::{self, Shift, Stage};
use xm1_saclac_imaging::stock::arguments::{raid0 as words, GuestMemory, StockMemory};

extern "C" {
    fn xm1_image_levels_enter_critical() -> u32;
    fn xm1_image_levels_leave_critical(saved: u32);
}

#[repr(transparent)]
struct Shared<T>(UnsafeCell<T>);
// SAFETY: every access is inside the cross-core critical section.
unsafe impl<T> Sync for Shared<T> {}
/// Loaded with the image, in the space the entries leave.
#[link_section = ".data.telemetry"]
static TELEMETRY: Shared<Telemetry> = Shared(UnsafeCell::new(Telemetry::new()));

#[derive(Clone, Copy)]
struct Site;
impl Exclusion for Site {
    fn run<R>(&self, body: impl FnOnce() -> R) -> R {
        unsafe {
            let saved = xm1_image_levels_enter_critical();
            let result = body();
            xm1_image_levels_leave_critical(saved);
            result
        }
    }
}
impl Place for Site {
    fn telemetry(self, act: impl FnOnce(&mut Telemetry)) { self.run(|| act(unsafe { &mut *TELEMETRY.0.get() })); }
}
const fn camera() -> Blocks<Site> { Blocks::new(Site) }

const UNIT: Unit = Unit::Raid0;

/// 100 ms, in ticks of 10 ms. No time has been measured on a camera; `Telemetry` measures it.
const LIMIT: u32 = 10;

/// # Safety
///
/// `session` is valid. The same holds for the addresses of all entries below: each is valid for what its reader in
/// `arguments::raid0` takes there.
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_acquire(session: *mut SessionWords) -> i32 { imaging::acquire(&mut camera(), UNIT, unsafe { &mut *session }) }
#[no_mangle]
extern "C" fn xm1_image_levels_release(caller: u32, handle: Handle) -> i32 { imaging::release(&mut camera(), UNIT, caller, handle) }
#[no_mangle]
extern "C" fn xm1_image_levels_reset(_: *const SessionWords) -> i32 {
    control::begin_reset(&mut camera());
    await_device(&mut camera(), LIMIT, control::is_reset).map_or_else(|error| error as i32, |()| 0)
}

/// A request the block takes whole or not at all.
fn set<T>(request: Result<T, ParameterFault>, act: impl FnOnce(&mut Blocks<Site>, T)) -> i32 {
    on_request(&mut camera(), request, |isp, request| { act(isp, request); Ok(()) })
}
fn set_stage(stage: Stage, at: u32) -> i32 { set(words::stage_mode(stage, StockMemory.word(at)), |isp, mode| raid0::set_stage(isp, stage, mode)) }
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_write_first_stage(_: *const SessionWords, at: u32) -> i32 { set_stage(Stage::First, at) }
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_write_second_stage(_: *const SessionWords, at: u32) -> i32 { set_stage(Stage::Second, at) }
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_write_third_stage(_: *const SessionWords, at: u32) -> i32 { set_stage(Stage::Third, at) }
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_write_fourth_stage(_: *const SessionWords, at: u32) -> i32 { set_stage(Stage::Fourth, at) }
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_write_gates(_: *const SessionWords, at: u32) -> i32 { set(words::gates([StockMemory.word(at), StockMemory.word(at + 4)]), raid0::set_gates) }
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_read_gates(_: *const SessionWords, gates: *mut [u32; 2]) -> i32 {
    let raid0::Gates { first, second } = raid0::gates(&mut camera());
    unsafe { *gates = [first.into(), second.into()] };
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_write_path(_: *const SessionWords, at: u32) -> i32 { set(words::path([StockMemory.word(at), StockMemory.word(at + 4)]), raid0::set_path) }
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_read_path(_: *const SessionWords, path: *mut [u32; 2]) -> i32 {
    let raid0::Path { source, enabled } = raid0::path(&mut camera());
    unsafe { *path = [source as u32, enabled.into()] };
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_write_grade(_: *const SessionWords, at: u32) -> i32 {
    match Grade::new(StockMemory.word(at)) {
        Some(grade) => { control::set_grade(&mut camera(), grade); 0 }
        None => camera().refused(),
    }
}

const CALLER: Client = Client::NONE;
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_write_origin(_: *const SessionWords, at: u32) -> i32 { logged(raid0::set_origin(&mut camera(), CALLER, words::origin(&StockMemory, at))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_write_format(_: *const SessionWords, at: u32) -> i32 { logged(raid0::set_format(&mut camera(), CALLER, words::format(&StockMemory, at))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_write_extent(_: *const SessionWords, at: u32) -> i32 { logged(raid0::set_extent(&mut camera(), CALLER, words::extent(&StockMemory, at))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_write_division(_: *const SessionWords, at: u32) -> i32 {
    on_request(&mut camera(), words::division(&StockMemory, at), |isp, division| raid0::set_division(isp, CALLER, division))
}
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_write_gate(_: *const SessionWords, at: u32) -> i32 { set(words::gate(StockMemory.word(at)), raid0::set_gate) }
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_read_gate(_: *const SessionWords, enabled: *mut u32) -> i32 {
    unsafe { *enabled = raid0::gate(&mut camera()).into() };
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_write_points(_: *const SessionWords, at: u32) -> i32 {
    on_request(&mut camera(), words::points(&StockMemory, at), |isp, (points, shift): (&[u32], Shift)| raid0::set_points(isp, CALLER, points, shift))
}
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_write_pairs(_: *const SessionWords, at: u32) -> i32 {
    on_request(&mut camera(), words::pairs(&StockMemory, at), |isp, (entries, shift): (&[u32], u16)| raid0::set_pairs(isp, CALLER, entries, shift))
}
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_write_area(_: *const SessionWords, at: u32) -> i32 { logged(raid0::set_area(&mut camera(), CALLER, words::area(&StockMemory, at))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_write_block(_: *const SessionWords, at: u32) -> i32 { logged(raid0::set_block(&mut camera(), CALLER, words::block(&StockMemory, at))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_write_output(_: *const SessionWords, at: u32) -> i32 { set(words::output(StockMemory.word(at)), raid0::set_output) }
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_read_output(_: *const SessionWords, enabled: *mut u32) -> i32 {
    unsafe { *enabled = raid0::output(&mut camera()).into() };
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_write_window(_: *const SessionWords, at: u32) -> i32 { logged(raid0::set_window(&mut camera(), CALLER, words::window(&StockMemory, at))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_load_curves(_: *const SessionWords, at: u32) -> i32 {
    raid0::load_curves(&mut camera(), words::curves(&StockMemory, at));
    0
}

/// Stock's words for a mode. The caller's structure keeps what lies behind the level.
#[repr(C)]
pub struct ModeWords { enabled: u32, level: u8 }
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_write_mode(_: *const SessionWords, mode: *const ModeWords) -> i32 {
    let ModeWords { enabled, level } = unsafe { &*mode };
    set(words::mode(*enabled, *level), raid0::set_mode)
}
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_read_mode(_: *const SessionWords, mode: *mut ModeWords) -> i32 {
    let raid0::Mode { enabled, level } = raid0::mode(&mut camera());
    let mode = unsafe { &mut *mode };
    (mode.enabled, mode.level) = (enabled.into(), level);
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_write_second_window(_: *const SessionWords, at: u32) -> i32 { logged(raid0::set_second_window(&mut camera(), CALLER, words::second_window(&StockMemory, at))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_write_second_extent(_: *const SessionWords, at: u32) -> i32 { logged(raid0::set_second_extent(&mut camera(), CALLER, words::second_extent(&StockMemory, at))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_load_rotated(_: *const SessionWords, at: u32) -> i32 {
    raid0::load_rotated(&mut camera(), words::rotated(&StockMemory, at));
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_load_first_tables(_: *const SessionWords, at: u32) -> i32 {
    raid0::load_first_tables(&mut camera(), words::table_set(&StockMemory, at));
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_levels_load_second_tables(_: *const SessionWords, at: u32) -> i32 {
    raid0::load_second_tables(&mut camera(), words::table_set(&StockMemory, at));
    0
}
