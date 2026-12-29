//! The A32 entries. A stage patches `0x40b58` (`pop {r11, pc}`) to `b xm1_witness_tick_a`, `0x40cf4` (`bl 0x41668`)
//! to `bl xm1_witness_fault_a` and, in loader B, `0xd0b58` and `0xd0cf4` to the `_b` entries. The tick entries end in
//! the callback's own `pop {r11, pc}`; the fault entries restore r0 and r1 and branch to the stock log routine with
//! the patched `bl`'s return address. `xm1_witness_log_a` and `_b` are defined by the link script, as are the C1 form's
//! W2 stack tops `xm1_witness_stack_a` and `_b`.

use core::arch::{asm, global_asm};
use core::ptr::{read_volatile, write_volatile};

use crate::bus::Bus;
use crate::form::Form;
use crate::{fault, leaf};

#[cfg(xm1_witness_form = "k")]
static FORM: &Form = &crate::forms::k::FORM;
#[cfg(xm1_witness_form = "c1")]
static FORM: &Form = &crate::forms::c1::FORM;

const CORE1_LAMP: bool = cfg!(xm1_witness_core1_lamp);
const _: () = assert!(xm1_witness_panic::SVC_IMMEDIATE == crate::page::code::PANIC_SVC_IMMEDIATE);

/// `entry_sp` is sp at `xm1_witness_tick_a`, 0 outside the tick.
struct Hardware {
    entry_sp: u32,
}

impl Bus for Hardware {
    #[inline(always)]
    fn load32(&mut self, address: u32) -> u32 { unsafe { read_volatile(address as *const u32) } }
    #[inline(always)]
    fn load16(&mut self, address: u32) -> u16 { unsafe { read_volatile(address as *const u16) } }
    #[inline(always)]
    fn load8(&mut self, address: u32) -> u8 { unsafe { read_volatile(address as *const u8) } }
    #[inline(always)]
    fn store32(&mut self, address: u32, value: u32) { unsafe { write_volatile(address as *mut u32, value) } }
    #[inline(always)]
    fn test_terminal(&mut self) {
        xm1_witness_panic::halt(xm1_witness_panic::Unit::Witness, xm1_witness_panic::witness_line::TEST_TERMINAL)
    }
    #[inline(always)]
    fn outermost_tick(&mut self) -> bool {
        self.entry_sp > crate::bus::NESTED_TICK_SP && self.entry_sp <= crate::bus::OUTERMOST_TICK_SP
    }
    #[inline(always)]
    fn interrupted_pc(&mut self) -> (u32, bool) {
        if self.entry_sp == crate::bus::OUTERMOST_TICK_SP {
            let frame = self.load32(crate::bus::IRQ_FRAME_POINTER);
            (self.load32(frame + crate::bus::IRQ_FRAME_PC), false)
        } else {
            (self.load32(self.entry_sp + crate::bus::NESTED_FRAME_PC), true)
        }
    }
    /// Switches to the saved mode (System for User, which shares its bank and is the only mode with a zero low
    /// nibble), copies lr and switches back, with the current I, F and T bits kept.
    #[inline(always)]
    fn interrupted_lr(&mut self, spsr: u32) -> u32 {
        let cpsr: u32;
        unsafe { asm!("mrs {}, cpsr", out(reg) cpsr, options(nomem, nostack, preserves_flags)) };
        let mode = if spsr & 0xf == 0 { 0x1f } else { spsr & 0x1f };
        if mode == cpsr & 0x1f {
            return 0;
        }
        let lr: u32;
        unsafe {
            asm!(
                "msr cpsr_c, r1",
                "mov r3, lr",
                "msr cpsr_c, r2",
                in("r1") cpsr & !0x1f | mode,
                in("r2") cpsr,
                out("r3") lr,
                options(nomem, nostack, preserves_flags),
            )
        };
        lr
    }
}

/// The CP14 debug identity, 0x4003 on core 0 (as K6's `+0x1618` reads it).
#[inline(always)]
fn core1() -> bool {
    let identity: u32;
    unsafe { asm!("mrc p14, 0, {}, c2, c0, 0", out(reg) identity, options(nomem, nostack, preserves_flags)) };
    identity != 0x4003
}

#[no_mangle]
extern "C" fn xm1_witness_tick(entry_sp: u32) {
    leaf::core0_tick(&mut Hardware { entry_sp }, FORM);
}

#[no_mangle]
extern "C" fn xm1_witness_tick_core1() {
    if CORE1_LAMP {
        leaf::core1_tick(&mut Hardware { entry_sp: 0 }, FORM);
    }
}

