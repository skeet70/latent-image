use crate::channels::{self, Board, Callback, Channel, Interrupt, Memory, MemoryWords, Output, OutputWords, State};
use crate::link::{Link, Transfer, TransferWords};
use crate::planes::{Access, Area, Plane, PlaneWords, Update};
use crate::registers::{Device, Register};
use image_blocks::{flag, Error, Half, Handle, Waiting, Waits};
use crate::routing::{self, DeliveredFormat, Monitor, Routing, SensorFormat, Sync as Synchronization};
use crate::timing::{Generator, Mode, Period, PeriodWords, Slot};
use crate::windows::{self, Frame, RegionControl, Window};
use bounded_wait::{camera, Timer};
use core::cell::UnsafeCell;
use core::mem::{transmute, MaybeUninit};
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

const REGISTERS: u32 = 0xfff1_0000;
const REPLY_BYTES: usize = 6;

extern "C" {
    fn xm1_image_input_enter_critical() -> u32;
    fn xm1_image_input_leave_critical(saved: u32);
    fn xm1_image_input_allocate_handle(index: u32, count: u32, handles: *mut Handle) -> i32;
    fn xm1_image_input_attach_interrupt(pad: u32, handler: extern "C" fn(), handle: *mut Handle) -> i32;
    fn xm1_image_input_detach_interrupt(handle: Handle) -> i32;
}

#[repr(transparent)]
struct Shared(UnsafeCell<MaybeUninit<State>>);
// SAFETY: every access is inside the cross-core critical section.
unsafe impl Sync for Shared {}
static STATE: Shared = Shared(UnsafeCell::new(MaybeUninit::uninit()));
static CALLBACKS: [AtomicU32; Interrupt::COUNT] = [const { AtomicU32::new(0) }; Interrupt::COUNT];
static PAUSED: AtomicBool = AtomicBool::new(false);

struct Camera;
impl Timer for Camera {
    fn count(&mut self) -> u32 { camera::count() }
    fn reload(&mut self) -> u32 { camera::reload() }
}
impl Waiting for Camera {
    fn note(&mut self, act: impl FnOnce(&mut Waits)) { self.exclusively(|state| act(&mut state.telemetry.waits)) }
}
impl Device for Camera {
    fn read(&mut self, register: Register) -> u32 { unsafe { read_volatile((REGISTERS + register.offset()) as *const u32) } }
    fn write(&mut self, register: Register, value: u32) { unsafe { write_volatile((REGISTERS + register.offset()) as *mut u32, value) } }
}
impl Board for Camera {
    /// After `xm1_image_input_start_up`.
    fn exclusively<T>(&mut self, act: impl FnOnce(&mut State) -> T) -> T {
        unsafe {
            let saved = xm1_image_input_enter_critical();
            let result = act((*STATE.0.get()).assume_init_mut());
            xm1_image_input_leave_critical(saved);
            result
        }
    }
    fn set_callback(&mut self, interrupt: Interrupt, callback: Option<Callback>) {
        CALLBACKS[interrupt as usize].store(callback.map_or(0, Callback::get), Relaxed);
    }
    fn paused(&mut self) -> bool { PAUSED.load(Relaxed) }
    fn attach_interrupt(&mut self, interrupt: Interrupt) -> Option<Handle> {
        let (pad, handler): (u32, extern "C" fn()) = match interrupt {
            Interrupt::FirstRaw => (0x27, xm1_image_input_first_raw_interrupt),
            Interrupt::SecondRaw => (0x28, xm1_image_input_second_raw_interrupt),
            Interrupt::Output => (0x29, xm1_image_input_output_interrupt),
        };
        let mut handle = 0;
        (unsafe { xm1_image_input_attach_interrupt(pad, handler, &mut handle) } == 0).then_some(handle)
    }
    fn detach_interrupt(&mut self, handle: Handle) { unsafe { xm1_image_input_detach_interrupt(handle) }; }
}

#[inline(never)]
fn answer(result: Result<(), Error>) -> i32 {
    match result {
        Ok(()) => 0,
        Err(error) => {
            if error == Error::Argument { Camera.exclusively(|state| state.telemetry.refused = state.telemetry.refused.saturating_add(1)); }
            error as i32
        }
    }
}
fn half(number: u32) -> Result<Half, Error> { Half::new(number).ok_or(Error::Argument) }
fn switch(word: u32) -> Result<bool, Error> { flag(word).ok_or(Error::Argument) }
fn plane(number: u32) -> Result<Plane, Error> { Plane::new(number).ok_or(Error::Argument) }

/// Stock's session: who asks, and the handle.
#[repr(C)]
pub struct Session { caller: u32, handle: Handle }

