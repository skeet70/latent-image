use crate::supply::{self, Contacts, Pins, Register, Start, Ticks};
use core::ptr::{read_volatile, write_volatile};

extern "C" {
    fn xm1_lens_power_mask() -> u32;
    fn xm1_lens_power_unmask(saved: u32);
    fn xm1_lens_power_delay(ticks: u32);
}

struct Controller;
impl Pins for Controller {
    fn load(&mut self, register: Register) -> u32 { unsafe { read_volatile(register as u32 as *const u32) } }
    fn store(&mut self, register: Register, value: u32) { unsafe { write_volatile(register as u32 as *mut u32, value) } }
    fn update(&mut self, register: Register, clear: u32, set: u32) {
        let saved = unsafe { xm1_lens_power_mask() };
        let value = self.load(register);
        self.store(register, value & !clear | set);
        unsafe { xm1_lens_power_unmask(saved) };
    }
    fn wait(&mut self, ticks: Ticks) { unsafe { xm1_lens_power_delay(ticks.0) } }
}

// `compare.ld` places a branch to each at the start, in this order.
core::arch::global_asm!(".section .entries, \"ax\"", ".arm", "b xm1_lens_power_rest", "b xm1_lens_power_on", "b xm1_lens_power_release", "b xm1_lens_power_confirm", "b xm1_lens_power_off");

#[no_mangle]
extern "C" fn xm1_lens_power_rest() { supply::rest(&mut Controller); }
#[no_mangle]
extern "C" fn xm1_lens_power_on(first: u32, second: u32) -> Contacts { supply::switch_on(&mut Controller, start(first, second)) }
#[no_mangle]
extern "C" fn xm1_lens_power_release(first: u32, second: u32) { supply::release_drive(&mut Controller, start(first, second)); }
#[no_mangle]
extern "C" fn xm1_lens_power_confirm(first: u32, second: u32) { supply::confirm(&mut Controller, start(first, second)); }
#[no_mangle]
extern "C" fn xm1_lens_power_off() {
    supply::cut(&mut Controller);
    supply::rest(&mut Controller);
}
fn start(first: u32, second: u32) -> Start { Start { first: first != 0, second: second != 0 } }

extern "C" { fn xm1_no_panic_is_reachable() -> !; }
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { unsafe { xm1_no_panic_is_reachable() } }
