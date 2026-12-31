use crate::channels::{self, Board, Callback, Channel, State, Telemetry};
use crate::settings::{self, ColourMatrix, Count, CountWords, Parts, PointWords, Scaling, SelectorWords, Threshold};
use crate::windows::{self, pairs, BankWords, GridWords, SegmentWords, SpanWindow, WindowSpan};
use bounded_wait::{camera, Timer};
use core::cell::UnsafeCell;
use core::mem::{transmute, MaybeUninit};
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use image_blocks::{Error, Handle, Waiting, Waits};
use xm1_saclac_imaging::auto::{self, Caller, GridId, Selectors, Source, Window};
use xm1_saclac_imaging::driver::{Client, Event, Fault, Isp, Operation, Record, Refusal, Register, SessionId, Unit};

const REGISTERS: u32 = 0xfff1_8000;

extern "C" {
    fn xm1_image_statistics_enter_critical() -> u32;
    fn xm1_image_statistics_leave_critical(saved: u32);
    fn xm1_image_statistics_allocate_handle(index: u32, count: u32, handles: *mut Handle) -> i32;
    fn xm1_image_statistics_attach_interrupt(pad: u32, handler: extern "C" fn(), handle: *mut Handle) -> i32;
    fn xm1_image_statistics_detach_interrupt(handle: Handle) -> i32;
}

#[repr(transparent)]
struct Shared<T>(UnsafeCell<MaybeUninit<T>>);
// SAFETY: every access is inside the cross-core critical section.
unsafe impl<T> Sync for Shared<T> {}
#[link_section = ".bss.state"]
static STATE: Shared<State> = Shared(UnsafeCell::new(MaybeUninit::uninit()));
#[link_section = ".bss.telemetry"]
static TELEMETRY: Shared<Telemetry> = Shared(UnsafeCell::new(MaybeUninit::uninit()));
#[link_section = ".bss.state"]
static CALLBACKS: [AtomicU32; Channel::COUNT] = [const { AtomicU32::new(0) }; Channel::COUNT];

struct Camera;
impl Camera {
    fn telemetry(&mut self, act: impl FnOnce(&mut Telemetry)) {
        self.exclusive(|_| act(unsafe { (*TELEMETRY.0.get()).assume_init_mut() }));
    }
    fn count_refusal(&mut self) { self.telemetry(|telemetry| telemetry.refused = telemetry.refused.saturating_add(1)); }
}
impl Timer for Camera {
    fn count(&mut self) -> u32 { camera::count() }
    fn reload(&mut self) -> u32 { camera::reload() }
}
impl Waiting for Camera {
    fn note(&mut self, act: impl FnOnce(&mut Waits)) { self.telemetry(|telemetry| act(&mut telemetry.waits)); }
}
fn address(register: Register) -> u32 {
    // `auto` names no register of the other two units.
    let (Register::Auto(offset) | Register::Raid0(offset) | Register::Mvrec(_, offset)) = register;
    REGISTERS + u32::from(offset)
}
impl Isp for Camera {
    fn read(&mut self, register: Register) -> u32 { unsafe { read_volatile(address(register) as *const u32) } }
    fn write(&mut self, register: Register, value: u32) { unsafe { write_volatile(address(register) as *mut u32, value) } }
    /// A block nobody holds: stock's callers go on after a refused session.
    fn record(&mut self, _: Unit) -> Record { Record { holder: Client::NONE, operation: Operation::RELEASED, active: None, next: SessionId(1) } }
    fn set_record(&mut self, _: Unit, _: Record) {}
    fn note(&mut self, _: Unit, _: Operation) {}
    fn log(&mut self, event: Event) {
        if let Event::Refused { fault: Fault::Parameter, .. } = event { self.count_refusal(); }
    }
    fn exclusive<R>(&mut self, body: impl FnOnce(&mut Self) -> R) -> R {
        unsafe {
            let saved = xm1_image_statistics_enter_critical();
            let result = body(self);
            xm1_image_statistics_leave_critical(saved);
            result
        }
    }
}
impl Board for Camera {
    /// After `xm1_image_statistics_start_up`.
    fn locked<T>(&mut self, act: impl FnOnce(&mut State) -> T) -> T { self.exclusive(|_| act(unsafe { (*STATE.0.get()).assume_init_mut() })) }
    fn callback(&mut self, channel: Channel) -> Option<Callback> { Callback::new(CALLBACKS[channel.index()].load(Relaxed)) }
    fn set_callback(&mut self, channel: Channel, callback: Option<Callback>) { CALLBACKS[channel.index()].store(callback.map_or(0, Callback::get), Relaxed); }
    fn attach_interrupt(&mut self) -> Option<Handle> {
        let mut handle = 0;
        (unsafe { xm1_image_statistics_attach_interrupt(0x30, xm1_image_statistics_interrupt, &mut handle) } == 0).then_some(handle)
    }
    fn detach_interrupt(&mut self, handle: Handle) { unsafe { xm1_image_statistics_detach_interrupt(handle) }; }
}

