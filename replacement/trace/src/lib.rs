#![cfg_attr(not(test), no_std)]
#![deny(unsafe_op_in_unsafe_fn)]

//! Interface telemetry for the C1 bank (schema 1): one fixed structure, `XM1_TRACE`, with a header,
//! per-core status words, per-core panic records, and per core a keep-first ring, a wrapping ring
//! and a saturating counter table. Records are 16 bytes; a reader drops a slot whose kind is zero.
//! No locks and no allocation; every entry point is callable from interrupt context.
//!
//! The two cores' L1 data caches are not coherent (`replacement/embassy_platform/src/platform.rs`),
//! so on the camera every access goes through the bit-30 uncached alias, which boot-ROM MPU region 2
//! maps normal, shareable and non-cacheable (E-XM1-MPU-BOOT-RECORD-150). Claims use `ldrex`/`strex`
//! (`compare_exchange_weak`) with at most [`ATTEMPTS`] tries; an exhausted claim drops the event and
//! counts it. Rings and counters are per core, so no claim relies on a cross-core monitor.

use core::sync::atomic::{fence, AtomicU16, AtomicU32, AtomicU8, AtomicUsize, Ordering};

#[cfg(test)]
mod tests;

pub const MAGIC: u32 = u32::from_le_bytes(*b"XMTR");
/// Written last, after the panic record's other words.
pub const PANIC_MAGIC: u32 = u32::from_le_bytes(*b"XMPN");
pub const SCHEMA: u32 = 1;
pub const RECORD_BYTES: u32 = 16;
pub const CORES: usize = 2;
pub const KEEP_FIRST: usize = 384;
pub const WRAPPING: usize = 256;
pub const COUNTERS: usize = 512;
pub const HALT_RECORDS: usize = 6;
/// Exclusive attempts per claim or increment before the event is dropped and counted.
pub const ATTEMPTS: usize = 4;
/// Kernel-entry counters per domain: index `domain * SERVICE_ENTRIES + entry`.
pub const SERVICE_ENTRIES: u16 = 192;
/// Owned counters follow the two domains' kernel-entry counters.
pub const OWNED_BASE: u16 = 2 * SERVICE_ENTRIES;
pub const OWNED_COUNTERS: u16 = COUNTERS as u16 - OWNED_BASE;

/// Byte offsets of the schema-1 structure.
pub const STATUS_OFFSET: u32 = 0x80;
pub const STATUS_STRIDE: u32 = 0x40;
pub const PANIC_OFFSET: u32 = 0x100;
pub const PANIC_STRIDE: u32 = 0x20;
pub const CORE_OFFSET: u32 = 0x140;

pub type Xm1Trace = Trace<KEEP_FIRST, WRAPPING, COUNTERS>;
pub const XM1_TRACE_BYTES: usize = 0x6140;
const _: () = assert!(core::mem::size_of::<Xm1Trace>() == XM1_TRACE_BYTES);

#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    RetainedEnter = 1,
    RetainedReturn = 2,
    PeerPost = 3,
    PeerRefused = 4,
    PersistRefused = 5,
    Halt = 6,
    HeapRefusal = 7,
    Panic = 8,
    CompletionTimeout = 9,
    Milestone = 10,
    KernelPost = 11,
}

impl Kind {
    pub const fn from_byte(byte: u8) -> Option<Kind> {
        Some(match byte {
            1 => Kind::RetainedEnter,
            2 => Kind::RetainedReturn,
            3 => Kind::PeerPost,
            4 => Kind::PeerRefused,
            5 => Kind::PersistRefused,
            6 => Kind::Halt,
            7 => Kind::HeapRefusal,
            8 => Kind::Panic,
            9 => Kind::CompletionTimeout,
            10 => Kind::Milestone,
            11 => Kind::KernelPost,
            _ => return None,
        })
    }
}

/// Context bytes: `1..=0x7f` a task id, these otherwise.
pub mod context {
    pub const UNKNOWN: u8 = 0x00;
    pub const IRQ: u8 = 0x81;
    pub const FIQ: u8 = 0x82;
    pub const ABORT: u8 = 0x83;
    pub const UNDEFINED: u8 = 0x84;
}

