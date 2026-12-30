//! KD4c: what the owned interrupt vector does on each side of the handler, the FIQ hook and the slot switch.
//! `vectors.S` holds the frames, the mode switches and the handler call.

use super::{exception::*, Cpu, DOMAIN, DOMAIN_DATA};
use core::arch::asm;
use xm1_trace_wire::vector_progress::{self as page, Stage};
#[cfg(feature = "domain-a")]
use xm1_trace_wire::witness_progress as witness;

extern "C" {
    /// The loader's controller enter and leave.
    fn xm1_vector_enter() -> u32;
    fn xm1_vector_leave() -> u32;
    /// The witness's bounded wait on the global lock.
    pub fn xm1_spin_vector_wait();
    /// `cpu_submit_call`: runs a callback on another core and waits for its end.
    #[cfg(feature = "domain-a")]
    fn xm1_vector_submit(core: u32, callback: unsafe extern "C" fn() -> u32, payload: u32, length: u32);
    /// Loader B's `xm1_vector_switch`.
    #[cfg(feature = "domain-a")]
    fn xm1_vector_switch_secondary() -> u32;
    static xm1_vector_undefined: u32;
    static xm1_vector_svc: u32;
    static xm1_vector_reserved: u32;
    static xm1_vector_fiq: u32;
    static xm1_vector_irq: u32;
}

const STAGE: GuestAddress = GuestAddress(page::ALIAS | page::STAGES[match DOMAIN { Domain::A => 0, Domain::B => 1 }]);

/// Port 15's output word, pin 2: the lamp. Core 0's switch lights it, the first owned entry darkens it and the first
/// exit gives it its level back, while the tick leaf owns it.
#[cfg(feature = "domain-a")]
#[inline(always)]
fn lamp(lit: bool) {
    if Cpu.load_word(GuestAddress(witness::ALIAS | witness::LAMP_OWNER)) == 0 {
        Cpu.store_word(GuestAddress(0xfff8_93c0), if lit { 0x0004_0000 } else { 0x0004_0004 });
    }
}

#[inline(always)]
fn depth() -> u32 {
    Cpu.load_word(DOMAIN_DATA.words.handler_context)
}

#[inline(always)]
fn note(stage: Stage, depth: u32, first: u32) {
    Cpu.store_word(STAGE, stage as u32 | depth.min(page::DEPTH_MAX) << page::DEPTH_SHIFT | first);
}

/// Claims the global lock and returns the handler, 0 for none. The nesting count is already raised.
#[no_mangle]
#[inline(never)]
#[link_section = ".text.vector_open"]
pub extern "C" fn xm1_vector_open() -> u32 {
    let depth = depth();
    let last = Cpu.load_word(STAGE);
    let first = last & page::FIRST;
    #[cfg(feature = "domain-a")]
    if last == page::FIRST {
        lamp(false);
    }
    note(Stage::Entered, depth, first);
    lock_acquire(&Cpu, &DOMAIN_DATA);
    note(Stage::Claimed, depth, first);
    unsafe { xm1_vector_enter() }
}

/// Ends the interrupt after its handler and returns the `ExitClass`.
#[no_mangle]
#[inline(never)]
#[link_section = ".text.vector_close"]
pub extern "C" fn xm1_vector_close() -> u32 {
    let depth = depth();
    let first = Cpu.load_word(STAGE) & page::FIRST;
    note(Stage::Returned, depth, first);
    unsafe { xm1_vector_leave() };
    let ends_first = first != 0 && depth == 1;
    #[cfg(feature = "domain-a")]
    if ends_first {
        lamp(Cpu.load_word(GuestAddress(witness::ALIAS | witness::LAMP_LEVEL)) != 0);
    }
    note(Stage::Exit, depth, if ends_first { 0 } else { first });
    exit(&Cpu, &DOMAIN_DATA) as u32
}

#[no_mangle]
#[inline(never)]
#[link_section = ".text.vector_fiq_hook"]
pub extern "C" fn xm1_vector_fiq_hook(_kind: u32, frame: u32) {
    fiq_hook(&Cpu, &DOMAIN_DATA, FaultFrame(GuestAddress(frame)));
}

