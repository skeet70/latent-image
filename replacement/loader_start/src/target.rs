//! Loader A's bindings and entries.

#[path = "../../primary_initializer/src.rs"]
mod publisher;

use crate::irq::{self, mask, mask::Cpsr, mask::MaskBits, Backend, Bank, SavedInterrupts};
use crate::meeting::Lamp;
use crate::page::{LENS_POWER, LENS_POWER_COPY, PAGE, PEER_ARRIVED};
use crate::startup::layout::{Domain, GuestAddress};
use crate::startup::{CodeAddress, Machine, Phase, PhaseRoutine, Startup};
use crate::{Board, EXCEPTION_HOOK};
use core::arch::{asm, global_asm};
use core::ptr::{read_volatile, write_volatile};
use xm1_trace_wire::witness_progress::{ALIAS, CORE1_FAULT_STEP, HALF_BIT, LAMP_LEVEL, LAMP_OWNER, LAMP_STORES};

const STARTUP: Startup = Startup::of(Domain::A);
const LAMP_PAD: u32 = 0xfff8_93c0;
const LAMP_LIT: u32 = 0x0004_0000;
const LAMP_DARK: u32 = 0x0004_0004;
const OWNER_CORE0: u32 = 1;

extern "C" {
    fn xm1_loader_clear(start: u32, bytes: u32);
    fn xm1_record_meeting_missed() -> !;
    fn xm1_stock_dispatch(reason: u32) -> !;
}

struct Cpu;

#[inline(always)]
fn load(address: u32) -> u32 {
    unsafe { read_volatile(address as *const u32) }
}

#[inline(always)]
fn store(address: u32, value: u32) {
    unsafe { write_volatile(address as *mut u32, value) }
}

impl Machine for Cpu {
    #[inline(always)]
    fn load(&self, at: GuestAddress) -> u32 {
        load(at.0)
    }

    #[inline(always)]
    fn store(&self, at: GuestAddress, value: u32) {
        store(at.0, value);
    }

    #[inline(always)]
    fn load_byte(&self, at: GuestAddress) -> u8 {
        unsafe { read_volatile(at.0 as *const u8) }
    }

    #[inline(always)]
    fn store_byte(&self, at: GuestAddress, value: u8) {
        unsafe { write_volatile(at.0 as *mut u8, value) }
    }

    #[inline(always)]
    fn call(&self, routine: CodeAddress, arguments: [u32; 3]) -> u32 {
        let routines = &STARTUP.routines;
        if routine == routines.core_index {
            return 0;
        }
        // Stock's object hook is empty, and its vector patch writes a 0 to `0x403a0`, which holds 0.
        if routine == routines.object_hook || routine == routines.patch_vectors {
            return 0;
        }
        if routine == routines.zero_words {
            unsafe { xm1_loader_clear(arguments[0], arguments[1]) };
            return 0;
        }
        let routine = unsafe { core::mem::transmute::<usize, extern "C" fn(u32, u32, u32) -> u32>(routine.0 as usize) };
        routine(arguments[0], arguments[1], arguments[2])
    }

    #[inline(always)]
    fn call_with_record(&self, routine: CodeAddress, first: u32, record: &[u32; 5]) -> u32 {
        let routine = unsafe { core::mem::transmute::<usize, extern "C" fn(u32, *const u32) -> u32>(routine.0 as usize) };
        routine(first, record.as_ptr())
    }

    #[inline(always)]
    fn phase(&self, routine: PhaseRoutine, phase: Phase) -> u32 {
        let routine = unsafe { core::mem::transmute::<usize, extern "C" fn(u32) -> u32>(routine.0 as usize) };
        routine(phase as u32)
    }

    #[inline(always)]
    fn publish_interfaces(&self) {
        unsafe { publisher::xm1_primary_initializer_publish() };
    }

    #[inline(always)]
    fn barrier(&self) {
        unsafe { asm!("dsb sy", options(nostack, preserves_flags)) };
    }

    #[inline(always)]
    fn pause(&self) {
        unsafe { asm!("nop", options(nomem, nostack, preserves_flags)) };
    }
}

impl Cpsr for Cpu {
    #[inline(always)]
    fn read_cpsr(&self) -> u32 {
        let cpsr: u32;
        unsafe { asm!("mrs {}, cpsr", out(reg) cpsr, options(nostack, preserves_flags)) };
        cpsr
    }