#[inline(never)]
fn answer(result: Result<(), Error>) -> i32 {
    match result {
        Ok(()) => 0,
        Err(error) => {
            if error == Error::Argument { Camera.count_refusal(); }
            error as i32
        }
    }
}
/// `auto` has logged the refusal.
fn logged(result: Result<(), Refusal>) -> i32 { if result.is_ok() { 0 } else { Error::Argument as i32 } }
const CALLER: Caller = Caller { client: Client::NONE, session: None };

/// Stock's session: who asks, and the handle.
#[repr(C)]
pub struct Session { caller: u32, handle: Handle }

/// Once, before any other entry.
#[no_mangle]
extern "C" fn xm1_image_statistics_start_up() {
    Camera.exclusive(|_| unsafe {
        (*STATE.0.get()).write(State::new());
        (*TELEMETRY.0.get()).write(Telemetry::new());
    });
    for callback in &CALLBACKS { callback.store(0, Relaxed); }
}

/// # Safety
///
/// `session` is valid. The same holds for the pointers of all entries below: each is valid for its type.
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_acquire(session: *mut Session) -> i32 {
    let (handle, result) = match Camera.locked(|state| state.session.acquire()) { Ok(handle) => (handle, 0), Err(handle) => (handle, Error::Handle as i32) };
    unsafe { (*session).handle = handle };
    result
}
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_release(session: *const Session) -> i32 {
    let handle = unsafe { (*session).handle };
    answer(Camera.locked(|state| state.session.release(handle)))
}
#[no_mangle]
extern "C" fn xm1_image_statistics_stop_all(_: *const Session) -> i32 { answer(channels::stop_all(&mut Camera)) }