/// Milestone ids; bit `id` of a core's milestone word records that it was reached.
pub mod milestone {
    pub const BANK_ENTRY: u32 = 1;
    pub const ROOT_ENABLE: u32 = 2;
    pub const FIRST_FRAME_SUBMITTED: u32 = 3;
    pub const FIRST_IDLE: u32 = 4;
}

/// `PersistRefused` operations.
pub mod persist {
    pub const PROGRAM: u8 = 1;
    pub const ERASE: u8 = 2;
}

/// Word 0 of `PeerPost` and `PeerRefused`.
pub const fn peer_word(sender: u8, queue: u8, operation: u16) -> u32 {
    (sender as u32) << 24 | (queue as u32) << 16 | operation as u32
}

/// Word 0 of `KernelPost`.
pub const fn kernel_post_word(queue: u8, operation: u16) -> u32 { (queue as u32) << 16 | operation as u32 }

/// Word 0 of `PersistRefused`; a length of 2^20 or more saturates.
pub const fn persist_word(operation: u8, record_kind: u8, bank: u8, length: u32) -> u32 {
    let length = if length > 0xf_ffff { 0xf_ffff } else { length };
    ((operation & 0xf) as u32) << 28 | ((record_kind & 0xf) as u32) << 24 | ((bank & 0xf) as u32) << 20 | length
}

/// The counter of kernel entry `entry` of `domain` (0 = A, 1 = B).
pub const fn service_counter(domain: u8, entry: u16) -> Option<u16> {
    if domain < 2 && entry < SERVICE_ENTRIES { Some(domain as u16 * SERVICE_ENTRIES + entry) } else { None }
}

/// The `n`th owned counter (driver register writes and other count-only events).
pub const fn owned_counter(n: u16) -> Option<u16> {
    if n < OWNED_COUNTERS { Some(OWNED_BASE + n) } else { None }
}

