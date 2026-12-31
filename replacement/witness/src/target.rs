//! The A32 entries. A stage patches `0x40b58` (`pop {r11, pc}`) to `b xm1_witness_tick_a`, `0x40cf4` (`bl 0x41668`)
//! to a `bl` that reaches `xm1_witness_fault_a` on core 0 through its core gate (`WitnessPlacement.hs`
//! `coreGateWords`) and, for core 1's lamp, `0xd0b58` and `0xd0cf4` to the `_b` entries. The tick entries end in
//! the callback's own `pop {r11, pc}`; the fault entries park with IRQs and FIQs masked. Stock's sequence after
//! `0x40cf4` erases and programs NAND when configuration item `0x266` bit 0 is set (`0x69cc6c`, `0xed468c`) and drives
//! SPI (`0x40df8`).

use core::arch::asm;
#[cfg(not(any(xm1_witness_spin, xm1_witness_core1, xm1_witness_off)))]
use core::arch::global_asm;
use core::ptr::{read_volatile, write_volatile};

use crate::bus::Bus;
use crate::form::Form;
#[cfg(not(any(xm1_witness_spin, xm1_witness_core1, xm1_witness_off)))]
use crate::{fault, leaf};

#[cfg(xm1_witness_spin)]
#[path = "spin_stubs.rs"]
mod spin_stubs;
#[cfg(xm1_witness_core1)]
#[path = "core1_stubs.rs"]
mod core1_stubs;
#[cfg(xm1_witness_off)]
#[path = "off_stubs.rs"]
mod off_stubs;
#[cfg(xm1_witness_check)]
#[path = "check_stubs.rs"]
mod check_stubs;

#[cfg(not(any(xm1_witness_check, xm1_witness_core1)))]
static FORM: &Form = &crate::forms::k::FORM;
#[cfg(any(xm1_witness_check, xm1_witness_core1))]
static FORM: &Form = &crate::forms::k::CHECKED;

#[cfg(not(any(xm1_witness_spin, xm1_witness_core1, xm1_witness_off)))]
const CORE1_LAMP: bool = cfg!(xm1_witness_core1_lamp);
const _: () = assert!(
    xm1_witness_panic::witness_line::TEST_TERMINAL == crate::leaf::TERMINAL_LINE
        && xm1_witness_panic::witness_line::CORE1_PROVEN == crate::leaf::TERMINAL_LINE + 1
);
const _: () = assert!(xm1_witness_panic::SVC_IMMEDIATE == crate::page::code::PANIC_SVC_IMMEDIATE);
const _: () = assert!(
    xm1_witness_panic::Unit::HelperCheck as u32 == crate::page::code::HELPER_CHECK
        && xm1_witness_panic::Unit::ThumbProbe as u32 == crate::page::code::THUMB_PROBE
);