#[no_mangle]
extern "C" fn xm1_image_statistics_switch_parts(_: *const Session, on: u32, parts: u32) -> i32 { answer(Parts::parse(parts).map(|parts| parts.switch(&mut Camera, on != 0))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_write_selectors(_: *const Session, words: *const SelectorWords) -> i32 {
    let words = unsafe { &*words };
    let source = match words.source { 0 => Source::First, 1 => Source::Second, 2 => Source::Third, _ => return answer(Err(Error::Argument)) };
    let selectors = Selectors { fields: [words.first, words.second, words.third as u8, words.fourth as u8], source, source_enabled: words.enabled != 0 };
    auto::set_selectors(&mut Camera, CALLER, selectors);
    0
}

fn write_grid(id: GridId, words: &GridWords) -> i32 { logged(auto::set_grid(&mut Camera, CALLER, id, (*words).into())) }
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_write_first_grid(_: *const Session, words: *const GridWords) -> i32 { write_grid(GridId::First, unsafe { &*words }) }
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_read_first_grid(_: *const Session, words: *mut GridWords) -> i32 {
    unsafe { windows::read_grid(&mut Camera, GridId::First).answer(&mut *words) };
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_write_second_grid(_: *const Session, words: *const GridWords) -> i32 { write_grid(GridId::Second, unsafe { &*words }) }
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_read_second_grid(_: *const Session, words: *mut GridWords) -> i32 {
    unsafe { windows::read_grid(&mut Camera, GridId::Second).answer(&mut *words) };
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_write_third_grid(_: *const Session, words: *const GridWords) -> i32 { write_grid(GridId::Third, unsafe { &*words }) }
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_read_third_grid(_: *const Session, words: *mut GridWords) -> i32 {
    unsafe { windows::read_grid(&mut Camera, GridId::Third).answer(&mut *words) };
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_write_first_bank(_: *const Session, words: *const BankWords) -> i32 { logged(auto::set_first_bank(&mut Camera, CALLER, &pairs(unsafe { &*words }))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_read_first_bank(_: *const Session, words: *mut BankWords) -> i32 {
    windows::read_first_bank(&mut Camera, unsafe { &mut *words });
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_write_second_bank(_: *const Session, words: *const BankWords) -> i32 { logged(auto::set_second_bank(&mut Camera, CALLER, &pairs(unsafe { &*words }))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_read_second_bank(_: *const Session, words: *mut BankWords) -> i32 {
    windows::read_second_bank(&mut Camera, unsafe { &mut *words });
    0
}

#[inline(never)]
fn write_window(window: Window) -> i32 { logged(auto::set_window(&mut Camera, CALLER, window)) }
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_write_exposure_window(_: *const Session, words: *const [SegmentWords; 2]) -> i32 { write_window(Window::First(unsafe { *words }.map(Into::into))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_read_exposure_window(_: *const Session, words: *mut [SegmentWords; 2]) -> i32 {
    unsafe { *words = windows::read_exposure_window(&mut Camera) };
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_write_column_window(_: *const Session, words: *const SpanWindow) -> i32 {
    let SpanWindow { columns, rows } = unsafe { *words };
    write_window(Window::Second(columns.into(), rows.into()))
}
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_read_column_window(_: *const Session, words: *mut SpanWindow) -> i32 {
    unsafe { windows::read_column_window(&mut Camera).answer(&mut *words) };
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_write_row_window(_: *const Session, words: *const WindowSpan) -> i32 {
    let WindowSpan { columns, rows } = unsafe { *words };
    write_window(Window::Third(columns.into(), rows.into()))
}
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_read_row_window(_: *const Session, words: *mut WindowSpan) -> i32 {
    unsafe { windows::read_row_window(&mut Camera).answer(&mut *words) };
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_write_contrast_window(_: *const Session, words: *const [SegmentWords; 2]) -> i32 { write_window(Window::Fourth(unsafe { *words }.map(Into::into))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_read_contrast_window(_: *const Session, words: *mut [SegmentWords; 2]) -> i32 {
    unsafe { *words = windows::read_contrast_window(&mut Camera) };
    0
}

#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_write_scaling(_: *const Session, scaling: *const Scaling) -> i32 {
    unsafe { *scaling }.write(&mut Camera);
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_read_scaling(_: *const Session, scaling: *mut Scaling) -> i32 {
    unsafe { Scaling::read(&mut Camera).answer(&mut *scaling) };
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_write_colour_matrix(_: *const Session, matrix: *const ColourMatrix) -> i32 { answer(unsafe { &*matrix }.write(&mut Camera)) }
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_read_colour_matrix(_: *const Session, matrix: *mut ColourMatrix) -> i32 {
    unsafe { ColourMatrix::read(&mut Camera).answer(&mut *matrix) };
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_write_weights(_: *const Session, weights: *const [u8; 3]) -> i32 { answer(settings::write_weights(&mut Camera, unsafe { *weights })) }
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_read_weights(_: *const Session, weights: *mut [u8; 3]) -> i32 {
    unsafe { *weights = settings::read_weights(&mut Camera) };
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_write_point(_: *const Session, words: *const PointWords) -> i32 { answer(unsafe { *words }.write(&mut Camera)) }

fn write_threshold(threshold: Threshold, value: u32) -> i32 {
    settings::write_threshold(&mut Camera, threshold, value);
    0
}
#[no_mangle]
extern "C" fn xm1_image_statistics_write_threshold_1(_: *const Session, value: u32) -> i32 { write_threshold(Threshold::First, value) }
#[no_mangle]
extern "C" fn xm1_image_statistics_write_threshold_2(_: *const Session, value: u32) -> i32 { write_threshold(Threshold::Second, value) }
#[no_mangle]
extern "C" fn xm1_image_statistics_write_threshold_3(_: *const Session, value: u32) -> i32 { write_threshold(Threshold::Third, value) }
#[no_mangle]
extern "C" fn xm1_image_statistics_write_threshold_4(_: *const Session, value: u32) -> i32 { write_threshold(Threshold::Fourth, value) }
#[no_mangle]
extern "C" fn xm1_image_statistics_write_threshold_5(_: *const Session, value: u32) -> i32 { write_threshold(Threshold::Fifth, value) }
#[no_mangle]
extern "C" fn xm1_image_statistics_write_threshold_6(_: *const Session, value: u32) -> i32 { write_threshold(Threshold::Sixth, value) }
#[no_mangle]
extern "C" fn xm1_image_statistics_write_contrast_threshold(_: *const Session, value: u32) -> i32 { write_threshold(Threshold::Contrast, value) }
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_write_three(_: *const Session, values: *const [u32; 3]) -> i32 {
    settings::write_three(&mut Camera, unsafe { &*values });
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_write_exposure_count(_: *const Session, words: *const CountWords) -> i32 { answer(unsafe { *words }.write(&mut Camera, Count::Exposure)) }
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_write_contrast_count(_: *const Session, words: *const CountWords) -> i32 { answer(unsafe { *words }.write(&mut Camera, Count::Contrast)) }

fn open_channel(number: u32) -> Result<Handle, Error> {
    let channel = Channel::new(number).ok_or(Error::Argument)?;
    Camera.locked(|state| state.open(channel, |index, handles| unsafe { xm1_image_statistics_allocate_handle(index as u32, handles.len() as u32, handles.as_mut_ptr()) == 0 }))
}
#[no_mangle]
unsafe extern "C" fn xm1_image_statistics_open_channel(number: u32, handle: *mut Handle) -> i32 { answer(open_channel(number).map(|opened| unsafe { *handle = opened })) }
#[no_mangle]
extern "C" fn xm1_image_statistics_close_channel(handle: Handle) -> i32 { answer(Camera.locked(|state| state.close(handle))) }
#[no_mangle]
extern "C" fn xm1_image_statistics_start_channel(handle: Handle, callback: u32) -> i32 { answer(channels::start(&mut Camera, handle, Callback::new(callback))) }
#[no_mangle]
extern "C" fn xm1_image_statistics_stop_channel(handle: Handle) -> i32 { answer(channels::stop(&mut Camera, handle)) }

#[no_mangle]
extern "C" fn xm1_image_statistics_interrupt() {
    for callback in channels::serve(&mut Camera).into_iter().flatten() {
        // SAFETY: a caller of `xm1_image_statistics_start_channel` gave the address of its function.
        unsafe { transmute::<usize, extern "C" fn()>(callback.get() as usize)() };
    }
}