/// Once, before any other entry.
#[no_mangle]
extern "C" fn xm1_image_input_start_up() {
    unsafe {
        let saved = xm1_image_input_enter_critical();
        (*STATE.0.get()).write(State::new());
        xm1_image_input_leave_critical(saved);
    }
    for callback in &CALLBACKS { callback.store(0, Relaxed); }
    PAUSED.store(false, Relaxed);
}

/// # Safety
///
/// `session` is writable. The same holds for the pointers of all entries below: each is valid for its type.
#[no_mangle]
unsafe extern "C" fn xm1_image_input_acquire(session: *mut Session) -> i32 {
    let (handle, result) = match Camera.exclusively(|state| state.session.acquire()) { Ok(handle) => (handle, 0), Err(handle) => (handle, Error::Handle as i32) };
    unsafe { (*session).handle = handle };
    result
}
#[no_mangle]
extern "C" fn xm1_image_input_release(_caller: u32, handle: Handle) -> i32 { answer(Camera.exclusively(|state| state.session.release(handle))) }

#[no_mangle]
extern "C" fn xm1_image_input_stop_all(_: *const Session) -> i32 {
    xm1_image_input_disable();
    for half in [Half::First, Half::Second] { channels::stop_commands(&mut Camera, half); }
    0
}
#[no_mangle]
extern "C" fn xm1_image_input_disable() -> i32 {
    let others = Camera.read(Register::CONTROL);
    Camera.write(Register::CONTROL, others & !1);
    0
}
#[no_mangle]
extern "C" fn xm1_image_input_reset() -> i32 { answer(channels::reset(&mut Camera)) }
#[no_mangle]
unsafe extern "C" fn xm1_image_input_deliver(_: *const Session, words: *const [u32; 3]) -> i32 {
    routing::deliver(&mut Camera, unsafe { &*words });
    0
}

