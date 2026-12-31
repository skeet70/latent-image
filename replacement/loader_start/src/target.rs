//! The bindings and entries of the loader the build selects.

#[cfg(feature = "domain-a")]
#[path = "../../primary_initializer/src.rs"]
mod publisher;

use crate::irq::{self, controller::Controller, mask, mask::Cpsr, mask::MaskBits, Backend, Bank, Handler, SavedInterrupts, Table};
#[cfg(feature = "domain-a")]
use crate::meeting::Lamp;
use crate::page::{LENS_POWER, LENS_POWER_COPY, PAGE, PEER_ARRIVED, PEER_STEP, PRIMARY_STEP};
use crate::startup::layout::{Domain, GuestAddress};
use crate::startup::{CodeAddress, Machine, Phase, PhaseRoutine, Startup};
use crate::{Board, Loader};
#[cfg(feature = "domain-a")]
use crate::PrimaryBoard;
use core::arch::{asm, global_asm};
use core::ptr::{read_volatile, write_volatile};
use xm1_trace_wire::journal::state::{PAINT, STARTED_FAULT_PAINTED, STARTED_IRQ_PAINTED};
use xm1_trace_wire::witness_progress::{ALIAS, LAMP_LEVEL};
#[cfg(feature = "domain-a")]
use xm1_trace_wire::witness_progress::{CORE1_FAULT_STEP, HALF_BIT, LAMP_OWNER, LAMP_OWNER_CORE0, LAMP_STORES};

#[cfg(feature = "domain-a")]
const PRIMARY: bool = true;
#[cfg(feature = "domain-b")]
const PRIMARY: bool = false;

/// Where each loader links and where its data starts, in the uncached alias.
const CODE: u32 = if PRIMARY { 0x4_0000 } else { 0xd_0000 };
const DATA: u32 = if PRIMARY { 0x4004_dae0 } else { 0x400d_daa0 };
/// The empty handler, whose address marks a line without a handler.
const UNHANDLED: u32 = CODE + 0x2840;
#[cfg(feature = "domain-b")]
const CYCLIC_EXPIRE: CodeAddress = CodeAddress(0xd_be70);

const LOADER: Loader = Loader {
    startup: Startup::of(if PRIMARY { Domain::A } else { Domain::B }),
    controller: Controller {
        table: Table::new(irq::layout::GuestAddress(DATA + 0x5e1c), Handler::from_static(UNHANDLED)),
        active: irq::layout::GuestAddress(DATA + 0x6a20),
        unhandled: irq::layout::GuestAddress(DATA + 0x6a1c),
    },
    doorbell_handler: CodeAddress(CODE + 0xb00),
    exception_hook: GuestAddress(DATA + 0x1634),
    step: if PRIMARY { PRIMARY_STEP } else { PEER_STEP },
};
const STARTUP: Startup = LOADER.startup;
/// Not word-aligned and in device memory, where the R4 faults on every unaligned access (DDI 0363E, "Memory attributes").
const SYSTEM_STACK: u32 = 0xc000_0002;
const LAMP_PAD: u32 = 0xfff8_93c0;
const LAMP_LIT: u32 = 0x0004_0000;
#[cfg(feature = "domain-a")]
const LAMP_DARK: u32 = 0x0004_0004;

extern "C" {
    fn xm1_loader_clear(start: u32, bytes: u32);
    #[cfg(feature = "domain-a")]
    fn xm1_record_meeting_missed() -> !;
    #[cfg(feature = "domain-a")]
    fn xm1_record_first_task_missing() -> !;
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
            return u32::from(!PRIMARY);
        }
        // Stock's object hook is empty, and its vector patch writes a 0 to the loader's `+0x3a0`, which holds 0.
        if routine == routines.object_hook || routine == routines.patch_vectors {
            return 0;
        }
        #[cfg(feature = "domain-b")]
        if routine == routines.configure_cyclics {
            crate::configure_cyclics(self, &STARTUP, CYCLIC_EXPIRE);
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
        #[cfg(feature = "domain-a")]
        unsafe { publisher::xm1_primary_initializer_publish() };
        #[cfg(feature = "domain-b")]
        crate::startup::interfaces_b::publish(self);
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
        if PRIMARY { Bank::Primary } else { Bank::Secondary }
    }
}

#[cfg(feature = "domain-a")]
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
                own = in(reg) LAMP_OWNER_CORE0,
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
    fn claim_interrupt_stack(&self) {
        for at in (STARTED_FAULT_PAINTED.0..STARTED_IRQ_PAINTED.1).step_by(4) { store(at, PAINT); }
        unsafe {
            asm!("cps #0x1f", "mov sp, {system}", "cps #0x17", "mov sp, {abort}", "cps #0x1b", "mov sp, {undefined}", "cps #0x13",
                system = in(reg) SYSTEM_STACK, abort = in(reg) STARTED_FAULT_PAINTED.1, undefined = in(reg) (STARTED_FAULT_PAINTED.0 + STARTED_FAULT_PAINTED.1) / 2,
                options(nostack))
        };
    }

    #[inline(always)]
    fn dispatch(&self, reason: u32) -> ! {
        unsafe { xm1_stock_dispatch(reason) }
    }
}

#[cfg(feature = "domain-a")]
impl PrimaryBoard for Cpu {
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
    fn report_missing_first_task(&self) -> ! {
        unsafe { xm1_record_first_task_missing() }
    }
}

#[no_mangle]
extern "C" fn xm1_loader_start(phase: u32) -> ! {
    #[cfg(feature = "domain-a")]
    crate::start_primary(&Cpu, &LOADER, PhaseRoutine(phase));
    #[cfg(feature = "domain-b")]
    crate::start_peer(&Cpu, &LOADER, PhaseRoutine(phase))
}

/// The scheduler and the task services of KD3 call it at its stock address.
#[cfg(feature = "domain-b")]
#[no_mangle]
#[link_section = ".text.loader_reset_task"]
extern "C" fn xm1_loader_reset_task(task: u32) {
    crate::reset_task(&Cpu, crate::startup::layout::Task(GuestAddress(task)));
}

global_asm!(
    include_str!("entry.S"),
    primary = const PRIMARY as u32,
    image = const CODE,
    data = const DATA,
    vectors = const if PRIMARY { 0 } else { 0xffff_0000u32 },
    lamp = const LAMP_PAD,
    lit = const LAMP_LIT,
    level = const (LAMP_LEVEL | ALIAS),
    page = const PAGE.0,
    lens_power = const LENS_POWER.0,
    copy = const (LENS_POWER_COPY.0 - PAGE.0),
    arrived = const (PEER_ARRIVED.0 - PAGE.0),
    step = const (PEER_STEP.0 - PAGE.0),
);
