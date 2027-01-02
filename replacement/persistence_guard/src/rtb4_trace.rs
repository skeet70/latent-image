use core::arch::asm;
use core::ptr::addr_of;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use crate::{ENTRIES, Guard, Layer, Sink};

const RECORD_WORDS: usize = 8;
const CAPACITY: usize = 15;
const FULL: u32 = CAPACITY as u32 * 2;
const OVERFLOW: u32 = 1;
const UNTRUSTED: u32 = 2;

#[repr(C, align(64))]
struct Lane {
    open: AtomicU32,
    close: AtomicU32,
    embedded: AtomicU32,
    flags: AtomicU32,
    records: [[AtomicU32; RECORD_WORDS]; CAPACITY],
    reserved: [u32; 4],
}

const EMPTY_LANE: Lane = Lane {
    open: AtomicU32::new(0),
    close: AtomicU32::new(0),
    embedded: AtomicU32::new(0),
    flags: AtomicU32::new(0),
    records: [const { [const { AtomicU32::new(0) }; RECORD_WORDS] }; CAPACITY],
    reserved: [0; 4],
};

#[no_mangle]
#[used]
#[link_section = ".data.rtb4_guard_lanes"]
static XM1_RTB4_GUARD_LANES: [Lane; 2] = [EMPTY_LANE, EMPTY_LANE];

fn barrier() {
    unsafe { asm!("dsb sy", options(nostack, preserves_flags)) }
}

pub(super) struct Trace {
    lane: &'static Lane,
    next: u32,
    flags: u32,
    record: Option<&'static [AtomicU32; RECORD_WORDS]>,
    backup: [u32; 3],
}

impl Trace {
    pub(super) fn begin(index: usize, args: [u32; 4]) -> Self {
        let core_id: u32;
        // SAFETY: the trampoline has masked IRQ and FIQ, and selects its stack by the same ID.
        unsafe { asm!("mrc p14, 0, {id}, c2, c0, 0", id = out(reg) core_id, options(nomem, nostack, preserves_flags)) };
        let core = usize::from(core_id != 0x4003);
        let uncached = addr_of!(XM1_RTB4_GUARD_LANES).expose_provenance() | 0x4000_0000;
        // SAFETY: bit 30 aliases the two reserved, aligned lanes. Only this core writes its lane.
        let lane = unsafe { &*(uncached as *const Lane).add(core) };
        let previous = lane.open.load(Relaxed);
        let mut flags = lane.flags.load(Relaxed);
        let issuer = ENTRIES.get(index).is_some_and(|entry| entry.layer == Layer::Issuer);
        let (next, record) = match previous {
            at if at & 1 == 0 && at < FULL => (at + 2, lane.records.get(at as usize / 2)),
            FULL => {
                flags |= OVERFLOW;
                (FULL + 2, None)
            }
            at if at == FULL + 2 && issuer && flags & UNTRUSTED == 0 => (FULL + 4, None),
            _ => (0, None),
        };
        if next != 0 {
            // The closing word invalidates readers already between their two brackets.
            lane.close.store(next - 1, Relaxed);
            barrier();
            lane.open.store(next - 1, Relaxed);
            barrier();
        }
        let [key, value, mode, _] = args;
        Self { lane, next, flags, record, backup: [key, value, mode] }
    }

    fn write_event(&self, site: u16, disposition: u32, lr: u32, payload: [u32; 3]) {
        if let Some(record) = self.record {
            record[0].store(u32::from(site), Relaxed);
            record[1].store(disposition, Relaxed);
            record[2].store(lr, Relaxed);
            record[4].store(payload[0], Relaxed);
            record[5].store(payload[1], Relaxed);
            record[6].store(payload[2], Relaxed);
        }
    }

    pub(super) fn finish(self, status: i32) {
        if self.next == 0 {
            return;
        }
        if let Some(record) = self.record {
            record[3].store(status as u32, Relaxed);
        }
        self.lane.flags.store(self.flags, Relaxed);
        self.lane.embedded.store(self.next, Relaxed);
        barrier();
        self.lane.close.store(self.next, Relaxed);
        barrier();
        self.lane.open.store(self.next, Relaxed);
    }
}

impl Sink for Trace {
    fn persist_refused_from(&mut self, site: u16, lr: u32, _: u32, _: u8, _: u8, _: u8, offset: u32, length: u32) {
        let payload = if site == Guard::BackupWrite.entry().site { self.backup } else { [offset, length, 0] };
        self.write_event(site, 1, lr, payload);
    }

    fn admitted(&mut self, site: u16, lr: u32, _: u32) {
        self.write_event(site, 2, lr, self.backup);
    }

    fn storage_untrusted(&mut self, _: u16, _: u32, _: u32) {
        self.flags |= UNTRUSTED;
    }

    fn masked(&mut self, site: u16, target: u32, local: u32) {
        self.write_event(site, 3, 0, [target, local, 0]);
    }
}
