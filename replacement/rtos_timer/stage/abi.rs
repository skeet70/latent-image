//! TIMER A32 stage adapter: the stock entries over the owned heap core.
//!
//! `bank` builds the bodies for the fixed bank: each is exported as
//! `xm1_rtos_timer_<entry>_<domain>` and no stock-address veneer is emitted. `probe` adds
//! those veneers to a bank build for a standalone link.
#![cfg_attr(not(test), no_std)]

#[path = "../src/lib.rs"]
mod timer;

use core::arch::asm;
use timer::layout::{Domain, GuestAddress, KernelContext, LockRecord, TimerArena};
use timer::{insert, remove, tick, Capacity, Expiry, Machine, Scheduler, TimerEntry, TimerHeap};
#[cfg(feature = "progress")]
use timer::TimerError;

#[cfg(feature = "domain-a")]
const ENTRY: Domain = Domain::A;
#[cfg(feature = "domain-b")]
const ENTRY: Domain = Domain::B;

#[cfg(feature = "domain-a")]
const CONFIGURATION_WORD: GuestAddress = GuestAddress(0x4005_46d4);
#[cfg(feature = "domain-b")]
const CONFIGURATION_WORD: GuestAddress = GuestAddress(0x400e_4694);


const ARENA: TimerArena = ENTRY.timer_arena();

/// The owned arena's logical node bound; 184 nodes fit its 0x800 bytes.
#[cfg(not(feature = "capacity-control"))]
const TIMER_CAPACITY: Capacity = Capacity::from_static(ARENA.capacity);
/// The refusal control's bound, below the node count the K1 routes reach.
#[cfg(feature = "capacity-control")]
const TIMER_CAPACITY: Capacity = Capacity::from_static(CONTROL_CAPACITY);
#[cfg(feature = "capacity-control")]
const CONTROL_CAPACITY: u32 = 8;

const _: () = assert!(ARENA.fits());

#[inline(always)]
fn read(address: GuestAddress) -> u32 {
    unsafe { core::ptr::read_volatile(address.0 as *const u32) }
}

#[inline(always)]
fn write(address: GuestAddress, value: u32) {
    unsafe { core::ptr::write_volatile(address.0 as *mut u32, value) }
}

struct Cpu;

impl Machine for Cpu {
    fn load_word(&self, at: GuestAddress) -> u32 {
        read(at)
    }

    fn store_word(&self, at: GuestAddress, value: u32) {
        write(at, value)
    }
}

#[inline(always)]
fn current_context() -> KernelContext {
    KernelContext(GuestAddress(read(ENTRY.words().current_context)))
}

/// This domain's code's row of `xm1_trace_wire::display_progress` timer words.
#[cfg(feature = "progress")]
mod progress {
    use super::{read, write, GuestAddress, TimerError};
    use xm1_trace_wire::display_progress as row;

    #[cfg(feature = "domain-a")]
    const ROW: u32 = row::TIMER;
    #[cfg(feature = "domain-b")]
    const ROW: u32 = row::TIMER + row::TIMER_ROW_BYTES;

    #[derive(Clone, Copy)]
    #[repr(u32)]
    enum Refusal {
        Linked = row::TIMER_LINKED,
        Exhausted = row::TIMER_EXHAUSTED,
    }

    #[inline(always)]
    fn word(offset: u32) -> GuestAddress {
        GuestAddress(row::ALIAS | (row::BASE + ROW + offset))
    }

    #[inline(never)]
    #[link_section = ".text.timer_progress_refuse"]
    fn refuse(refusal: Refusal, entry: u32) {
        let at = word(refusal as u32);
        write(at, read(at).wrapping_add(1));
        write(word(row::TIMER_LAST_ENTRY), entry);
    }

    #[inline(always)]
    pub fn insert_refused(error: TimerError, entry: u32) {
        refuse(if let TimerError::Exhausted = error { Refusal::Exhausted } else { Refusal::Linked }, entry);
    }
}

#[inline(always)]
fn irq_masked() -> bool {
    let cpsr: u32;
    unsafe { asm!("mrs {cpsr}, cpsr", cpsr = out(reg) cpsr) };
    cpsr & 0x80 != 0
}

#[cfg(not(feature = "bank"))]
#[inline(always)]
fn irq_set() {
    unsafe {
        asm!(
            "mrs r3, cpsr",
            "orr r3, r3, #0x80",
            "msr cpsr_fc, r3",
            out("r3") _,
        )
    };
}

