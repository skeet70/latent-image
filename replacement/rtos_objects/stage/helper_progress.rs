//! K5 counters in `xm1_trace_wire::helper_progress`. Each domain's helpers run with I set on that domain's core and
//! count into that domain's page, so updates need no lock.

use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};
use xm1_trace_wire::{domain_b_harness, helper_progress as page};

use crate::layout::Domain;

/// The entry domain's page.
pub const PAGE: u32 = page::ALIAS
    | match crate::ENTRY {
        Domain::A => page::BASE,
        Domain::B => domain_b_harness::HELPER,
    };
const _: () = assert!(PAGE & 0xffff < 0x1000);

/// Only domain A's page has gate-task and call-site rows.
pub const ROWS: bool = matches!(crate::ENTRY, Domain::A);

/// The page's alias address, materialized at each use so that no register holds it across a call.
#[inline(always)]
fn word(offset: u32) -> *mut u32 {
    let base: u32;
    unsafe {
        asm!("movw {0}, #{low}", "movt {0}, #{high}", out(reg) base, low = const PAGE & 0xffff, high = const PAGE >> 16,
            options(nomem, nostack, preserves_flags))
    };
    (base + offset) as *mut u32
}

#[inline(always)]
fn read(offset: u32) -> u32 {
    unsafe { read_volatile(word(offset)) }
}

#[inline(always)]
fn write(offset: u32, value: u32) {
    unsafe { write_volatile(word(offset), value) }
}

/// The return address the entry stub stored for this call.
#[inline(always)]
pub fn caller() -> u32 {
    read(page::CALLER)
}

/// Adds one to the summary word at `offset`, wrapping.
#[inline(always)]
pub fn add(offset: u32) {
    let at = page::SUMMARY + offset;
    write(at, read(at).wrapping_add(1));
}

/// Adds one to the saturating high half of the summary word at `offset` when `high`, else to its low half.
#[inline(always)]
pub fn half(offset: u32, high: bool) {
    let at = page::SUMMARY + offset;
    let value = read(at);
    let shift = if high { 16 } else { 0 };
    if (value >> shift) & 0xffff != 0xffff {
        write(at, value + (1 << shift));
    }
}

#[inline(always)]
pub fn set(offset: u32, value: u32) {
    write(page::SUMMARY + offset, value);
}

/// Counts one call from `site` in its `SITES` row, claiming the first free row for a new site.
#[inline(always)]
pub fn site(site: u32) {
    if !ROWS {
        return;
    }
    let mut row = page::SITES;
    while row < page::WINDOW_BYTES {
        let held = read(row);
        if held == site {
            write(row + 4, read(row + 4).wrapping_add(1));
            return;
        }
        if held == 0 {
            write(row, site);
            write(row + 4, 1);
            return;
        }
        row += page::SITE_ROW_BYTES;
    }
    add(page::OTHER_SITES);
}

/// Records `helper` from `site` at `tick` as the last operation of domain A task `slot` when it is a gate task or,
/// in the `usb-rows` build, a USB task.
#[inline(always)]
pub fn gate(slot: u32, helper: u32, site: u32, tick: u32) {
    let mut index = 0;
    while index < page::GATE_TASKS.len() {
        if page::GATE_TASKS[index] == slot {
            let row = page::GATE + index as u32 * page::GATE_ROW_BYTES;
            write(row, site & 0x00ff_ffff | helper << 24);
            write(row + 4, tick);
            return;
        }
        index += 1;
    }
    #[cfg(feature = "usb-rows")]
    usb_gate(slot, helper, site, tick);
}

/// `gate` for the USB tasks' rows at `USB_GATE`.
#[cfg(feature = "usb-rows")]
#[inline(always)]
fn usb_gate(slot: u32, helper: u32, site: u32, tick: u32) {
    let mut index = 0;
    while index < page::USB_TASKS.len() {
        if page::USB_TASKS[index] == slot {
            let row = page::USB_GATE + index as u32 * page::GATE_ROW_BYTES;
            write(row, site & 0x00ff_ffff | helper << 24);
            write(row + 4, tick);
            return;
        }
        index += 1;
    }
}

/// Counts one operation a control variant examined and returns the count before it.
#[cfg(any(feature = "release-without-insert-control", feature = "short-arm-control"))]
#[inline(always)]
pub fn control() -> u32 {
    let at = page::SUMMARY + page::CONTROL;
    let before = read(at);
    write(at, before.wrapping_add(1));
    before
}
