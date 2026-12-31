use crate::channels::{self, Board, Callback, Channel, State};
use crate::readers::{self, AddressWords, GeometryWords, ReadbackWords};
use core::cell::UnsafeCell;
use core::mem::transmute;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use image_blocks::imaging::{self, logged, on_request, Blocks, Place, SessionWords};
use image_blocks::{Error, Handle, Telemetry};
use xm1_saclac_imaging::driver::{Bank, Client, Exclusion, Unit};
use xm1_saclac_imaging::mvrec::{self, Offset, Window};
use xm1_saclac_imaging::stock::arguments::{mvrec as words, StockMemory};

extern "C" {
    fn xm1_image_outputs_enter_critical() -> u32;
    fn xm1_image_outputs_leave_critical(saved: u32);
    fn xm1_image_outputs_allocate_handle(index: u32, count: u32, handles: *mut Handle) -> i32;
    fn xm1_image_outputs_attach_interrupt(pad: u32, handler: extern "C" fn(), handle: *mut Handle) -> i32;
    fn xm1_image_outputs_detach_interrupt(handle: Handle) -> i32;
}

#[repr(transparent)]
struct Shared<T>(UnsafeCell<T>);
// SAFETY: every access is inside the cross-core critical section.
unsafe impl<T> Sync for Shared<T> {}
#[link_section = ".bss.channels"]
static CHANNELS: Shared<State> = Shared(UnsafeCell::new(State::new()));
#[link_section = ".bss.channels"]
static CALLBACKS: [AtomicU32; Channel::COUNT] = [const { AtomicU32::new(0) }; Channel::COUNT];

/// Loaded with the image, in the space the entries leave.
#[link_section = ".data.telemetry"]
static TELEMETRY: Shared<Telemetry> = Shared(UnsafeCell::new(Telemetry::new()));

#[derive(Clone, Copy)]
struct Site;
impl Exclusion for Site {
    fn run<R>(&self, body: impl FnOnce() -> R) -> R {
        unsafe {
            let saved = xm1_image_outputs_enter_critical();
            let result = body();
            xm1_image_outputs_leave_critical(saved);
            result
        }
    }
}
impl Place for Site {
    fn telemetry(self, act: impl FnOnce(&mut Telemetry)) { self.run(|| act(unsafe { &mut *TELEMETRY.0.get() })); }
}
const fn camera() -> Blocks<Site> { Blocks::new(Site) }

const UNIT: Unit = Unit::Mvrec;

impl Board for Blocks<Site> {
    fn channels<T>(&mut self, act: impl FnOnce(&mut State) -> T) -> T { Site.run(|| act(unsafe { &mut *CHANNELS.0.get() })) }
    fn set_callback(&mut self, channel: Channel, callback: Option<Callback>) { CALLBACKS[channel.index()].store(callback.map_or(0, Callback::get), Relaxed); }
    fn attach_interrupt(&mut self, channel: Channel) -> Option<Handle> {
        let (pad, handler): (u32, extern "C" fn()) = match channel.bank() { Bank::First => (0x2e, xm1_image_outputs_first_interrupt), Bank::Second => (0x2f, xm1_image_outputs_second_interrupt) };
        let mut handle = 0;
        (unsafe { xm1_image_outputs_attach_interrupt(pad, handler, &mut handle) } == 0).then_some(handle)
    }
    fn detach_interrupt(&mut self, handle: Handle) { unsafe { xm1_image_outputs_detach_interrupt(handle) }; }
}

fn answer(result: Result<(), Error>) -> i32 { match result { Ok(()) => 0, Err(error) => error as i32 } }
/// The channel of a request's number, or the request's refusal.
fn on(number: u32, act: impl FnOnce(Channel) -> i32) -> i32 {
    match Channel::new(number) {
        Some(channel) => act(channel),
        None => camera().refused(),
    }
}