#[cfg(not(feature = "bank"))]
#[inline(always)]
fn irq_clear() {
    unsafe {
        asm!(
            "mrs r3, cpsr",
            "bic r3, r3, #0x80",
            "msr cpsr_fc, r3",
            out("r3") _,
        )
    };
}

// The fixed-bank stack admission refuses a CPSR write that is not a restored snapshot.
#[cfg(feature = "bank")]
#[inline(always)]
fn irq_set() {
    unsafe { asm!("cpsid i", options(nostack)) };
}

#[cfg(feature = "bank")]
#[inline(always)]
fn irq_clear() {
    unsafe { asm!("cpsie i", options(nostack)) };
}

#[inline(always)]
fn lock_entry(at: GuestAddress) -> extern "C" fn(u32) -> i32 {
    unsafe { core::mem::transmute::<u32, extern "C" fn(u32) -> i32>(read(at)) }
}

#[inline(always)]
fn acquire_lock(lock: LockRecord) {
    let acquire = lock_entry(lock.acquire());
    loop {
        irq_set();
        if acquire(lock.0 .0) == 0 {
            break;
        }
    }
}

#[cfg_attr(not(feature = "component"), inline(always))]
#[cfg_attr(feature = "component", inline(never))]
#[cfg_attr(feature = "component", link_section = ".text.timer_lock_release")]
fn release_lock(lock: LockRecord) {
    let release = lock_entry(lock.release());
    let _ = release(lock.0 .0);
}

impl Scheduler for Cpu {
    fn handler_context(&self) -> u32 {
        read(ENTRY.words().handler_context)
    }

    fn irq_masked(&self) -> bool {
        irq_masked()
    }

    fn release_lock(&self, lock: LockRecord) {
        release_lock(lock)
    }

    #[link_section = ".text.timer_lock_acquire"]
    fn acquire_lock(&self, lock: LockRecord) {
        acquire_lock(lock)
    }

    fn irq_clear(&self) {
        irq_clear()
    }

    fn irq_set(&self) {
        irq_set()
    }
}

#[inline(always)]
fn heap(context: KernelContext) -> TimerHeap {
    TimerHeap::from_context(&Cpu, context, TIMER_CAPACITY)
}

// Under `progress` the initialize, remove and tick bodies start at their entries; only insert keeps a veneer.
#[cfg_attr(not(any(feature = "bank", feature = "progress")), no_mangle)]
#[cfg_attr(feature = "progress", export_name = "xm1_rtos_timer_initialize")]
#[cfg_attr(all(feature = "bank", feature = "domain-a"), export_name = "xm1_rtos_timer_initialize_a")]
#[cfg_attr(all(feature = "bank", feature = "domain-b"), export_name = "xm1_rtos_timer_initialize_b")]
#[inline(never)]
#[link_section = ".text.timer_body_initialize"]
pub extern "C" fn xm1_rtos_timer_initialize_body() {
    timer::initialize(&Cpu, ENTRY, GuestAddress(read(CONFIGURATION_WORD)));
}

#[cfg_attr(not(feature = "bank"), no_mangle)]
#[cfg_attr(all(feature = "bank", feature = "domain-a"), export_name = "xm1_rtos_timer_insert_a")]
#[cfg_attr(all(feature = "bank", feature = "domain-b"), export_name = "xm1_rtos_timer_insert_b")]
#[inline(never)]
#[link_section = ".text.timer_body_insert"]
pub extern "C" fn xm1_rtos_timer_insert_body(context: KernelContext, entry: TimerEntry, expiry: u32) {
    let result = insert(&Cpu, heap(context), entry, Expiry(expiry));
    #[cfg(feature = "progress")]
    if let Err(error) = result {
        progress::insert_refused(error, entry.address().0);
    }
    #[cfg(not(feature = "progress"))]
    let _ = result;
}

#[cfg_attr(not(any(feature = "bank", feature = "progress")), no_mangle)]
#[cfg_attr(feature = "progress", export_name = "xm1_rtos_timer_remove")]
#[cfg_attr(all(feature = "bank", feature = "domain-a"), export_name = "xm1_rtos_timer_remove_a")]
#[cfg_attr(all(feature = "bank", feature = "domain-b"), export_name = "xm1_rtos_timer_remove_b")]
#[inline(never)]
#[link_section = ".text.timer_body_remove"]
pub extern "C" fn xm1_rtos_timer_remove_body(context: KernelContext, entry: TimerEntry) {
    let _ = remove(&Cpu, heap(context), entry);
}