/// A vector slot: its offset, the stock body's offset in the loader and the owned body.
#[derive(Clone, Copy)]
struct Slot {
    offset: u32,
    stock: u32,
    owned: *const u32,
}

// The interrupt slot is last: every other entry is in place before the first owned interrupt.
#[link_section = ".text.vector_slots"]
static SLOTS: Table = Table([
    Slot { offset: 0x24, stock: 0x100, owned: &raw const xm1_vector_undefined },
    Slot { offset: 0x28, stock: 0x1b4, owned: &raw const xm1_vector_svc },
    Slot { offset: 0x34, stock: 0x168, owned: &raw const xm1_vector_reserved },
    Slot { offset: 0x3c, stock: 0x184, owned: &raw const xm1_vector_fiq },
    Slot { offset: 0x38, stock: 0x204, owned: &raw const xm1_vector_irq },
]);

struct Table([Slot; 5]);
// The pointers are link-time constants.
unsafe impl Sync for Table {}

/// Points this core's undefined, SVC, reserved, FIQ and interrupt slots at the owned bodies, with I and F masked.
/// Returns 0, or 1 and changes nothing: on the other core, inside an interrupt, or when a slot does not hold stock's
/// body.
#[no_mangle]
#[inline(never)]
#[link_section = ".text.vector_switch"]
pub extern "C" fn xm1_vector_switch() -> u32 {
    let (slots, loader) = match DOMAIN {
        Domain::A => (0, 0x4_0000),
        Domain::B => (0xffff_0000, 0xd_0000),
    };
    let cpsr: u32;
    unsafe { asm!("mrs {}, cpsr", "cpsid if", out(reg) cpsr, options(nostack, preserves_flags)) };
    let mut refused = Cpu.primary_identity() != matches!(DOMAIN, Domain::A) || depth() != 0;
    for slot in &SLOTS.0 {
        refused |= Cpu.load_word(GuestAddress(slots + slot.offset)) != loader + slot.stock;
    }
    if !refused {
        Cpu.store_word(STAGE, page::FIRST);
        #[cfg(feature = "domain-a")]
        lamp(true);
        for slot in &SLOTS.0 {
            Cpu.store_word(GuestAddress(slots + slot.offset), slot.owned as u32);
        }
        unsafe { asm!("dsb sy", "isb sy", options(nostack, preserves_flags)) };
    }
    unsafe {
        if cpsr & 0x40 == 0 {
            asm!("cpsie f", options(nostack, preserves_flags));
        }
        if cpsr & 0x80 == 0 {
            asm!("cpsie i", options(nostack, preserves_flags));
        }
    }
    refused as u32
}

/// Called by the journal's writer in task context on core 0 once `generation` is on the card. The image starts at
/// `SECONDARY_ARMED`. Generation 2 has core 1 switch; generation 3 has core 0 switch, if core 1's first owned interrupt has
/// ended. Any other call changes nothing.
#[cfg(feature = "domain-a")]
#[no_mangle]
#[inline(never)]
#[link_section = ".text.vector_after_write"]
pub extern "C" fn xm1_vector_after_write(generation: u32) {
    const STEP: GuestAddress = GuestAddress(page::ALIAS | page::STEP);
    match (generation, Cpu.load_word(STEP)) {
        (2, page::SECONDARY_ARMED) => {
            Cpu.store_word(STEP, page::SECONDARY_SWITCHED);
            unsafe { xm1_vector_submit(1, xm1_vector_switch_secondary, 0, 0) };
        }
        (3, page::SECONDARY_SWITCHED) => {
            let secondary = Cpu.load_word(GuestAddress(page::ALIAS | page::STAGES[1]));
            if secondary != 0 && secondary & page::FIRST == 0 && xm1_vector_switch() == 0 {
                Cpu.store_word(STEP, page::PRIMARY_SWITCHED);
            }
        }
        _ => {}
    }
}