#[no_mangle]
unsafe extern "C" fn xm1_image_input_write_routing(_: *const Session, words: *const [u32; 9]) -> i32 {
    answer(Routing::parse(unsafe { &*words }).map(|routing| routing.write(&mut Camera)))
}
#[no_mangle]
unsafe extern "C" fn xm1_image_input_read_routing(_: *const Session, words: *mut [u32; 9]) -> i32 {
    unsafe { *words = Routing::read(&mut Camera) };
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_input_write_sync(_: *const Session, words: *const [u32; 5]) -> i32 {
    answer(Synchronization::parse(unsafe { &*words }).map(|sync| sync.write(&mut Camera)))
}
#[no_mangle]
unsafe extern "C" fn xm1_image_input_write_sensor_format(_: *const Session, words: *const [u32; 3]) -> i32 {
    answer(SensorFormat::parse(unsafe { &*words }).map(|format| format.write(&mut Camera)))
}
#[no_mangle]
unsafe extern "C" fn xm1_image_input_read_sensor_format(_: *const Session, words: *mut [u32; 3]) -> i32 {
    unsafe { *words = SensorFormat::read(&mut Camera) };
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_input_write_delivered_format(_: *const Session, words: *const [u32; 2]) -> i32 {
    answer(DeliveredFormat::parse(unsafe { &*words }).map(|format| format.write(&mut Camera)))
}
#[no_mangle]
extern "C" fn xm1_image_input_set_format_bit4(_: *const Session, on: u32) -> i32 { answer(switch(on).map(|on| routing::set_format_bit4(&mut Camera, on))) }

#[no_mangle]
unsafe extern "C" fn xm1_image_input_write_readout(_: *const Session, number: u32, window: *const Window) -> i32 {
    answer(half(number).and_then(|half| unsafe { *window }.write(&mut Camera, Frame::Readout(half))))
}
#[no_mangle]
unsafe extern "C" fn xm1_image_input_read_readout(_: *const Session, number: u32, window: *mut Window) -> i32 {
    answer(half(number).map(|half| unsafe { *window = Window::read(&mut Camera, Frame::Readout(half)) }))
}
#[no_mangle]
unsafe extern "C" fn xm1_image_input_write_stage(_: *const Session, window: *const Window) -> i32 { answer(unsafe { *window }.write(&mut Camera, Frame::Stage)) }
#[no_mangle]
unsafe extern "C" fn xm1_image_input_read_stage(_: *const Session, window: *mut Window) -> i32 {
    unsafe { *window = Window::read(&mut Camera, Frame::Stage) };
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_input_write_region(_: *const Session, window: *const Window) -> i32 { answer(unsafe { *window }.write(&mut Camera, Frame::Region)) }
#[no_mangle]
unsafe extern "C" fn xm1_image_input_read_region(_: *const Session, window: *mut Window) -> i32 {
    unsafe { *window = Window::read(&mut Camera, Frame::Region) };
    0
}
#[no_mangle]
extern "C" fn xm1_image_input_set_line_length(_: *const Session, length: u32) -> i32 { answer(windows::set_line_length(&mut Camera, length as u16)) }
#[no_mangle]
unsafe extern "C" fn xm1_image_input_set_offset(_: *const Session, offset: *const u16) -> i32 { answer(windows::set_offset(&mut Camera, unsafe { *offset })) }
#[no_mangle]
extern "C" fn xm1_image_input_set_region_bit7(_: *const Session, on: u32) -> i32 { answer(switch(on).map(|on| windows::set_region_bit7(&mut Camera, on))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_input_write_region_control(_: *const Session, words: *const [u32; 3]) -> i32 {
    answer(RegionControl::parse(unsafe { &*words }).map(|control| control.write(&mut Camera)))
}

#[no_mangle]
extern "C" fn xm1_image_input_clear_hold(generator: u32) -> i32 { answer(half(generator).map(|half| Generator(half).clear_hold(&mut Camera))) }
#[no_mangle]
extern "C" fn xm1_image_input_start_generator(generator: u32) -> i32 { answer(half(generator).map(|half| Generator(half).start(&mut Camera))) }
#[no_mangle]
extern "C" fn xm1_image_input_stop_generator(generator: u32) -> i32 { answer(half(generator).map(|half| Generator(half).stop(&mut Camera))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_input_generator_runs(generator: u32, runs: *mut u32) -> i32 {
    answer(half(generator).map(|half| unsafe { *runs = Generator(half).runs(&mut Camera).into() }))
}
#[no_mangle]
unsafe extern "C" fn xm1_image_input_write_mode(_: *const Session, generator: u32, words: *const [u32; 4]) -> i32 {
    answer(Mode::parse(generator, unsafe { &*words }).map(|mode| mode.write(&mut Camera)))
}
unsafe fn write_period(generator: u32, words: *const PeriodWords, slot: Slot) -> i32 {
    answer(half(generator).and_then(|half| Ok(Period::parse(unsafe { &*words }, slot)?.write(&mut Camera, Generator(half), slot))))
}
#[no_mangle]
unsafe extern "C" fn xm1_image_input_write_period(generator: u32, words: *const PeriodWords) -> i32 { unsafe { write_period(generator, words, Slot::Current) } }
#[no_mangle]
unsafe extern "C" fn xm1_image_input_write_next_period(generator: u32, words: *const PeriodWords) -> i32 { unsafe { write_period(generator, words, Slot::Next) } }

#[no_mangle]
extern "C" fn xm1_image_input_send_commands(link: u32) -> i32 { answer(half(link).map(|half| Link(half).send(&mut Camera, true))) }
#[no_mangle]
extern "C" fn xm1_image_input_cancel_commands(link: u32) -> i32 { answer(half(link).map(|half| Link(half).send(&mut Camera, false))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_input_write_transfer(link: u32, words: *const TransferWords) -> i32 {
    answer(half(link).and_then(|half| Ok(Transfer::parse(unsafe { &*words })?.write(&mut Camera, Link(half)))))
}
#[no_mangle]
unsafe extern "C" fn xm1_image_input_link_busy(link: u32, busy: *mut u32) -> i32 {
    answer(half(link).map(|half| unsafe { *busy = Link(half).busy(&mut Camera).into() }))
}
/// Closed: only stock's service command `0xdc0e08` reads a sensor register back.
#[no_mangle]
unsafe extern "C" fn xm1_image_input_read_reply(_link: u32, reply: *mut [u8; REPLY_BYTES]) -> i32 {
    unsafe { *reply = [0; REPLY_BYTES] };
    answer(Err(Error::Argument))
}

#[no_mangle]
extern "C" fn xm1_image_input_submit_plane(_: *const Session, number: u32) -> i32 { answer(plane(number).and_then(|plane| plane.submit(&mut Camera))) }
#[no_mangle]
extern "C" fn xm1_image_input_stop_plane(_: *const Session, number: u32, access: u32) -> i32 {
    answer((|| Ok(plane(number)?.stop(&mut Camera, Access::new(access).ok_or(Error::Argument)?)))())
}
#[no_mangle]
unsafe extern "C" fn xm1_image_input_write_plane(_: *const Session, number: u32, words: *const PlaneWords) -> i32 {
    answer((|| {
        let plane = plane(number)?;
        let control = plane.settled(&mut Camera)?;
        Area::parse(unsafe { &*words })?.write(&mut Camera, plane, control);
        Ok(())
    })())
}
#[no_mangle]
unsafe extern "C" fn xm1_image_input_read_plane(_: *const Session, number: u32, words: *mut PlaneWords) -> i32 {
    answer(plane(number).map(|plane| unsafe { &mut *words }.read(&mut Camera, plane)))
}
#[no_mangle]
unsafe extern "C" fn xm1_image_input_write_plane_update(_: *const Session, words: *const [u32; 3]) -> i32 {
    answer(Update::parse(unsafe { &*words }).map(|update| update.write(&mut Camera)))
}

#[inline(never)]
fn open_channel(number: u32) -> Result<Handle, Error> {
    let channel = Channel::new(number).ok_or(Error::Argument)?;
    Camera.exclusively(|state| state.open(channel, |index, handles| unsafe { xm1_image_input_allocate_handle(index as u32, handles.len() as u32, handles.as_mut_ptr()) == 0 }))
}
#[no_mangle]
unsafe extern "C" fn xm1_image_input_open_channel(number: u32, handle: *mut Handle) -> i32 {
    answer(open_channel(number).map(|opened| unsafe { *handle = opened }))
}
#[no_mangle]
extern "C" fn xm1_image_input_close_channel(handle: Handle) -> i32 { answer(Camera.exclusively(|state| state.close(handle))) }
#[no_mangle]
extern "C" fn xm1_image_input_start_channel(handle: Handle, callback: u32) -> i32 { answer(channels::start(&mut Camera, handle, Callback::new(callback))) }
#[no_mangle]
extern "C" fn xm1_image_input_stop_channel(handle: Handle) -> i32 { answer(channels::stop(&mut Camera, handle)) }
fn channel(handle: Handle) -> Result<Channel, Error> { Camera.exclusively(|state| state.channel(handle)) }
#[no_mangle]
unsafe extern "C" fn xm1_image_input_write_command_memory(handle: Handle, words: *const MemoryWords) -> i32 {
    answer((|| Ok(Memory::commands(channel(handle)?, unsafe { &*words })?.write(&mut Camera)))())
}
#[no_mangle]
unsafe extern "C" fn xm1_image_input_write_raw_memory(handle: Handle, words: *const MemoryWords) -> i32 {
    answer((|| Ok(Memory::raw(channel(handle)?, unsafe { &*words })?.write(&mut Camera)))())
}
#[no_mangle]
unsafe extern "C" fn xm1_image_input_read_raw_memory(handle: Handle, words: *mut MemoryWords) -> i32 {
    answer(channel(handle).and_then(|channel| unsafe { &mut *words }.read_raw(&mut Camera, channel)))
}
#[no_mangle]
extern "C" fn xm1_image_input_stop_output() -> i32 {
    channels::stop_output(&mut Camera);
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_input_write_output(handle: Handle, words: *const OutputWords) -> i32 {
    answer((|| Ok(Output::parse(channel(handle)?, unsafe { &*words })?.write(&mut Camera)))())
}
#[no_mangle]
extern "C" fn xm1_image_input_redirect_output(handle: Handle, address: u32) -> i32 { answer(channels::redirect_output(&mut Camera, handle, address)) }

#[inline(never)]
fn serve(interrupt: Interrupt) {
    if !interrupt.serve(&mut Camera, PAUSED.load(Relaxed)) { return; }
    let callback = CALLBACKS[interrupt as usize].load(Relaxed);
    // SAFETY: a caller of `xm1_image_input_start_channel` gave the address of its function.
    if callback != 0 { unsafe { transmute::<usize, extern "C" fn()>(callback as usize)() }; }
}
#[no_mangle]
extern "C" fn xm1_image_input_first_raw_interrupt() { serve(Interrupt::FirstRaw) }
#[no_mangle]
extern "C" fn xm1_image_input_second_raw_interrupt() { serve(Interrupt::SecondRaw) }
#[no_mangle]
extern "C" fn xm1_image_input_output_interrupt() { serve(Interrupt::Output) }

#[no_mangle]
extern "C" fn xm1_image_input_pause_raw() { PAUSED.store(true, Relaxed); }
#[no_mangle]
extern "C" fn xm1_image_input_resume_raw() {
    Camera.exclusively(|_| {
        PAUSED.store(false, Relaxed);
        channels::resume_raw(&mut Camera);
    });
}

#[no_mangle]
unsafe extern "C" fn xm1_image_input_select_monitor_source(words: *const [u32; 5]) -> i32 {
    routing::select_monitor_source(&mut Camera, unsafe { (*words)[4] } == 1);
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_input_write_monitor(words: *const [u32; 5]) -> i32 {
    answer(Monitor::parse(unsafe { &*words }).map(|monitor| monitor.write(&mut Camera)))
}
#[no_mangle]
unsafe extern "C" fn xm1_image_input_read_monitor(words: *mut [u32; 5]) -> i32 {
    unsafe { *words = Monitor::read(&mut Camera) };
    0
}