/// # Safety
///
/// `session` is valid. The same holds for the pointers and addresses of all entries below: each is valid for its type, or for
/// what its reader in `arguments::mvrec` takes there.
#[no_mangle]
unsafe extern "C" fn xm1_image_outputs_acquire(session: *mut SessionWords) -> i32 { imaging::acquire(&mut camera(), UNIT, unsafe { &mut *session }) }
#[no_mangle]
extern "C" fn xm1_image_outputs_release(caller: u32, handle: Handle) -> i32 { imaging::release(&mut camera(), UNIT, caller, handle) }
#[no_mangle]
extern "C" fn xm1_image_outputs_reset_all(_: *const SessionWords) -> i32 { answer(channels::reset_all(&mut camera())) }
#[no_mangle]
extern "C" fn xm1_image_outputs_reset(_: *const SessionWords, channel: u32) -> i32 { on(channel, |channel| answer(channels::reset(&mut camera(), channel))) }
#[no_mangle]
extern "C" fn xm1_image_outputs_set_bit16(_: *const SessionWords, on_word: u32, channel: u32) -> i32 {
    on(channel, |channel| {
        channels::set_bit16(&mut camera(), channel, on_word == 1);
        0
    })
}

const CALLER: Client = Client::NONE;
#[no_mangle]
unsafe extern "C" fn xm1_image_outputs_write_dimensions(_: *const SessionWords, at: u32, channel: u32) -> i32 { on(channel, |channel| logged(mvrec::set_dimensions(&mut camera(), CALLER, channel.bank(), words::dimensions(&StockMemory, at)))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_outputs_read_dimensions(_: *const SessionWords, words: *mut [u16; 2], channel: u32) -> i32 {
    on(channel, |channel| {
        unsafe { *words = readers::dimensions(&mut camera(), channel.bank()) };
        0
    })
}
#[no_mangle]
unsafe extern "C" fn xm1_image_outputs_write_geometry(_: *const SessionWords, at: u32, channel: u32) -> i32 { on(channel, |channel| on_request(&mut camera(), words::geometry(&StockMemory, at), |isp, geometry| { mvrec::set_geometry(isp, channel.bank(), geometry); Ok(()) })) }
#[no_mangle]
unsafe extern "C" fn xm1_image_outputs_read_geometry(_: *const SessionWords, words: *mut GeometryWords, channel: u32) -> i32 {
    on(channel, |channel| {
        unsafe { *words = readers::geometry(&mut camera(), channel.bank()) };
        0
    })
}
fn write_offset(offset: Offset, at: u32, channel: u32) -> i32 { on(channel, |channel| logged(mvrec::set_offset(&mut camera(), CALLER, channel.bank(), offset, words::offset(&StockMemory, at, offset)))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_outputs_write_first_offset(_: *const SessionWords, at: u32, channel: u32) -> i32 { write_offset(Offset::First, at, channel) }
#[no_mangle]
unsafe extern "C" fn xm1_image_outputs_write_second_offset(_: *const SessionWords, at: u32, channel: u32) -> i32 { write_offset(Offset::Second, at, channel) }
#[no_mangle]
unsafe extern "C" fn xm1_image_outputs_read_second_offset(_: *const SessionWords, words: *mut [u32; 2], channel: u32) -> i32 {
    on(channel, |channel| {
        unsafe { *words = readers::second_offset(&mut camera(), channel.bank()) };
        0
    })
}
#[no_mangle]
unsafe extern "C" fn xm1_image_outputs_write_third_offset(_: *const SessionWords, at: u32, channel: u32) -> i32 { write_offset(Offset::Third, at, channel) }
#[no_mangle]
unsafe extern "C" fn xm1_image_outputs_write_window(_: *const SessionWords, at: u32, channel: u32) -> i32 { on(channel, |channel| logged(mvrec::set_window(&mut camera(), CALLER, channel.bank(), words::window(&StockMemory, at)))) }
/// Stock's words for a window.
#[repr(C)]
pub struct WindowWords { position: [u16; 2], repeat: u8, count: u8 }
#[no_mangle]
unsafe extern "C" fn xm1_image_outputs_read_window(_: *const SessionWords, words: *mut WindowWords, channel: u32) -> i32 {
    on(channel, |channel| {
        let Window { position, repeat, count } = mvrec::window(&mut camera(), channel.bank());
        unsafe { *words = WindowWords { position, repeat, count } };
        0
    })
}
#[no_mangle]
unsafe extern "C" fn xm1_image_outputs_load_table(_: *const SessionWords, at: u32, channel: u32) -> i32 { on(channel, |channel| { mvrec::load_table(&mut camera(), channel.bank(), words::table(&StockMemory, at)); 0 }) }
#[no_mangle]
unsafe extern "C" fn xm1_image_outputs_write_secondary_geometry(_: *const SessionWords, at: u32, channel: u32) -> i32 { on(channel, |channel| logged(mvrec::set_secondary_geometry(&mut camera(), CALLER, channel.bank(), words::secondary_geometry(&StockMemory, at)))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_outputs_read_secondary_geometry(_: *const SessionWords, words: *mut [u16; 4], channel: u32) -> i32 {
    on(channel, |channel| {
        unsafe { *words = readers::secondary_geometry(&mut camera(), channel.bank()) };
        0
    })
}
#[no_mangle]
unsafe extern "C" fn xm1_image_outputs_write_readback(_: *const SessionWords, at: u32, channel: u32) -> i32 { on(channel, |channel| on_request(&mut camera(), words::readback(&StockMemory, at), |isp, readback| mvrec::set_readback(isp, CALLER, channel.bank(), readback))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_outputs_read_readback(_: *const SessionWords, words: *mut ReadbackWords, channel: u32) -> i32 {
    on(channel, |channel| if unsafe { &mut *words }.read(&mut camera(), channel.bank()) { 0 } else { camera().refused() })
}
#[no_mangle]
unsafe extern "C" fn xm1_image_outputs_write_address(_: *const SessionWords, at: u32, channel: u32) -> i32 { on(channel, |channel| logged(mvrec::set_address(&mut camera(), CALLER, channel.bank(), words::address(&StockMemory, at)))) }
#[no_mangle]
unsafe extern "C" fn xm1_image_outputs_read_address(_: *const SessionWords, words: *mut AddressWords, channel: u32) -> i32 {
    on(channel, |channel| {
        unsafe { &mut *words }.read(&mut camera(), channel.bank());
        0
    })
}
#[no_mangle]
unsafe extern "C" fn xm1_image_outputs_write_nibbles(_: *const SessionWords, at: u32, channel: u32) -> i32 { on(channel, |channel| { let [low, checked] = words::nibbles(&StockMemory, at); logged(mvrec::set_nibble(&mut camera(), CALLER, channel.bank(), low, checked)) }) }
#[no_mangle]
unsafe extern "C" fn xm1_image_outputs_read_nibbles(_: *const SessionWords, words: *mut [u8; 2], channel: u32) -> i32 {
    on(channel, |channel| {
        unsafe { *words = readers::nibbles(&mut camera(), channel.bank()) };
        0
    })
}

#[no_mangle]
unsafe extern "C" fn xm1_image_outputs_open_channel(handle: *mut Handle, channel: u32) -> i32 {
    on(channel, |channel| match camera().channels(|state| state.open(channel, |place| unsafe { xm1_image_outputs_allocate_handle(0, 1, place) } == 0)) {
        Ok(opened) => { unsafe { *handle = opened }; 0 }
        Err(error) => answer(Err(error)),
    })
}
#[no_mangle]
extern "C" fn xm1_image_outputs_close_channel(handle: Handle, channel: u32) -> i32 { on(channel, |channel| answer(camera().channels(|state| state.close(channel, handle)))) }
#[no_mangle]
extern "C" fn xm1_image_outputs_start_channel(handle: Handle, callback: u32, channel: u32) -> i32 { on(channel, |channel| answer(channels::start(&mut camera(), channel, handle, Callback::new(callback)))) }
#[no_mangle]
extern "C" fn xm1_image_outputs_stop_channel(handle: Handle, channel: u32) -> i32 { on(channel, |channel| answer(channels::stop(&mut camera(), channel, handle))) }

fn serve(channel: Channel) {
    channels::acknowledge(&mut camera(), channel);
    if let Some(callback) = Callback::new(CALLBACKS[channel.index()].load(Relaxed)) { unsafe { transmute::<usize, extern "C" fn()>(callback.get() as usize)() } }
}
#[no_mangle]
extern "C" fn xm1_image_outputs_first_interrupt() { serve(Channel::ALL[0]) }
#[no_mangle]
extern "C" fn xm1_image_outputs_second_interrupt() { serve(Channel::ALL[1]) }
