use crate::pins::{Pin, Store};
use crate::supply::{self, Board, Callback, List, Request, State, Step, Wanted};
use core::cell::UnsafeCell;
use core::mem::transmute;
use core::ptr::{read_volatile, write_volatile};

/// A step of stock's timer list: milliseconds to wait, what to do, and the step after it. Task 6 runs it.
#[repr(C)]
pub struct Node { wait: u32, act: extern "C" fn(), next: Option<&'static Node> }

extern "C" {
    fn xm1_image_sensor_supply_enter_critical() -> u32;
    fn xm1_image_sensor_supply_leave_critical(saved: u32);
    fn xm1_image_sensor_supply_start_clock() -> i32;
    fn xm1_image_sensor_supply_stop_clock() -> i32;
    fn xm1_image_sensor_supply_run_list(first: &'static Node) -> i32;
}

#[repr(transparent)]
struct Shared(UnsafeCell<State>);
// SAFETY: every access is inside the cross-core critical section.
unsafe impl Sync for Shared {}
/// Loaded with the image, in the space the entries leave. Read over USB.
#[used]
#[link_section = ".data.state"]
static STATE: Shared = Shared(UnsafeCell::new(State::new()));

macro_rules! list {
    ($name:ident: $($at:literal => $wait:literal $act:ident,)*) => { static $name: [Node; [$($at),*].len()] = [$(Node { wait: $wait, act: $act, next: after(&$name, $at) }),*]; };
}
const fn after<const N: usize>(list: &'static [Node; N], at: usize) -> Option<&'static Node> { if at + 1 < N { Some(&list[at + 1]) } else { None } }
list! { ON: 0 => 0 main_on, 1 => 2 second_on, 2 => 6 let_go, 3 => 1 tell_begin, 4 => 3 end_on, }
list! { ON_IN_RESET: 0 => 0 main_on, 1 => 2 second_on, 2 => 9 end_on_in_reset, }
list! { OFF: 0 => 0 reset, 1 => 1 link_off, 2 => 1 second_off, 3 => 25 main_off, 4 => 2 end_off, }

extern "C" fn main_on() { supply::step(&mut Camera, Step::MainOn) }
extern "C" fn second_on() { supply::step(&mut Camera, Step::SecondOn) }
extern "C" fn let_go() { supply::step(&mut Camera, Step::LetGo) }
extern "C" fn tell_begin() { supply::step(&mut Camera, Step::TellBegin) }
extern "C" fn end_on() { supply::step(&mut Camera, Step::EndOn) }
extern "C" fn end_on_in_reset() { supply::step(&mut Camera, Step::EndOnInReset) }
extern "C" fn reset() { supply::step(&mut Camera, Step::Reset) }
extern "C" fn link_off() { supply::step(&mut Camera, Step::LinkOff) }
extern "C" fn second_off() { supply::step(&mut Camera, Step::SecondOff) }
extern "C" fn main_off() { supply::step(&mut Camera, Step::MainOff) }
extern "C" fn end_off() { supply::step(&mut Camera, Step::EndOff) }

struct Camera;
impl Board for Camera {
    fn exclusively<T>(&mut self, act: impl FnOnce(&mut State) -> T) -> T {
        unsafe {
            let saved = xm1_image_sensor_supply_enter_critical();
            let result = act(&mut *STATE.0.get());
            xm1_image_sensor_supply_leave_critical(saved);
            result
        }
    }
    #[inline(never)]
    fn store(&mut self, stores: &'static [Store]) { for store in stores { unsafe { write_volatile(store.address as *mut u32, store.value) } } }
    fn inputs(&mut self, pin: Pin) -> u32 { unsafe { read_volatile(pin.input() as *const u32) } }
    fn start_clock(&mut self) -> bool { unsafe { xm1_image_sensor_supply_start_clock() == 0 } }
    fn stop_clock(&mut self) { unsafe { xm1_image_sensor_supply_stop_clock() }; }
    fn run(&mut self, list: List) -> bool {
        let first = match list { List::On => &ON[0], List::OnInReset => &ON_IN_RESET[0], List::Off => &OFF[0] };
        unsafe { xm1_image_sensor_supply_run_list(first) == 0 }
    }
    fn tell(&mut self, callback: Callback) {
        // SAFETY: a caller of the two switches gave the address of its function.
        unsafe { transmute::<usize, extern "C" fn()>(callback.get() as usize)() }
    }
}

#[no_mangle]
extern "C" fn xm1_image_sensor_supply_is_on() -> u32 { supply::is_on(&mut Camera).into() }
/// No caller has a use for stock's answer.
#[no_mangle]
extern "C" fn xm1_image_sensor_supply_switch(on: u32, begin: u32, end: u32) {
    let wanted = if on == 1 { Wanted::On } else { Wanted::Off };
    supply::request(&mut Camera, Request { wanted, told: [Callback::new(begin), Callback::new(end)] });
}
/// The cleaning's.
#[no_mangle]
extern "C" fn xm1_image_sensor_supply_switch_in_reset(on: u32, end: u32) {
    let wanted = if on == 1 { Wanted::OnInReset } else { Wanted::Off };
    supply::request(&mut Camera, Request { wanted, told: [Callback::new(end), None] });
}