    #[inline(always)]
    fn mask(&self, bits: MaskBits) {
        unsafe {
            match bits {
                MaskBits::IrqFiq => asm!("cpsid if", options(nostack, preserves_flags)),
                MaskBits::Irq => asm!("cpsid i", options(nostack, preserves_flags)),
                MaskBits::Fiq => asm!("cpsid f", options(nostack, preserves_flags)),
            }
        }
    }

    #[inline(always)]
    fn unmask(&self, bits: MaskBits) {
        unsafe {
            match bits {
                MaskBits::IrqFiq => asm!("cpsie if", options(nostack, preserves_flags)),
                MaskBits::Irq => asm!("cpsie i", options(nostack, preserves_flags)),
                MaskBits::Fiq => asm!("cpsie f", options(nostack, preserves_flags)),
            }
        }
    }
}

impl Backend for Cpu {
    #[inline(always)]
    fn load_word(&self, at: irq::layout::GuestAddress) -> u32 {
        load(at.0)
    }

    #[inline(always)]
    fn store_word(&self, at: irq::layout::GuestAddress, value: u32) {
        store(at.0, value);
    }

    #[inline(always)]
    fn mask_irq(&self) -> SavedInterrupts {
        mask::save(self, MaskBits::Irq)
    }

    #[inline(always)]
    fn restore_irq(&self, saved: SavedInterrupts) {
        mask::restore(self, MaskBits::Irq, saved);
    }

    #[inline(always)]
    fn mask_irq_fiq(&self) -> SavedInterrupts {
        mask::save(self, MaskBits::IrqFiq)
    }

    #[inline(always)]
    fn restore_irq_fiq(&self, saved: SavedInterrupts) {
        mask::restore(self, MaskBits::IrqFiq, saved);
    }

    #[inline(always)]
    fn bank(&self) -> Bank {
        Bank::Primary
    }
}

impl Lamp for Cpu {
    #[inline(always)]
    fn claim(&self) -> bool {
        let held: u32;
        unsafe {
            asm!(
                "2: ldrex {held}, [{owner}]",
                "cmp {held}, #0",
                "bne 3f",
                "strex {held}, {own}, [{owner}]",
                "cmp {held}, #0",
                "bne 2b",
                "3:",
                held = out(reg) held,
                owner = in(reg) LAMP_OWNER | ALIAS,
                own = in(reg) OWNER_CORE0,
                options(nostack),
            )
        };
        held == 0
    }

    #[inline(always)]
    fn peer_frame_step(&self) -> u32 {
        load(CORE1_FAULT_STEP | ALIAS)
    }

    #[inline(always)]
    fn half_bit(&self) -> u32 {
        load(HALF_BIT | ALIAS)
    }
}

impl Board for Cpu {
    #[inline(always)]
    fn allow_floating_point(&self) {
        unsafe {
            asm!(
                "mrc p15, 0, r3, c1, c0, 2",
                "orr r3, r3, #0xf00000",
                "mcr p15, 0, r3, c1, c0, 2",
                "isb",
                "mov r3, #0",
                ".inst 0xeee83a10", // vmsr fpexc, r3
                out("r3") _,
                options(nostack),
            )
        };
    }

    #[inline(always)]
    fn darken_lamp(&self) {
        store(LAMP_PAD, LAMP_DARK);
        store(LAMP_LEVEL | ALIAS, 0);
        store(LAMP_STORES | ALIAS, 2);
    }

    #[inline(always)]
    fn report_missing_peer(&self) -> ! {
        unsafe { xm1_record_meeting_missed() }
    }

    #[inline(always)]
    fn dispatch(&self, reason: u32) -> ! {
        unsafe { xm1_stock_dispatch(reason) }
    }
}

#[no_mangle]
extern "C" fn xm1_loader_start(phase: u32) -> ! {
    crate::start(&Cpu, &STARTUP, PhaseRoutine(phase))
}

global_asm!(
    include_str!("entry.S"),
    lamp = const LAMP_PAD,
    lit = const LAMP_LIT,
    level = const (LAMP_LEVEL | ALIAS),
    page = const PAGE.0,
    lens_power = const LENS_POWER.0,
    copy = const (LENS_POWER_COPY.0 - PAGE.0),
    arrived = const (PEER_ARRIVED.0 - PAGE.0),
    hook = const EXCEPTION_HOOK.0,
);
