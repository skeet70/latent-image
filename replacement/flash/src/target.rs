//! The charger's entries at fixed addresses (`flash-charger.ld`), and stock's services.

#![allow(unsafe_code)]

use core::arch::{asm, global_asm};
use core::ptr::{read_volatile, write_volatile};

use crate::charge::PulseRefused;
use crate::charger::{self, Bus, Percent, Pulse, Sender, Services, Settings, Slot, Task};
use crate::limit::{Allowance, Ticks};

extern "C" {
    fn stock_pulse_take(resource: u32, slot: *mut u32) -> i32;
    fn stock_pulse_program(slot: u32, pulse: *const Pulse) -> i32;
    fn stock_pulse_stop(slot: u32) -> i32;
    fn stock_pulse_free(slot: u32) -> i32;
    fn stock_wait(ticks: u32) -> i32;
    /// Defined nowhere: a panic that the compiler keeps does not link.
    fn xm1_flash_charger_has_no_panic() -> !;
}

const PULSE_TIMER: u32 = 0x14;

struct Hardware;

impl Bus for Hardware {
    const LEVEL_IS_PROVEN: bool = false;

    #[inline(always)]
    fn load32(&self, address: u32) -> u32 { unsafe { read_volatile(address as *const u32) } }
    #[inline(always)]
    fn store32(&mut self, address: u32, value: u32) { unsafe { write_volatile(address as *mut u32, value) } }
    #[inline(always)]
    fn store8(&mut self, address: u32, value: u8) { unsafe { write_volatile(address as *mut u8, value) } }
    #[inline(always)]
    fn barrier(&mut self) { unsafe { asm!("dsb", options(nostack, preserves_flags)) } }

    #[inline(always)]
    fn on_core0(&self) -> bool {
        let identity: u32;
        unsafe { asm!("mrc p14, 0, {}, c2, c0, 0", out(reg) identity, options(nomem, nostack, preserves_flags)) };
        identity == 0x4003
    }

    #[inline(always)]
    fn masked<R>(&mut self, run: impl FnOnce(&mut Self) -> R) -> R {
        let saved: u32;
        unsafe { asm!("mrs {}, cpsr", "cpsid if", out(reg) saved, options(nostack, preserves_flags)) };
        let result = run(self);
        unsafe { asm!("msr cpsr_c, {}", in(reg) saved, options(nostack, preserves_flags)) };
        result
    }
}

fn accepted(status: i32) -> Result<(), PulseRefused> {
    if status == 0 { Ok(()) } else { Err(PulseRefused) }
}

impl Services for Hardware {
    fn take_pulse_timer(&mut self) -> Result<Slot, PulseRefused> {
        let mut slot = 0;
        accepted(unsafe { stock_pulse_take(PULSE_TIMER, &mut slot) })?;
        Slot::from_word(slot).ok_or(PulseRefused)
    }

    fn program(&mut self, slot: Slot, pulse: &Pulse) -> Result<(), PulseRefused> {
        accepted(unsafe { stock_pulse_program(slot.word(), pulse) })
    }

    /// Stock's stop refuses a timer that was taken and not programmed; it is given back all the same.
    fn give_back(&mut self, slot: Slot) {
        unsafe {
            stock_pulse_stop(slot.word());
            stock_pulse_free(slot.word());
        }
    }

    fn wait(&mut self, ticks: Ticks) -> Result<(), PulseRefused> {
        accepted(unsafe { stock_wait(ticks.0) })
    }
}

#[no_mangle]
extern "C" fn xm1_charger_check() {
    charger::tick(&mut Hardware);
}

/// 0 to 4 for `Task`; `limit` is a request's. The entries do nothing for a word outside their type.
#[no_mangle]
extern "C" fn xm1_charger_run(task: u32, limit: u32) {
    let task = match task {
        0 => Allowance::new(limit).map(Task::Request),
        1 => Some(Task::Hold),
        2 => Some(Task::Poll),
        3 => Some(Task::Fired),
        4 => Some(Task::End),
        _ => None,
    };
    if let Some(task) = task {
        charger::run(&mut Hardware, task);
    }
}

#[no_mangle]
extern "C" fn xm1_charger_start(percent: u32, frequency: u32, wait: u32, restart: u32) {
    if let (Some(level), Some(settings)) = (Percent::new(percent), Settings::from_items(frequency, wait, restart)) {
        charger::start(&mut Hardware, level, settings);
    }
}

/// 1 gives the sender's leave, anything else withdraws it.
#[no_mangle]
extern "C" fn xm1_charger_set_leave(sender: u32, granted: u32) {
    if let Some(sender) = Sender::from_word(sender) {
        charger::set_leave(&mut Hardware, sender, granted == 1);
    }
}

global_asm!(
    r#"
    .pushsection .text.xm1_charger_entries, "ax", %progbits
    .arm
    .global xm1_charger_entries
xm1_charger_entries:
    b 1f
    b xm1_charger_run
    b xm1_charger_start
    b xm1_charger_set_leave

    @ The branch the stage takes from the fault path's tail.
    .global xm1_charger_tick_tail
xm1_charger_tick_tail:
    udf #0

1:  push {{r0-r3, r12, lr}}
    bl xm1_charger_check
    pop {{r0-r3, r12, lr}}
    b xm1_charger_tick_tail
    .popsection
"#
);

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { xm1_flash_charger_has_no_panic() }
}
