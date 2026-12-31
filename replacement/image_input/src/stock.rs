use crate::channels::{self, Board, Callback, Channel, Interrupt, Memory, MemoryWords, Output, OutputWords, State};
use crate::planes::{Access, Area, Plane, PlaneWords, Update};
use crate::routes::{self, CommandMemory, List, Planes, Timing, COMMAND_BYTES};
use crate::registers::{Device, Register};
use image_blocks::{flag, Error, Half, Handle, Telemetry, Waiting};
use crate::routing::{self, DeliveredFormat, Monitor, Routing, SensorFormat, Sync as Synchronization};
use crate::timing::{self, Mode, Period, PeriodWords, Slot};
use crate::windows::{self, Frame, RegionControl, Window};
use bounded_wait::{camera, Timer};
use core::cell::UnsafeCell;
use core::mem::{transmute, MaybeUninit};
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

const REGISTERS: u32 = 0xfff1_0000;
/// The bytes of a cleaned line, which the commands' memory fills.
const LINE: usize = 32;

extern "C" {
    fn xm1_image_input_enter_critical() -> u32;
    fn xm1_image_input_leave_critical(saved: u32);
    fn xm1_image_input_allocate_handle(index: u32, count: u32, handles: *mut Handle) -> i32;
    fn xm1_image_input_attach_interrupt(pad: u32, handler: extern "C" fn(), handle: *mut Handle) -> i32;
    fn xm1_image_input_detach_interrupt(handle: Handle) -> i32;
    fn xm1_image_input_clean_cache(start: *const [u8; LINE], bytes: usize);
    fn xm1_image_input_configure_planes(planes: u32, controls: *const [PlaneControl; Planes::COUNT], geometry: *const PlaneGeometry) -> i32;
}

#[repr(transparent)]
struct Shared(UnsafeCell<MaybeUninit<State>>);
// SAFETY: every access is inside the cross-core critical section.
unsafe impl Sync for Shared {}
static STATE: Shared = Shared(UnsafeCell::new(MaybeUninit::uninit()));
static CALLBACKS: [AtomicU32; Interrupt::COUNT] = [const { AtomicU32::new(0) }; Interrupt::COUNT];
/// Task 47's, in stock's place: the handle of the last transfer and the command that the device reads.
#[repr(C)]
struct Commands { transfer: AtomicU32, _between: [u32; 4], line: UnsafeCell<[u8; LINE]> }
// SAFETY: only Task 47 sends commands.
unsafe impl Sync for Commands {}
#[link_section = ".bss.commands"]
static COMMANDS: Commands = Commands { transfer: AtomicU32::new(0), _between: [0; 4], line: UnsafeCell::new([0; LINE]) };
static PAUSED: AtomicBool = AtomicBool::new(false);

/// Inside the cross-core critical section, which masks this core's interrupts.
fn locked<T>(act: impl FnOnce() -> T) -> T {
    unsafe {
        let saved = xm1_image_input_enter_critical();
        let result = act();
        xm1_image_input_leave_critical(saved);
        result
    }
}

