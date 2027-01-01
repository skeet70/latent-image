use crate::owners::{Board, Callback, Handle, Owners, Refused};
use crate::periodic::{self, RequestWords, Timer};
use crate::pulse::{self, Channel, IntervalWords, TrainWords, WaveWords};
use core::cell::UnsafeCell;
use core::mem::transmute;
use core::num::NonZeroU32;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

extern "C" {
    fn xm1_timer_channels_enter_critical() -> u32;
    fn xm1_timer_channels_leave_critical(saved: u32);
    fn xm1_timer_channels_allocate_handle(index: u32, count: u32, handles: *mut Handle) -> i32;
    fn xm1_timer_channels_attach_interrupt(pad: u32, handler: u32, handle: *mut Handle) -> i32;
    fn xm1_timer_channels_detach_interrupt(handle: Handle) -> i32;
}

#[repr(transparent)]
struct Shared<T>(UnsafeCell<T>);
// SAFETY: every access is inside the cross-core critical section.
unsafe impl<T> Sync for Shared<T> {}
#[link_section = ".bss.pulse"]
static CHANNELS: Shared<Owners<{ pulse::CHANNELS }>> = Shared(UnsafeCell::new(Owners::new()));
#[link_section = ".bss.periodic"]
static TIMERS: Shared<Owners<{ periodic::TIMERS }>> = Shared(UnsafeCell::new(Owners::new()));
/// What each timer's interrupt does: whether it stops the timer, and whom it tells.
#[link_section = ".bss.periodic"]
static ONCE: [AtomicU32; periodic::TIMERS] = [const { AtomicU32::new(0) }; periodic::TIMERS];
#[link_section = ".bss.periodic"]
static CALLBACKS: [AtomicU32; periodic::TIMERS] = [const { AtomicU32::new(0) }; periodic::TIMERS];

/// Requests with an answer other than 0. Loaded with the image, in the space the entries leave, and read over USB.
#[link_section = ".data.refused"]
static REFUSED: AtomicU32 = AtomicU32::new(0);

struct Camera;
macro_rules! board {
    ($count:expr, $owners:ident) => {
        impl Board<{ $count }> for Camera {
            fn exclusively<T>(&mut self, act: impl FnOnce(&mut Self, &mut Owners<{ $count }>) -> T) -> T {
                unsafe {
                    let saved = xm1_timer_channels_enter_critical();
                    let result = act(self, &mut *$owners.0.get());
                    xm1_timer_channels_leave_critical(saved);
                    result
                }
            }
            fn read(&mut self, address: u32) -> u32 { unsafe { read_volatile(address as *const u32) } }
            fn write(&mut self, address: u32, value: u32) { unsafe { write_volatile(address as *mut u32, value) } }
            fn detach(&mut self, interrupt: Handle) -> Result<(), NonZeroU32> { taken(unsafe { xm1_timer_channels_detach_interrupt(interrupt) }) }
        }
    };
}
board!(pulse::CHANNELS, CHANNELS);
board!(periodic::TIMERS, TIMERS);

fn taken(status: i32) -> Result<(), NonZeroU32> { NonZeroU32::new(status as u32).map_or(Ok(()), Err) }
fn attach(pad: u32, handler: u32) -> Result<Handle, NonZeroU32> {
    let mut handle = 0;
    taken(unsafe { xm1_timer_channels_attach_interrupt(pad, handler, &mut handle) }).map(|()| handle)
}
fn allocate<const N: usize>(index: usize, handles: &mut [Handle; N]) -> bool { unsafe { xm1_timer_channels_allocate_handle(index as u32, N as u32, handles.as_mut_ptr()) == 0 } }

#[inline(never)]
fn answer(result: Result<(), Refused>) -> i32 {
    let Err(refused) = result else { return 0 };
    REFUSED.store(REFUSED.load(Relaxed).saturating_add(1), Relaxed);
    match refused {
        Refused::Request => -30,
        Refused::Handle => -20,
        Refused::Running => -12,
        Refused::Idle => -11,
        Refused::Interrupt(status) => status.get() as i32,
    }
}

