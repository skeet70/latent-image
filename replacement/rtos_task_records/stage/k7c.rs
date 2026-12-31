//! K7c: the entry domain's `+0x0` and `+0x4` entries branch to bank bodies over the typed record core with the stock record
//! policy, counting into `xm1_trace_wire::task_record_progress`.
//!
//! Variants: `c1-refusals-control` refuses live and stale records and a clear of a missing definition (C1 form);
//! `publish-stock-control` writes `C+0x24` where stock does; `mutant-keep-state` drops the `T+0xc` store;
//! `mutant-uncounted` counts nothing into `DIFFERENCES`.
#![cfg_attr(not(test), no_std)]

#[path = "../src/lib.rs"]
mod records;

#[cfg(feature = "domain-b")]
#[path = "../../rtos_layout/src/executing_core.rs"]
mod executing_core;

use core::arch::global_asm;
use core::ptr::{read_volatile, write_volatile};
#[cfg(feature = "mutant-keep-state")]
use records::layout::Task;
use records::layout::{Domain, GuestAddress, TaskSlot};
use records::{
    create_masked_at, delete_masked, DeleteMode, Difference, Machine, Publication, RecordPolicy, SavedInterrupts,
    TaskRecordError,
};
use xm1_trace_wire::task_record_progress as page;

extern "C" {
    fn xm1_task_mask_save() -> u32;
    fn xm1_task_mask_restore(saved: u32);
}

#[cfg(feature = "domain-a")]
const ENTRY: Domain = Domain::A;
#[cfg(feature = "domain-b")]
const ENTRY: Domain = Domain::B;

/// The counter page. Domain A's calls run on core 0 alone; domain B's run on both cores under no lock, so each core
/// has its own.
#[cfg(feature = "domain-a")]
#[inline(always)]
fn page() -> u32 {
    page::ALIAS | page::BASE
}
#[cfg(feature = "domain-b")]
#[inline(always)]
fn page() -> u32 {
    page::ALIAS | xm1_trace_wire::domain_b_progress::TASK_RECORD[executing_core::index()]
}

#[inline(always)]
fn load(at: u32) -> u32 {
    unsafe { read_volatile(at as *const u32) }
}

#[inline(always)]
fn store(at: u32, value: u32) {
    unsafe { write_volatile(at as *mut u32, value) }
}

struct Cpu;

impl Machine for Cpu {
    const RECORDS: RecordPolicy =
        if cfg!(feature = "c1-refusals-control") { RecordPolicy::Refuse } else { RecordPolicy::Stock };
    const PUBLICATION: Publication =
        if cfg!(feature = "publish-stock-control") { Publication::Stock } else { Publication::Last };

    fn load_word(&self, at: GuestAddress) -> u32 {
        load(at.0)
    }

    fn store_word(&self, at: GuestAddress, value: u32) {
        store(at.0, value)
    }

    fn load_byte(&self, at: GuestAddress) -> u8 {
        unsafe { read_volatile(at.0 as *const u8) }
    }

    fn store_byte(&self, at: GuestAddress, value: u8) {
        #[cfg(feature = "mutant-keep-state")]
        {
            let table = ENTRY.words().task(TaskSlot::new(1).unwrap()).0 .0;
            let offset = at.0.wrapping_sub(table);
            if offset < Task::SIZE * TaskSlot::COUNT && offset % Task::SIZE == 0x0c {
                return;
            }
        }
        unsafe { write_volatile(at.0 as *mut u8, value) }
    }

    fn mask_interrupts(&self) -> SavedInterrupts {
        SavedInterrupts(unsafe { xm1_task_mask_save() })
    }

    fn restore_interrupts(&self, saved: SavedInterrupts) {
        unsafe { xm1_task_mask_restore(saved.0) }
    }

    fn dmb(&self) {
        unsafe { core::arch::asm!("dmb sy", options(nostack, preserves_flags)) };
    }

    #[inline(never)]
    #[cfg_attr(feature = "mutant-uncounted", allow(unused_variables))]
    fn note(&self, difference: Difference) {
        #[cfg(not(feature = "mutant-uncounted"))]
        unsafe {
            let at = (page() + page::DIFFERENCES + difference as u32) as *mut u8;
            let count = read_volatile(at);
            write_volatile(at, count.saturating_add(1));
        }
    }
}

/// Counts the call and names it in `ENTERED`, interrupts masked.
#[inline(always)]
fn enter(op: u32, id: u32, call: u32) {
    let page = page();
    store(page + page::CALLS, load(page + page::CALLS).wrapping_add(call));
    store(page + page::ENTERED, op << 24 | id & 0x00ff_ffff);
}

#[inline(always)]
fn returned(op: u32, id: u32, status: i32) {
    store(page() + page::RETURNED, op << 24 | (status as u32 & 0xff) << 16 | id & 0xffff);
}

#[no_mangle]
#[inline(never)]
#[link_section = ".text.k7c_create_body"]
pub extern "C" fn xm1_k7c_task_create_body(id: u32, request_at: u32) -> i32 {
    let saved = Cpu.mask_interrupts();
    enter(page::OP_CREATE, id, 1);
    let status = match TaskSlot::new(id & 0xffff) {
        None => {
            Cpu.note(Difference::IdOutOfRange);
            TaskRecordError::InvalidSlot.status()
        }
        Some(slot) => match create_masked_at(&Cpu, ENTRY, slot, GuestAddress(request_at)) {
            Ok(slot) => {
                let page = page();
                let created = load(page + page::CREATED) & 0xffff_0000;
                store(page + page::CREATED, created.wrapping_add(1 << 16) | slot.get());
                0
            }
            Err(error) => error.status(),
        },
    };
    returned(page::OP_CREATE, id, status);
    Cpu.restore_interrupts(saved);
    status
}

#[no_mangle]
#[inline(never)]
#[link_section = ".text.k7c_delete_body"]
pub extern "C" fn xm1_k7c_task_delete_body(id: u32, mode: u32) -> i32 {
    let saved = Cpu.mask_interrupts();
    let (mode, op) = if mode == 1 { (DeleteMode::Reset, page::OP_RESET) } else { (DeleteMode::Clear, page::OP_CLEAR) };
    enter(op, id, page::DELETE_CALL);
    let status = match TaskSlot::new(id & 0xffff) {
        None => {
            Cpu.note(Difference::IdOutOfRange);
            TaskRecordError::InvalidSlot.status()
        }
        Some(slot) => delete_masked(&Cpu, ENTRY, slot, mode).map_or_else(TaskRecordError::status, |_| 0),
    };
    returned(op, id, status);
    Cpu.restore_interrupts(saved);
    status
}

global_asm!(
    ".pushsection .text.k7c_create_entry, \"ax\", %progbits",
    ".arm",
    ".global xm1_k7c_task_create",
    ".type xm1_k7c_task_create, %function",
    "xm1_k7c_task_create:",
    "b xm1_k7c_task_create_body",
    ".size xm1_k7c_task_create, . - xm1_k7c_task_create",
    ".popsection",
    ".pushsection .text.k7c_delete_entry, \"ax\", %progbits",
    ".arm",
    ".global xm1_k7c_task_delete",
    ".type xm1_k7c_task_delete, %function",
    "xm1_k7c_task_delete:",
    "b xm1_k7c_task_delete_body",
    ".size xm1_k7c_task_delete, . - xm1_k7c_task_delete",
    ".popsection",
);

#[cfg(all(target_arch = "arm", not(test)))]
xm1_witness_panic::panic_handler!(xm1_witness_panic::Unit::K7cRecords);