#[no_mangle]
extern "C" fn xm1_witness_fault(class: u32, frame: u32) {
    if fault::fault(&mut Hardware { entry_sp: 0 }, FORM, class, frame, core1(), CORE1_LAMP) == fault::Outcome::Park {
        loop {
            unsafe { asm!("", options(nomem, nostack, preserves_flags)) };
        }
    }
}

// At `0x40b58` r0 holds `0x427b8`'s core index (from `0x40b3c`); the callback's frame {r11, lr} is still pushed. Core 0's
// leaf takes sp at entry as its argument.
// At `0x40cf4` r5 holds the class and r4 the frame, and r0 = r5, r1 = frame+0x3c are the log routine's arguments.
global_asm!(
    ".pushsection .text.xm1_witness_tick_a, \"ax\", %progbits",
    ".arm",
    ".global xm1_witness_tick_a",
    ".type xm1_witness_tick_a, %function",
    "xm1_witness_tick_a:",
    "cmp r0, #0",
    "moveq r0, sp",
    "bleq xm1_witness_tick",
    "pop {{r11, pc}}",
    ".size xm1_witness_tick_a, . - xm1_witness_tick_a",
    ".popsection",
    ".pushsection .text.xm1_witness_tick_b, \"ax\", %progbits",
    ".arm",
    ".global xm1_witness_tick_b",
    ".type xm1_witness_tick_b, %function",
    "xm1_witness_tick_b:",
    "cmp r0, #0",
    "blne xm1_witness_tick_core1",
    "pop {{r11, pc}}",
    ".size xm1_witness_tick_b, . - xm1_witness_tick_b",
    ".popsection",
);

// The C1 form leaves 16 B on the exception mode's 512 B stack and runs W2 on a private 256 B stack: C1's interrupt
// nest can overflow into the ABT stack.
#[cfg(xm1_witness_form = "c1")]
global_asm!(
    ".pushsection .text.xm1_witness_fault_a, \"ax\", %progbits",
    ".arm",
    ".global xm1_witness_fault_a",
    ".type xm1_witness_fault_a, %function",
    "xm1_witness_fault_a:",
    "push {{r0, r1, r12, lr}}",
    "mov r12, sp",
    "movw lr, #:lower16:xm1_witness_stack_a",
    "movt lr, #:upper16:xm1_witness_stack_a",
    "mov sp, lr",
    "push {{r4, r12}}",
    "mov r0, r5",
    "mov r1, r4",
    "bl xm1_witness_fault",
    "pop {{r4, r12}}",
    "mov sp, r12",
    "pop {{r0, r1, r12, lr}}",
    "b xm1_witness_log_a",
    ".size xm1_witness_fault_a, . - xm1_witness_fault_a",
    ".popsection",
    ".pushsection .text.xm1_witness_fault_b, \"ax\", %progbits",
    ".arm",
    ".global xm1_witness_fault_b",
    ".type xm1_witness_fault_b, %function",
    "xm1_witness_fault_b:",
    "push {{r0, r1, r12, lr}}",
    "mov r12, sp",
    "movw lr, #:lower16:xm1_witness_stack_b",
    "movt lr, #:upper16:xm1_witness_stack_b",
    "mov sp, lr",
    "push {{r4, r12}}",
    "mov r0, r5",
    "mov r1, r4",
    "bl xm1_witness_fault",
    "pop {{r4, r12}}",
    "mov sp, r12",
    "pop {{r0, r1, r12, lr}}",
    "b xm1_witness_log_b",
    ".size xm1_witness_fault_b, . - xm1_witness_fault_b",
    ".popsection",
);

#[cfg(xm1_witness_form = "k")]
global_asm!(
    ".pushsection .text.xm1_witness_fault_a, \"ax\", %progbits",
    ".arm",
    ".global xm1_witness_fault_a",
    ".type xm1_witness_fault_a, %function",
    "xm1_witness_fault_a:",
    "push {{r0, r1, r12, lr}}",
    "mov r0, r5",
    "mov r1, r4",
    "bl xm1_witness_fault",
    "pop {{r0, r1, r12, lr}}",
    "b xm1_witness_log_a",
    ".size xm1_witness_fault_a, . - xm1_witness_fault_a",
    ".popsection",
    ".pushsection .text.xm1_witness_fault_b, \"ax\", %progbits",
    ".arm",
    ".global xm1_witness_fault_b",
    ".type xm1_witness_fault_b, %function",
    "xm1_witness_fault_b:",
    "push {{r0, r1, r12, lr}}",
    "mov r0, r5",
    "mov r1, r4",
    "bl xm1_witness_fault",
    "pop {{r0, r1, r12, lr}}",
    "b xm1_witness_log_b",
    ".size xm1_witness_fault_b, . - xm1_witness_fault_b",
    ".popsection",
);

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    xm1_witness_panic::halt(xm1_witness_panic::Unit::Witness, 0)
}