#[cfg_attr(not(any(feature = "bank", feature = "progress")), no_mangle)]
#[cfg_attr(feature = "progress", export_name = "xm1_rtos_timer_tick")]
#[cfg_attr(all(feature = "bank", feature = "domain-a"), export_name = "xm1_rtos_timer_tick_a")]
#[cfg_attr(all(feature = "bank", feature = "domain-b"), export_name = "xm1_rtos_timer_tick_b")]
#[inline(never)]
#[link_section = ".text.timer_body_tick"]
pub extern "C" fn xm1_rtos_timer_tick_body() -> i32 {
    match tick(
        &Cpu,
        |_| heap(current_context()),
        |_| current_context().scheduler_lock(),
        |_m, callback, argument| unsafe {
            let invoke: extern "C" fn(u32) = core::mem::transmute::<u32, extern "C" fn(u32)>(callback.0);
            invoke(argument.0);
        },
    ) {
        Ok(()) => 0,
        Err(_) => -25,
    }
}

#[cfg(not(feature = "bank"))]
core::arch::global_asm!(
    ".pushsection .text.timer_insert, \"ax\", %progbits",
    ".arm",
    ".global xm1_rtos_timer_insert",
    ".type xm1_rtos_timer_insert, %function",
    "xm1_rtos_timer_insert:",
    "b xm1_rtos_timer_insert_body",
    ".size xm1_rtos_timer_insert, . - xm1_rtos_timer_insert",
    ".popsection",
);

#[cfg(not(any(feature = "bank", feature = "progress")))]
core::arch::global_asm!(
    ".pushsection .text.timer_initialize, \"ax\", %progbits",
    ".arm",
    ".global xm1_rtos_timer_initialize",
    ".type xm1_rtos_timer_initialize, %function",
    "xm1_rtos_timer_initialize:",
    "b xm1_rtos_timer_initialize_body",
    ".size xm1_rtos_timer_initialize, . - xm1_rtos_timer_initialize",
    ".popsection",
    ".pushsection .text.timer_remove, \"ax\", %progbits",
    ".arm",
    ".global xm1_rtos_timer_remove",
    ".type xm1_rtos_timer_remove, %function",
    "xm1_rtos_timer_remove:",
    "b xm1_rtos_timer_remove_body",
    ".size xm1_rtos_timer_remove, . - xm1_rtos_timer_remove",
    ".popsection",
    ".pushsection .text.timer_tick, \"ax\", %progbits",
    ".arm",
    ".global xm1_rtos_timer_tick",
    ".type xm1_rtos_timer_tick, %function",
    "xm1_rtos_timer_tick:",
    "b xm1_rtos_timer_tick_body",
    ".size xm1_rtos_timer_tick, . - xm1_rtos_timer_tick",
    ".popsection",
);

#[cfg(feature = "probe")]
macro_rules! probe_veneer {
    ($entry:literal, $domain:literal) => {
        concat!(
            ".pushsection .text.timer_", $entry, ", \"ax\", %progbits\n",
            ".arm\n",
            ".global xm1_rtos_timer_", $entry, "\n",
            ".type xm1_rtos_timer_", $entry, ", %function\n",
            "xm1_rtos_timer_", $entry, ":\n",
            "b xm1_rtos_timer_", $entry, "_", $domain, "\n",
            ".size xm1_rtos_timer_", $entry, ", . - xm1_rtos_timer_", $entry, "\n",
            ".popsection\n",
        )
    };
}

#[cfg(feature = "probe")]
macro_rules! probe_veneers {
    ($domain:literal) => {
        concat!(
            probe_veneer!("initialize", $domain),
            probe_veneer!("insert", $domain),
            probe_veneer!("remove", $domain),
            probe_veneer!("tick", $domain),
        )
    };
}

#[cfg(all(feature = "probe", feature = "domain-a"))]
core::arch::global_asm!(probe_veneers!("a"));
#[cfg(all(feature = "probe", feature = "domain-b"))]
core::arch::global_asm!(probe_veneers!("b"));

#[cfg(all(target_arch = "arm", not(test), any(not(feature = "component"), feature = "probe")))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