#[no_mangle]
extern "C" fn xm1_timer_channels_acquire_pulse(number: u32, handle: &mut Handle) -> i32 {
    answer(Channel::of_use(number).ok_or(Refused::Request).and_then(|channel| Camera.exclusively(|_, owners: &mut Owners<{ pulse::CHANNELS }>| owners.acquire(channel.index(), |handles| allocate(channel.index(), handles)))).map(|given| *handle = given))
}
#[no_mangle]
extern "C" fn xm1_timer_channels_release_pulse(handle: Handle) -> i32 { answer(Camera.exclusively(|_, owners: &mut Owners<{ pulse::CHANNELS }>| owners.release(handle))) }
fn start_pulse(handle: Handle, request: Option<pulse::Request>) -> i32 { answer(pulse::start(&mut Camera, handle, request, |_, told| attach(told.pad, told.callback.get()))) }
#[no_mangle]
extern "C" fn xm1_timer_channels_start_interval(handle: Handle, words: &IntervalWords) -> i32 { start_pulse(handle, words.request()) }
#[no_mangle]
extern "C" fn xm1_timer_channels_start_train(handle: Handle, words: &TrainWords) -> i32 { start_pulse(handle, words.request()) }
#[no_mangle]
extern "C" fn xm1_timer_channels_start_wave(handle: Handle, words: &WaveWords) -> i32 { start_pulse(handle, words.request()) }
#[no_mangle]
extern "C" fn xm1_timer_channels_stop_pulse(handle: Handle) -> i32 { answer(pulse::stop(&mut Camera, handle)) }

#[no_mangle]
extern "C" fn xm1_timer_channels_acquire_periodic(number: u32, handle: &mut Handle) -> i32 {
    answer(Timer::new(number).ok_or(Refused::Request).and_then(|timer| Camera.exclusively(|_, owners: &mut Owners<{ periodic::TIMERS }>| owners.acquire(timer.index(), |handles| allocate(timer.index(), handles)))).map(|given| *handle = given))
}
#[no_mangle]
extern "C" fn xm1_timer_channels_release_periodic(handle: Handle) -> i32 { answer(Camera.exclusively(|_, owners: &mut Owners<{ periodic::TIMERS }>| owners.release(handle))) }
#[no_mangle]
extern "C" fn xm1_timer_channels_start_periodic(handle: Handle, words: &RequestWords) -> i32 {
    answer(periodic::start(&mut Camera, handle, words.request(), |_, timer, request| {
        ONCE[timer].store(request.once.into(), Relaxed);
        request.callback.map(|callback| {
            CALLBACKS[timer].store(callback.get(), Relaxed);
            attach(Timer::ALL[timer].pad(), INTERRUPTS[timer] as usize as u32)
        })
    }))
}
#[no_mangle]
extern "C" fn xm1_timer_channels_stop_periodic(handle: Handle) -> i32 { answer(periodic::stop(&mut Camera, handle)) }

/// A timer that runs once is at rest when its owner is told, who may start it again.
fn serve(timer: Timer) {
    let index = timer.index();
    if ONCE[index].load(Relaxed) != 0 {
        let handle = Camera.exclusively(|_, owners: &mut Owners<{ periodic::TIMERS }>| owners.handle(index));
        let _ = periodic::stop(&mut Camera, handle);
    }
    if let Some(callback) = Callback::new(CALLBACKS[index].load(Relaxed)) {
        // SAFETY: the timer's owner gave the address of its function.
        unsafe { transmute::<usize, extern "C" fn()>(callback.get() as usize)() }
    }
}
static INTERRUPTS: [extern "C" fn(); periodic::TIMERS] = [xm1_timer_channels_interrupt_0, xm1_timer_channels_interrupt_1, xm1_timer_channels_interrupt_2, xm1_timer_channels_interrupt_3];
#[no_mangle]
extern "C" fn xm1_timer_channels_interrupt_0() { serve(Timer::ALL[0]) }
#[no_mangle]
extern "C" fn xm1_timer_channels_interrupt_1() { serve(Timer::ALL[1]) }
#[no_mangle]
extern "C" fn xm1_timer_channels_interrupt_2() { serve(Timer::ALL[2]) }
#[no_mangle]
extern "C" fn xm1_timer_channels_interrupt_3() { serve(Timer::ALL[3]) }
