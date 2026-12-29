//! What C1's persistence guard refused, read from its bank's `XM1_TRACE` (`replacement/trace` and
//! `replacement/persistence_guard` at 1e536f0a4, frozen). Each guard call counts in the core's counter of its entry.
//! A refused call leaves a `RetainedEnter` record (entry address, caller) and a `PersistRefused` record beside it, a
//! call let through the first alone. The keep-first ring takes them for an entry's first eight calls until the ring
//! fills; the refusal area takes an entry's first four records.

use crate::bus::Bus;
use xm1_trace_wire::guard_refusal::{counts, BACKUP_REQUESTS_EXPECTED, BACKUP_WRITE, ENTRIES};
use xm1_trace_wire::{Kind, RECORD_BYTES};

pub const MAGIC: u32 = u32::from_le_bytes(*b"XMTR");
/// Whether this build reads C1's trace: the K form's images leave the code out.
pub const BUILT: bool = cfg!(not(xm1_witness_form = "k"));
const CORES: u32 = 2;
pub const STATUS: u32 = 0x80;
pub const STATUS_STRIDE: u32 = 0x40;
pub const RING_COMMITTED: u32 = 0x04;
pub const AREA_COMMITTED: u32 = 0x3c;
pub const RING: u32 = 0x140;
pub const RING_STRIDE: u32 = 0x3000;
pub const RING_RECORDS: u32 = 384;
/// Core 0's counter of guard entry 0; core 1's lies `RING_STRIDE` above.
pub const COUNTERS: u32 = 0x2fc0;
pub const AREA: u32 = 0x6900;
pub const AREA_STRIDE: u32 = 0x300;
pub const AREA_RECORDS: u32 = 48;
/// The record site of guard entry 0; the others follow in entry order.
pub const FIRST_SITE: u32 = 0x384;

/// `summary`'s bits: the entry plus 1 (0: no refusal recorded), the refusing core, whether the field is known, and the
/// backup requests of both cores, saturating. Bits 8 to 15 are the field: a backup write's key, else the low byte of
/// the refused offset. Bits 0 to 7 are clear.
pub const ENTRY_SHIFT: u32 = 24;
pub const ON_CORE1: u32 = 1 << 30;
pub const FIELD_KNOWN: u32 = 1 << 31;
pub const REQUESTS_SHIFT: u32 = 16;

#[derive(Clone, Copy)]
struct Refusal {
    clock: u32,
    entry: u32,
    core: u32,
    field: Option<u32>,
    caller: u32,
}

fn present<B: Bus>(bus: &mut B, trace: u32) -> bool {
    bus.load32(trace) == MAGIC
}

fn calls<B: Bus>(bus: &mut B, trace: u32, core: u32, entry: u32) -> u32 {
    bus.load32(trace + COUNTERS + core * RING_STRIDE + 4 * entry)
}

fn backup_requests<B: Bus>(bus: &mut B, trace: u32) -> u32 {
    calls(bus, trace, 0, BACKUP_WRITE).saturating_add(calls(bus, trace, 1, BACKUP_WRITE))
}

/// The latest refusal among `count` records at `records`.
#[inline(never)]
fn latest<B: Bus>(bus: &mut B, records: u32, count: u32, core: u32) -> Option<Refusal> {
    let mut found = None;
    let mut caller = 0;
    let mut let_through = 0;
    for index in 0..count {
        let at = records + index * RECORD_BYTES;
        let head = bus.load32(at + 4);
        let entry = (head & 0xffff).wrapping_sub(FIRST_SITE);
        if entry >= ENTRIES {
            continue;
        }
        let kind = head >> 16 & 0x7f;
        if kind == Kind::RetainedEnter as u32 {
            caller = bus.load32(at + 12);
            if entry == BACKUP_WRITE {
                let_through += 1;
                // Without a refusal so far, a fourth call is one too many whatever the guard did with it.
                if let_through == BACKUP_REQUESTS_EXPECTED + 1 && found.is_none() {
                    found = Some(Refusal { clock: bus.load32(at), entry, core, field: None, caller });
                }
            }
        } else if kind == Kind::PersistRefused as u32 {
            found = Some(Refusal { clock: bus.load32(at), entry, core, field: Some(bus.load32(at + 12)), caller });
        }
    }
    found
}

/// The latest refusal either core's ring or refusal area holds.
#[inline(never)]
fn last<B: Bus>(bus: &mut B, trace: u32) -> Option<Refusal> {
    let mut last: Option<Refusal> = None;
    for core in 0..CORES {
        let status = trace + STATUS + core * STATUS_STRIDE;
        let ring = bus.load32(status + RING_COMMITTED).min(RING_RECORDS);
        let area = bus.load32(status + AREA_COMMITTED).min(AREA_RECORDS);
        for (records, count) in [(RING + core * RING_STRIDE, ring), (AREA + core * AREA_STRIDE, area)] {
            if let Some(found) = latest(bus, trace + records, count, core) {
                if last.map_or(true, |before| found.clock > before.clock) {
                    last = Some(found);
                }
            }
        }
    }
    last
}

/// Whether the guard refused a call since the trace came up.
#[inline(never)]
pub fn refused<B: Bus>(bus: &mut B, trace: u32) -> bool {
    if !present(bus, trace) {
        return false;
    }
    for core in 0..CORES {
        for entry in 0..ENTRIES {
            if entry != BACKUP_WRITE && counts(entry, false, 1) && calls(bus, trace, core, entry) != 0 {
                return true;
            }
        }
    }
    let requests = backup_requests(bus, trace);
    counts(BACKUP_WRITE, true, requests) || requests != 0 && last(bus, trace).is_some()
}

#[inline(never)]
pub fn summary<B: Bus>(bus: &mut B, trace: u32) -> u32 {
    if !present(bus, trace) {
        return 0;
    }
    let requests = backup_requests(bus, trace).min(0xff) << REQUESTS_SHIFT;
    let Some(last) = last(bus, trace) else { return requests };
    // A backup write's record holds key << 8 | value.
    let field = last.field.map_or(0, |field| FIELD_KNOWN | if last.entry == BACKUP_WRITE { field & 0xff00 } else { (field & 0xff) << 8 });
    requests | field | (last.entry + 1) << ENTRY_SHIFT | if last.core == 0 { 0 } else { ON_CORE1 }
}

/// The return address of the refusal `summary` names, 0 without one.
#[inline(never)]
pub fn caller<B: Bus>(bus: &mut B, trace: u32) -> u32 {
    if present(bus, trace) { last(bus, trace).map_or(0, |last| last.caller) } else { 0 }
}