struct Camera;
impl Timer for Camera {
    fn count(&mut self) -> u32 { camera::count() }
    fn reload(&mut self) -> u32 { camera::reload() }
}
impl Waiting for Camera {
    fn note(&mut self, act: impl FnOnce(&mut Telemetry)) { self.exclusively(|state| act(&mut state.telemetry)) }
}
impl Device for Camera {
    fn read(&mut self, register: Register) -> u32 { unsafe { read_volatile((REGISTERS + register.offset()) as *const u32) } }
    fn write(&mut self, register: Register, value: u32) { unsafe { write_volatile((REGISTERS + register.offset()) as *mut u32, value) } }
    fn change(&mut self, register: Register, change: impl FnOnce(u32) -> u32) {
        locked(|| {
            let value = change(self.read(register));
            self.write(register, value);
        });
    }
}
impl CommandMemory for Camera {
    fn transfer(&mut self) -> Handle { COMMANDS.transfer.load(Relaxed) }
    fn set_transfer(&mut self, handle: Handle) { COMMANDS.transfer.store(handle, Relaxed); }
    fn open(&mut self, channel: Channel) -> Result<Handle, Error> { open_channel(channel) }
    fn place(&mut self, command: [u8; COMMAND_BYTES as usize]) -> u32 {
        let line = COMMANDS.line.get();
        unsafe {
            line.cast::<[u8; COMMAND_BYTES as usize]>().write_volatile(command);
            xm1_image_input_clean_cache(line, LINE);
        }
        line as u32
    }
}
impl Board for Camera {
    /// After `xm1_image_input_start_up`.
    fn exclusively<T>(&mut self, act: impl FnOnce(&mut State) -> T) -> T {
        locked(|| act(unsafe { (*STATE.0.get()).assume_init_mut() }))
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
            if error == Error::Argument { Camera.note(Telemetry::refuse); }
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
    locked(|| unsafe { (*STATE.0.get()).write(State::new()) });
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
    disable(&mut Camera);
    for half in [Half::First, Half::Second] { channels::stop_commands(&mut Camera, half); }
    0
}
#[inline(never)]
fn disable(device: &mut impl Device) { device.change(Register::CONTROL, |others| others & !1); }
#[no_mangle]
extern "C" fn xm1_image_input_reset() -> i32 { answer(channels::reset(&mut Camera)) }
#[no_mangle]
unsafe extern "C" fn xm1_image_input_deliver(_: *const Session, words: *const [u32; 3]) -> i32 {
    routing::deliver(&mut Camera, unsafe { &*words });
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
unsafe extern "C" fn xm1_image_input_set_offset(_: *const Session, offset: *const u16) -> i32 { answer(windows::set_offset(&mut Camera, unsafe { *offset })) }
#[no_mangle]
extern "C" fn xm1_image_input_set_region_bit7(_: *const Session, on: u32) -> i32 { answer(switch(on).map(|on| windows::set_region_bit7(&mut Camera, on))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_input_write_region_control(_: *const Session, words: *const [u32; 3]) -> i32 {
    answer(RegionControl::parse(unsafe { &*words }).map(|control| control.write(&mut Camera)))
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
fn open_channel(channel: Channel) -> Result<Handle, Error> {
    Camera.exclusively(|state| state.open(channel, |index, handles| unsafe { xm1_image_input_allocate_handle(index as u32, handles.len() as u32, handles.as_mut_ptr()) == 0 }))
}
#[no_mangle]
unsafe extern "C" fn xm1_image_input_open_channel(number: u32, handle: *mut Handle) -> i32 {
    answer(Channel::new(number).ok_or(Error::Argument).and_then(open_channel).map(|opened| unsafe { *handle = opened }))
}
#[no_mangle]
extern "C" fn xm1_image_input_close_channel(handle: Handle) -> i32 { answer(Camera.exclusively(|state| state.close(handle))) }
#[no_mangle]
extern "C" fn xm1_image_input_start_channel(handle: Handle, callback: u32) -> i32 { answer(channels::start(&mut Camera, handle, Callback::new(callback))) }
#[no_mangle]
extern "C" fn xm1_image_input_stop_channel(handle: Handle) -> i32 { answer(channels::stop(&mut Camera, handle)) }
fn channel(handle: Handle) -> Result<Channel, Error> { Camera.exclusively(|state| state.channel(handle)) }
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
    // The channels' interrupts are off until `resume_raw` has taken the marks of the pause.
    PAUSED.store(false, Relaxed);
    channels::resume_raw(&mut Camera);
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

/// A setting of a plane as stock's `0xef1300` takes it.
#[derive(Clone, Copy)]
#[repr(C)]
struct PlaneControl { bit31: u32, bit10: u32, bit9: u32, bit8: u32 }
/// Stock's, which only passes through.
#[repr(C)]
pub struct PlaneGeometry([u8; 18]);

const BUSY: i32 = 0x81;
const FAILED: i32 = 0x86;
/// Stock's answers at the routes.
fn route(result: Result<(), Error>) -> i32 {
    match answer(result) {
        0 => 0,
        busy if busy == Error::Busy as i32 => BUSY,
        _ => FAILED,
    }
}

#[no_mangle]
extern "C" fn xm1_image_routes_disable() -> i32 {
    disable(&mut Camera);
    0
}
#[no_mangle]
extern "C" fn xm1_image_routes_release_generator() -> i32 {
    routes::release_generator(&mut Camera);
    0
}
#[no_mangle]
extern "C" fn xm1_image_routes_start_generator() -> i32 {
    timing::start(&mut Camera);
    0
}
#[no_mangle]
extern "C" fn xm1_image_routes_stop_generator() -> i32 {
    timing::stop(&mut Camera);
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_routes_write_mode(words: *const [u32; 3]) -> i32 {
    Mode::new(unsafe { &*words }).write(&mut Camera);
    0
}
unsafe fn write_period(words: *const PeriodWords, slot: Slot) -> i32 {
    route(Period::parse(unsafe { &*words }, slot).map(|period| period.write(&mut Camera, slot)))
}
#[no_mangle]
unsafe extern "C" fn xm1_image_routes_write_period(words: *const PeriodWords) -> i32 { unsafe { write_period(words, Slot::Current) } }
#[no_mangle]
unsafe extern "C" fn xm1_image_routes_write_next_period(words: *const PeriodWords) -> i32 { unsafe { write_period(words, Slot::Next) } }

/// Lets the sensor's picture through in a format.
#[no_mangle]
extern "C" fn xm1_image_routes_open(format: u32) -> i32 {
    Routing::open(&mut Camera);
    SensorFormat::plain(format).write(&mut Camera);
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_routes_write_routing(words: *const [u32; 9]) -> i32 {
    route(Routing::parse(unsafe { &*words }).map(|routing| routing.write(&mut Camera)))
}
/// A setting that the block does not take is refused without a word to the caller, as in stock.
#[no_mangle]
unsafe extern "C" fn xm1_image_routes_write_sync(words: *const [u32; 5]) -> i32 {
    let [mode, first, second, third, fourth] = unsafe { *words };
    // The first and the third switch are 1 for off and 2 for on.
    let words = [mode, first.wrapping_sub(1), second, third.wrapping_sub(1), fourth];
    if mode > 3 || words[1..].iter().any(|word| *word > 1) { return route(Err(Error::Argument)); }
    answer(Synchronization::parse(&words).map(|sync| sync.write(&mut Camera)));
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_routes_write_sensor_format(words: *const [u32; 3]) -> i32 {
    route(SensorFormat::parse(unsafe { &*words }).map(|format| format.write(&mut Camera)))
}
#[no_mangle]
extern "C" fn xm1_image_routes_set_format_bit4(on: u32) -> i32 { route(switch(on).map(|on| routing::set_format_bit4(&mut Camera, on))) }
/// A length the block does not take is refused without a word to the caller, as in stock.
#[no_mangle]
extern "C" fn xm1_image_routes_set_line_length(length: u32) -> i32 {
    answer(windows::set_line_length(&mut Camera, length as u16));
    0
}

/// The register's low address and the value, a word each.
#[no_mangle]
unsafe extern "C" fn xm1_image_routes_write_register(words: *const [u32; 2]) -> i32 {
    let [register, value] = unsafe { *words };
    route(routes::write_register(&mut Camera, register as u8, value as u8))
}
/// Closed: only stock's service command `0xdc0e08` reads a register of the sensor back.
#[no_mangle]
extern "C" fn xm1_image_routes_read_register() -> i32 { route(Err(Error::Argument)) }
#[no_mangle]
extern "C" fn xm1_image_routes_send_list(address: u32, commands: u32, timing: u32) -> i32 {
    route(List::new(address, commands as u16).and_then(|list| routes::send_list(&mut Camera, list, Timing::new(timing))))
}
#[no_mangle]
extern "C" fn xm1_image_routes_prepare_command(address: u32) {
    route(List::new(address, 1).and_then(|list| routes::prepare(&mut Camera, list, Timing::Now)));
}
#[no_mangle]
extern "C" fn xm1_image_routes_send_prepared() { routes::send(&mut Camera); }
#[no_mangle]
extern "C" fn xm1_image_routes_cancel() -> i32 { route(routes::cancel(&mut Camera)) }
#[no_mangle]
extern "C" fn xm1_image_routes_finish() -> i32 { route(routes::finish(&mut Camera)) }

#[no_mangle]
unsafe extern "C" fn xm1_image_routes_plane_set(word: u32, set: *mut u8) -> i32 {
    unsafe { *set = Planes::new(word).word() };
    0
}
#[no_mangle]
extern "C" fn xm1_image_routes_submit_planes(planes: u32) -> i32 {
    Planes::new(planes).submit(&mut Camera);
    0
}
#[no_mangle]
unsafe extern "C" fn xm1_image_routes_read_bit31(planes: u32, words: *mut [u32; Planes::COUNT]) -> i32 {
    let words = unsafe { &mut *words };
    for plane in Planes::new(planes).iter() { words[plane.index()] = plane.bit31(&mut Camera); }
    0
}
/// `words` holds the switches of bits 10, 9 and 8 for all of `planes`.
#[no_mangle]
unsafe extern "C" fn xm1_image_routes_configure_planes(planes: u32, geometry: *const PlaneGeometry, words: *const [u32; 3]) -> i32 {
    let [bit10, bit9, bit8] = unsafe { *words };
    let mut controls = [PlaneControl { bit31: 0, bit10, bit9, bit8 }; Planes::COUNT];
    for plane in Planes::ALL.iter() { controls[plane.index()].bit31 = plane.bit31(&mut Camera); }
    unsafe { xm1_image_input_configure_planes(planes, &controls, geometry) }
}