#[cfg(not(any(xm1_witness_spin, xm1_witness_core1, xm1_witness_off)))]
global_asm!(".pushsection .unit_bits, \"a\", %progbits", ".word {bits}", ".popsection", bits = const crate::page::code::UNIT_BITS);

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
    fn anchor(&mut self, address: u32) -> u32 {
        let anchored: u32;
        unsafe { asm!("/* {} */", inlateout(reg) address => anchored, options(pure, nomem, nostack, preserves_flags)) };
        anchored
    }
    #[inline(always)]
    fn reply_function(&mut self) -> u32 {
        const WORD: u32 = crate::bus::SERVICE_REPLY + crate::bus::REPLY_FUNCTION;
        let address: u32;
        unsafe {
            asm!(
                "movw {0}, #{1}",
                "movt {0}, #{2}",
                out(reg) address,
                const WORD & 0xffff,
                const WORD >> 16,
                options(pure, nomem, nostack, preserves_flags),
            )
        };
        address
    }
    #[inline(always)]
    fn claim(&mut self, address: u32, value: u32) -> bool {
        let held: u32;
        unsafe {
            asm!(
                "2: ldrex {held}, [{address}]",
                "cmp {held}, #0",
                "bne 3f",
                "strex {held}, {value}, [{address}]",
                "cmp {held}, #0",
                "bne 2b",
                "mov {held}, {value}",
                "3:",
                held = out(reg) held,
                address = in(reg) address,
                value = in(reg) value,
                options(nostack),
            )
        };
        held == value
    }
    #[inline(always)]
    fn dsb(&mut self) { unsafe { asm!("dsb sy", options(nostack, preserves_flags)) } }
    #[inline(always)]
    fn region(&mut self, region: u32) -> [u32; 2] {
        let (base, rest): (u32, u32);
        unsafe {
            asm!(
                "mrs {flags}, cpsr",
                "cpsid i",
                "mrc p15, 0, {kept}, c6, c2, 0",
                "mcr p15, 0, {region}, c6, c2, 0",
                "isb",
                "mrc p15, 0, {base}, c6, c1, 0",
                "mrc p15, 0, {rest}, c6, c1, 2",
                "mrc p15, 0, {access}, c6, c1, 4",
                "orr {rest}, {rest}, {access}, lsl #16",
                "mcr p15, 0, {kept}, c6, c2, 0",
                "isb",
                "msr cpsr_c, {flags}",
                flags = out(reg) _,
                kept = out(reg) _,
                region = in(reg) region,
                base = out(reg) base,
                rest = out(reg) rest,
                access = out(reg) _,
                options(nomem, nostack, preserves_flags),
            )
        };
        [base, rest]
    }
    #[inline(always)]
    fn test_terminal(&mut self, line: u32) {
        xm1_witness_panic::halt(xm1_witness_panic::Unit::Witness, line)
    }
    #[inline(always)]
    fn outermost_tick(&mut self) -> bool {
        self.entry_sp > crate::bus::NESTED_TICK_SP && self.entry_sp <= crate::bus::OUTERMOST_TICK_SP
    }
    #[inline(always)]
    fn interrupted_pc(&mut self) -> (u32, bool) {
        let nested = self.entry_sp != crate::bus::OUTERMOST_TICK_SP;
        let frame = if nested { self.entry_sp + crate::bus::NESTED_FRAME } else { self.load32(crate::bus::IRQ_FRAME_POINTER) };
        (crate::fault::state_pc(self.load32(frame + crate::bus::IRQ_FRAME_PC), self.load32(frame)), nested)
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

#[cfg(not(any(xm1_witness_spin, xm1_witness_off)))]
/// The CP14 debug identity, 0x4003 on core 0 (as K6's `+0x1618` reads it).
#[inline(always)]
fn core1() -> bool {
    let identity: u32;
    unsafe { asm!("mrc p14, 0, {}, c2, c0, 0", out(reg) identity, options(nomem, nostack, preserves_flags)) };
    identity != 0x4003
}

#[cfg(not(any(xm1_witness_spin, xm1_witness_core1, xm1_witness_off)))]
#[no_mangle]
extern "C" fn xm1_witness_tick(entry_sp: u32) {
    leaf::core0_tick(&mut Hardware { entry_sp }, FORM);
}

#[cfg(not(any(xm1_witness_spin, xm1_witness_core1, xm1_witness_off)))]
#[no_mangle]
extern "C" fn xm1_witness_tick_core1() {
    if CORE1_LAMP {
        leaf::core1_tick(&mut Hardware { entry_sp: 0 }, FORM);
    }
}

#[cfg(not(any(xm1_witness_spin, xm1_witness_core1, xm1_witness_off)))]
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
// At `0x40cf4` r5 holds the class and r4 the frame.
#[cfg(not(any(xm1_witness_spin, xm1_witness_core1, xm1_witness_off)))]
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
    ".pushsection .text.xm1_witness_fault_a, \"ax\", %progbits",
    ".arm",
    ".global xm1_witness_fault_a",
    ".type xm1_witness_fault_a, %function",
    "xm1_witness_fault_a:",
    "push {{r0, r1, r12, lr}}",
    "mov r0, r5",
    "mov r1, r4",
    "bl xm1_witness_fault",
    "cpsid if",
    "b .",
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
    "cpsid if",
    "b .",
    ".size xm1_witness_fault_b, . - xm1_witness_fault_b",
    ".popsection",
);

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    xm1_witness_panic::halt(xm1_witness_panic::Unit::Witness, 0)
}