/// FNV-1a 32 of a path, for panic locations.
pub const fn file_id(path: &str) -> u32 {
    let bytes = path.as_bytes();
    let mut hash = 0x811c_9dc5u32;
    let mut index = 0;
    while index < bytes.len() {
        hash = (hash ^ bytes[index] as u32).wrapping_mul(0x0100_0193);
        index += 1;
    }
    hash
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Record {
    pub clock: u32,
    pub site: u16,
    /// The kind byte without the wrapping ring's lap bit.
    pub kind: u8,
    pub context: u8,
    pub words: [u32; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClockProvenance {
    /// A four-character code, little-endian ASCII, naming the owned clock read.
    pub source: u32,
    /// Ticks per second; 0 when not established.
    pub hz: u32,
    /// The value at which the clock wraps; 0 for 2^32.
    pub modulus: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HaltRecord {
    pub address: u32,
    pub bytes: u32,
}

/// What `init` writes besides the clock provider.
#[derive(Clone, Copy, Debug)]
pub struct Setup<'a> {
    /// The plain-view address of the structure.
    pub base: u32,
    pub build_id: u32,
    pub clock: ClockProvenance,
    /// At most [`HALT_RECORDS`]; the rest are not referenced.
    pub halt_records: &'a [HaltRecord],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Placement {
    KeepFirst(u32),
    Wrapping(u32),
    /// Another writer of this core held the wrapping ring.
    Contended,
    /// Every exclusive attempt failed.
    Lost,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ring {
    KeepFirst,
    Wrapping,
}

/// A record a reader accepted, with its ring and absolute index.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Entry {
    pub ring: Ring,
    pub index: u32,
    pub record: Record,
}

#[repr(C)]
struct Slot {
    clock: AtomicU32,
    site: AtomicU16,
    kind: AtomicU8,
    context: AtomicU8,
    words: [AtomicU32; 2],
}

impl Slot {
    const fn new() -> Self {
        Self { clock: AtomicU32::new(0), site: AtomicU16::new(0), kind: AtomicU8::new(0), context: AtomicU8::new(0), words: [AtomicU32::new(0), AtomicU32::new(0)] }
    }

    fn fill(&self, record: &Record) {
        self.clock.store(record.clock, Ordering::Relaxed);
        self.site.store(record.site, Ordering::Relaxed);
        self.context.store(record.context, Ordering::Relaxed);
        self.words[0].store(record.words[0], Ordering::Relaxed);
        self.words[1].store(record.words[1], Ordering::Relaxed);
    }

    fn load(&self, kind: u8) -> Record {
        Record {
            clock: self.clock.load(Ordering::Relaxed),
            site: self.site.load(Ordering::Relaxed),
            kind,
            context: self.context.load(Ordering::Relaxed),
            words: [self.words[0].load(Ordering::Relaxed), self.words[1].load(Ordering::Relaxed)],
        }
    }
}

const fn zeros<const N: usize>() -> [AtomicU32; N] {
    [const { AtomicU32::new(0) }; N]
}

#[repr(C)]
struct Header {
    magic: AtomicU32,
    schema: AtomicU32,
    total_bytes: AtomicU32,
    base: AtomicU32,
    build_id: AtomicU32,
    record_bytes: AtomicU32,
    cores: AtomicU32,
    keep_capacity: AtomicU32,
    wrap_capacity: AtomicU32,
    counter_capacity: AtomicU32,
    clock_source: AtomicU32,
    clock_hz: AtomicU32,
    clock_modulus: AtomicU32,
    panic_offset: AtomicU32,
    core_offset: AtomicU32,
    core_stride: AtomicU32,
    halt_count: AtomicU32,
    halts: [[AtomicU32; 2]; HALT_RECORDS],
    reserved: [AtomicU32; 3],
}

#[repr(C)]
struct Status {
    keep_claimed: AtomicU32,
    keep_committed: AtomicU32,
    /// Records diverted from a full keep-first ring.
    keep_dropped: AtomicU32,
    /// Absolute count of wrapping-ring records written.
    wrap_written: AtomicU32,
    wrap_active: AtomicU32,
    wrap_contended: AtomicU32,
    claim_lost: AtomicU32,
    counter_lost: AtomicU32,
    milestones: AtomicU32,
    panics: AtomicU32,
    /// Records and counts core 1 dropped because the header was not yet written.
    pre_init_dropped: AtomicU32,
    reserved: [AtomicU32; 5],
}

#[repr(C)]
struct PanicRecord {
    magic: AtomicU32,
    count: AtomicU32,
    clock: AtomicU32,
    task: AtomicU32,
    pc: AtomicU32,
    lr: AtomicU32,
    location: AtomicU32,
    core: AtomicU32,
}

#[repr(C, align(32))]
struct Rings<const K: usize, const W: usize, const C: usize> {
    keep: [Slot; K],
    wrap: [Slot; W],
    counters: [AtomicU32; C],
}

/// `K` keep-first slots, `W` wrapping slots (a power of two) and `C` counters per core.
#[repr(C, align(32))]
pub struct Trace<const K: usize, const W: usize, const C: usize> {
    header: Header,
    status: [Status; CORES],
    panic: [PanicRecord; CORES],
    cores: [Rings<K, W, C>; CORES],
}

/// A saturating increment with at most [`ATTEMPTS`] exclusive tries; false when every try failed.
fn saturating_increment(cell: &AtomicU32) -> bool {
    for _ in 0..ATTEMPTS {
        let value = cell.load(Ordering::Relaxed);
        if value == u32::MAX {
            return true;
        }
        if cell.compare_exchange_weak(value, value + 1, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
            return true;
        }
    }
    false
}

fn set_bits(cell: &AtomicU32, bits: u32) {
    for _ in 0..ATTEMPTS {
        let value = cell.load(Ordering::Relaxed);
        if value & bits == bits || cell.compare_exchange_weak(value, value | bits, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
            return;
        }
    }
}

enum Claim {
    Got(u32),
    Full,
    Lost,
}

fn claim_below(cell: &AtomicU32, capacity: u32) -> Claim {
    for _ in 0..ATTEMPTS {
        let value = cell.load(Ordering::Relaxed);
        if value >= capacity {
            return Claim::Full;
        }
        if cell.compare_exchange_weak(value, value + 1, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
            return Claim::Got(value);
        }
    }
    Claim::Lost
}

impl<const K: usize, const W: usize, const C: usize> Trace<K, W, C> {
    const WRAP_IS_POWER_OF_TWO: () = assert!(W.is_power_of_two() && K > 0 && C > 0);

    pub const fn new() -> Self {
        let () = Self::WRAP_IS_POWER_OF_TWO;
        const STATUS: Status = Status {
            keep_claimed: AtomicU32::new(0),
            keep_committed: AtomicU32::new(0),
            keep_dropped: AtomicU32::new(0),
            wrap_written: AtomicU32::new(0),
            wrap_active: AtomicU32::new(0),
            wrap_contended: AtomicU32::new(0),
            claim_lost: AtomicU32::new(0),
            counter_lost: AtomicU32::new(0),
            milestones: AtomicU32::new(0),
            panics: AtomicU32::new(0),
            pre_init_dropped: AtomicU32::new(0),
            reserved: zeros(),
        };
        const PANIC: PanicRecord = PanicRecord {
            magic: AtomicU32::new(0),
            count: AtomicU32::new(0),
            clock: AtomicU32::new(0),
            task: AtomicU32::new(0),
            pc: AtomicU32::new(0),
            lr: AtomicU32::new(0),
            location: AtomicU32::new(0),
            core: AtomicU32::new(0),
        };
        Self {
            header: Header {
                magic: AtomicU32::new(0),
                schema: AtomicU32::new(0),
                total_bytes: AtomicU32::new(0),
                base: AtomicU32::new(0),
                build_id: AtomicU32::new(0),
                record_bytes: AtomicU32::new(0),
                cores: AtomicU32::new(0),
                keep_capacity: AtomicU32::new(0),
                wrap_capacity: AtomicU32::new(0),
                counter_capacity: AtomicU32::new(0),
                clock_source: AtomicU32::new(0),
                clock_hz: AtomicU32::new(0),
                clock_modulus: AtomicU32::new(0),
                panic_offset: AtomicU32::new(0),
                core_offset: AtomicU32::new(0),
                core_stride: AtomicU32::new(0),
                halt_count: AtomicU32::new(0),
                halts: [const { [AtomicU32::new(0), AtomicU32::new(0)] }; HALT_RECORDS],
                reserved: zeros(),
            },
            status: [STATUS, STATUS],
            panic: [PANIC, PANIC],
            cores: [const { Rings { keep: [const { Slot::new() }; K], wrap: [const { Slot::new() }; W], counters: zeros() } }; CORES],
        }
    }

    /// Writes the header, the magic last. Records already written are kept.
    pub fn initialize(&self, setup: &Setup<'_>) {
        let header = &self.header;
        header.schema.store(SCHEMA, Ordering::Relaxed);
        header.total_bytes.store(core::mem::size_of::<Self>() as u32, Ordering::Relaxed);
        header.base.store(setup.base, Ordering::Relaxed);
        header.build_id.store(setup.build_id, Ordering::Relaxed);
        header.record_bytes.store(RECORD_BYTES, Ordering::Relaxed);
        header.cores.store(CORES as u32, Ordering::Relaxed);
        header.keep_capacity.store(K as u32, Ordering::Relaxed);
        header.wrap_capacity.store(W as u32, Ordering::Relaxed);
        header.counter_capacity.store(C as u32, Ordering::Relaxed);
        header.clock_source.store(setup.clock.source, Ordering::Relaxed);
        header.clock_hz.store(setup.clock.hz, Ordering::Relaxed);
        header.clock_modulus.store(setup.clock.modulus, Ordering::Relaxed);
        header.panic_offset.store(PANIC_OFFSET, Ordering::Relaxed);
        header.core_offset.store(CORE_OFFSET, Ordering::Relaxed);
        header.core_stride.store(core::mem::size_of::<Rings<K, W, C>>() as u32, Ordering::Relaxed);
        let halts = &setup.halt_records[..setup.halt_records.len().min(HALT_RECORDS)];
        header.halt_count.store(halts.len() as u32, Ordering::Relaxed);
        for (cell, halt) in header.halts.iter().zip(halts) {
            cell[0].store(halt.address, Ordering::Relaxed);
            cell[1].store(halt.bytes, Ordering::Relaxed);
        }
        fence(Ordering::Release);
        header.magic.store(MAGIC, Ordering::Relaxed);
    }

    /// Writes one record to `core`'s keep-first ring while it has room, else to its wrapping ring.
    pub fn write(&self, core: usize, record: Record) -> Placement {
        let core = core % CORES;
        let status = &self.status[core];
        let rings = &self.cores[core];
        let kind = record.kind & 0x7f;
        match claim_below(&status.keep_claimed, K as u32) {
            Claim::Got(index) => {
                let slot = &rings.keep[index as usize];
                slot.fill(&record);
                fence(Ordering::Release);
                slot.kind.store(kind, Ordering::Relaxed);
                saturating_increment(&status.keep_committed);
                Placement::KeepFirst(index)
            }
            Claim::Full => {
                saturating_increment(&status.keep_dropped);
                self.write_wrapping(status, rings, record, kind)
            }
            Claim::Lost => {
                saturating_increment(&status.claim_lost);
                Placement::Lost
            }
        }
    }

    fn write_wrapping(&self, status: &Status, rings: &Rings<K, W, C>, record: Record, kind: u8) -> Placement {
        let mut taken = false;
        for _ in 0..ATTEMPTS {
            match status.wrap_active.compare_exchange_weak(0, 1, Ordering::Acquire, Ordering::Relaxed) {
                Ok(_) => {
                    taken = true;
                    break;
                }
                Err(0) => {}
                Err(_) => {
                    saturating_increment(&status.wrap_contended);
                    return Placement::Contended;
                }
            }
        }
        if !taken {
            saturating_increment(&status.claim_lost);
            return Placement::Lost;
        }
        let index = status.wrap_written.load(Ordering::Relaxed);
        let slot = &rings.wrap[index as usize % W];
        slot.kind.store(0, Ordering::Relaxed);
        fence(Ordering::Release);
        slot.fill(&record);
        fence(Ordering::Release);
        slot.kind.store(kind | lap(index, W) << 7, Ordering::Relaxed);
        status.wrap_written.store(index.wrapping_add(1), Ordering::Release);
        status.wrap_active.store(0, Ordering::Release);
        Placement::Wrapping(index)
    }

    /// Adds one to `core`'s counter `index`, saturating; an index past the table is ignored.
    pub fn count(&self, core: usize, index: u16) {
        let core = core % CORES;
        if let Some(counter) = self.cores[core].counters.get(index as usize) {
            if !saturating_increment(counter) {
                saturating_increment(&self.status[core].counter_lost);
            }
        }
    }

    pub fn counter(&self, core: usize, index: u16) -> Option<u32> {
        self.cores[core % CORES].counters.get(index as usize).map(|counter| counter.load(Ordering::Relaxed))
    }

    /// Records milestone `id` and sets its bit in the core's milestone word.
    pub fn milestone(&self, core: usize, clock: u32, context: u8, id: u32, argument: u32) -> Placement {
        if id < 32 {
            set_bits(&self.status[core % CORES].milestones, 1 << id);
        }
        self.write(core, Record { clock, site: 0, kind: Kind::Milestone as u8, context, words: [id, argument] })
    }

    /// Fills `core`'s panic record (magic last) and writes a `Panic` record.
    pub fn panic(&self, core: usize, clock: u32, task: u8, pc: u32, lr: u32, location: u32) {
        let core = core % CORES;
        let record = &self.panic[core];
        record.magic.store(0, Ordering::Relaxed);
        fence(Ordering::Release);
        saturating_increment(&record.count);
        record.clock.store(clock, Ordering::Relaxed);
        record.task.store(task as u32, Ordering::Relaxed);
        record.pc.store(pc, Ordering::Relaxed);
        record.lr.store(lr, Ordering::Relaxed);
        record.location.store(location, Ordering::Relaxed);
        record.core.store(core as u32, Ordering::Relaxed);
        fence(Ordering::Release);
        record.magic.store(PANIC_MAGIC, Ordering::Relaxed);
        saturating_increment(&self.status[core].panics);
        self.write(core, Record { clock, site: 0, kind: Kind::Panic as u8, context: task, words: [pc, lr] });
    }

    /// Calls `accept` with every record of `core` a concurrent reader may trust: the keep-first ring in
    /// index order, then the wrapping ring by absolute index. A wrapping slot is accepted only when its
    /// write finished before the first read of the written count and no later write to that slot had
    /// begun by the second; `active` read between two equal counts rules out a write of index `after`.
    pub fn read(&self, core: usize, mut accept: impl FnMut(Entry)) {
        let core = core % CORES;
        let status = &self.status[core];
        let rings = &self.cores[core];
        let claimed = status.keep_claimed.load(Ordering::Acquire).min(K as u32);
        for index in 0..claimed {
            let slot = &rings.keep[index as usize];
            let kind = slot.kind.load(Ordering::Relaxed);
            if kind == 0 {
                continue;
            }
            fence(Ordering::Acquire);
            accept(Entry { ring: Ring::KeepFirst, index, record: slot.load(kind) });
        }
        let before = status.wrap_written.load(Ordering::Acquire);
        let copies: [(u8, Record); W] = core::array::from_fn(|position| {
            let slot = &rings.wrap[position];
            let kind = slot.kind.load(Ordering::Relaxed);
            (kind, slot.load(kind & 0x7f))
        });
        fence(Ordering::Acquire);
        let after = status.wrap_written.load(Ordering::Relaxed);
        let active = status.wrap_active.load(Ordering::Acquire);
        let settled = status.wrap_written.load(Ordering::Relaxed);
        let reached = after.wrapping_add(u32::from(active != 0 || settled != after));
        for index in wrapping_accepted(before, reached, W as u32) {
            let (kind, record) = copies[index as usize % W];
            if kind & 0x7f != 0 && kind >> 7 == lap(index, W) {
                accept(Entry { ring: Ring::Wrapping, index, record });
            }
        }
    }

    /// The structure's bytes as they lie in memory, little-endian, written field by field into
    /// `output` (at least `size_of::<Self>()` bytes). Returns the byte count.
    pub fn serialize(&self, output: &mut [u8]) -> usize {
        let mut at = 0;
        let mut put = |bytes: &[u8]| {
            output[at..at + bytes.len()].copy_from_slice(bytes);
            at += bytes.len();
        };
        let word = |cell: &AtomicU32| cell.load(Ordering::Relaxed).to_le_bytes();
        let h = &self.header;
        for cell in [
            &h.magic, &h.schema, &h.total_bytes, &h.base, &h.build_id, &h.record_bytes, &h.cores, &h.keep_capacity,
            &h.wrap_capacity, &h.counter_capacity, &h.clock_source, &h.clock_hz, &h.clock_modulus, &h.panic_offset,
            &h.core_offset, &h.core_stride, &h.halt_count,
        ] {
            put(&word(cell));
        }
        h.halts.iter().flatten().chain(&h.reserved).for_each(|cell| put(&word(cell)));
        for s in &self.status {
            for cell in [
                &s.keep_claimed, &s.keep_committed, &s.keep_dropped, &s.wrap_written, &s.wrap_active, &s.wrap_contended,
                &s.claim_lost, &s.counter_lost, &s.milestones, &s.panics, &s.pre_init_dropped,
            ] {
                put(&word(cell));
            }
            s.reserved.iter().for_each(|cell| put(&word(cell)));
        }
        for p in &self.panic {
            for cell in [&p.magic, &p.count, &p.clock, &p.task, &p.pc, &p.lr, &p.location, &p.core] {
                put(&word(cell));
            }
        }
        for rings in &self.cores {
            for slot in rings.keep.iter().chain(&rings.wrap) {
                put(&word(&slot.clock));
                put(&slot.site.load(Ordering::Relaxed).to_le_bytes());
                put(&[slot.kind.load(Ordering::Relaxed), slot.context.load(Ordering::Relaxed)]);
                put(&word(&slot.words[0]));
                put(&word(&slot.words[1]));
            }
            rings.counters.iter().for_each(|cell| put(&word(cell)));
            let padding = core::mem::size_of::<Rings<K, W, C>>() - (K + W) * 16 - C * 4;
            put(&[0; 32][..padding]);
        }
        at
    }
}

impl<const K: usize, const W: usize, const C: usize> Default for Trace<K, W, C> {
    fn default() -> Self { Self::new() }
}

/// The lap parity of absolute wrapping index `index`.
pub const fn lap(index: u32, capacity: usize) -> u8 { ((index / capacity as u32) & 1) as u8 }

/// Absolute wrapping indices a reader keeps: written before the count read `before`, and not reached by
/// any write that may have begun by the time the reader stopped copying (`reached` is one past the
/// last such index).
pub fn wrapping_accepted(before: u32, reached: u32, capacity: u32) -> core::ops::Range<u32> {
    let first = (reached as u64).saturating_sub(capacity as u64).min(before as u64);
    first as u32..before
}

// ---- The entry points hooks call. ----

mod target;
#[cfg(target_arch = "arm")]
pub use target::registers;
pub use target::{current_core, mode_context, XM1_TRACE};
use target::{clock, ready, trace};

/// What the bank supplies, at link time, through `xm1_trace_config`.
#[derive(Clone, Copy, Debug)]
pub struct Config<'a> {
    /// The fixed record's build id, record word 4 at `imageBase + 0x10`.
    pub build_id: u32,
    pub clock: ClockProvenance,
    /// The owned clock read; interrupt-safe and free of side effects.
    pub read_clock: fn() -> u32,
    pub halt_records: &'a [HaltRecord],
}

fn resolve(context: u8) -> u8 { if context == 0 { mode_context() } else { context } }

/// One record on the executing core; `context` 0 is replaced by the CPSR mode's interrupt code.
pub fn record(site: u16, kind: Kind, context: u8, a: u32, b: u32) {
    record_raw(site, kind as u8, context, a, b);
}

fn record_raw(site: u16, kind: u8, context: u8, a: u32, b: u32) {
    let core = current_core();
    if ready(core) {
        trace().write(core, Record { clock: clock(), site, kind, context: resolve(context), words: [a, b] });
    }
}

pub fn retained_enter(site: u16, context: u8, target: u32, return_address: u32) {
    record(site, Kind::RetainedEnter, context, target, return_address);
}

pub fn retained_return(site: u16, context: u8, target: u32, result: u32) {
    record(site, Kind::RetainedReturn, context, target, result);
}

/// `result`: 0 posted, 1 `TooLong`, 2 `NoBlock`, 3 | kernel error index << 8.
pub fn peer_post(site: u16, context: u8, sender: u8, queue: u8, operation: u16, result: u32) {
    record(site, Kind::PeerPost, context, peer_word(sender, queue, operation), result);
}

/// `effect`: 0 NoLensDrive, 1 DirectDrive, 2 DriveThroughImageBridge, 3 Unclassified.
pub fn peer_refused(site: u16, context: u8, sender: u8, queue: u8, operation: u16, effect: u32) {
    record(site, Kind::PeerRefused, context, peer_word(sender, queue, operation), effect);
}

pub fn kernel_post(site: u16, context: u8, queue: u8, operation: u16, result: u32) {
    record(site, Kind::KernelPost, context, kernel_post_word(queue, operation), result);
}

pub fn persist_refused(site: u16, context: u8, operation: u8, record_kind: u8, bank: u8, offset: u32, length: u32) {
    record(site, Kind::PersistRefused, context, persist_word(operation, record_kind, bank, length), offset);
}

pub fn halt(site: u16, context: u8, class: u32, argument: u32) { record(site, Kind::Halt, context, class, argument); }

pub fn heap_refusal(site: u16, context: u8, break_word: u32, increment: u32) {
    record(site, Kind::HeapRefusal, context, break_word, increment);
}

pub fn completion_timeout(site: u16, context: u8, operation: u32, waited: u32) {
    record(site, Kind::CompletionTimeout, context, operation, waited);
}

pub fn milestone(id: u32, argument: u32) {
    let core = current_core();
    if ready(core) {
        trace().milestone(core, clock(), mode_context(), id, argument);
    }
}

pub fn count(counter: u16) {
    let core = current_core();
    if ready(core) {
        trace().count(core, counter);
    }
}

/// Fills the executing core's panic record and writes a `Panic` record; the caller then spins.
pub fn panic_record(pc: u32, lr: u32, task: u32, location: u32) {
    let core = current_core();
    if ready(core) {
        trace().panic(core, clock(), resolve(task as u8), pc, lr, location);
    }
}

