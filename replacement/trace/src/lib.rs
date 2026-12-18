#![cfg_attr(not(test), no_std)]
#![deny(unsafe_op_in_unsafe_fn)]

//! Interface telemetry for the C1 bank (schema 1): one fixed structure, `XM1_TRACE`, with a header,
//! per-core status words, per-core panic records, per core a keep-first ring, a wrapping ring and a
//! saturating counter table, per core a dispatch census bitmap, per-core CPU exception records,
//! stack marks, and per core a refusal area that keeps each refusal site's first records whatever
//! the rings hold. Records are 16 bytes; a reader drops a slot whose kind is zero.
//! No locks and no allocation; every entry point is callable from interrupt context.
//!
//! The two cores' L1 data caches are not coherent (`replacement/embassy_platform/src/platform.rs`),
//! so on the camera every access goes through the bit-30 alias, MPU region 1 on both cores: base
//! `0x40000000`, 1 GiB, access `0x30c`, normal non-cacheable shareable. Core 0 programs it in boot
//! record 1 (`boot-40048.bin`, E-XM1-MPU-BOOT-RECORD-150; `0x19fc..0x1a0c` through the region
//! writer `0x1a84`), core 1 in boot record 2 (`boot-50048.bin` at `0x10000`, its entry `0x11800`;
//! the same setter at `0x119e4`, writer `0x11a84`). E-XM1-MPU-CORE1-REGION1-150 observes both in
//! emulated cold boots, a stock NAND boot and an SD RAM-image boot of the -c1 image: core 0
//! writes region 1 with base `0x40000000` and DRACR `0x30c` at instruction 67,689, core 1 at 69,917;
//! the size field (58, 1 GiB) is read from the bytes. On the SD route record 1 runs patched, and no
//! patch word of `recovery/SdRamImage.hs` (`0x1cb8`, `0x1d4c`, `0x1d58`, `0x1d5c`, `0x1f5c`; `0x20` in
//! the FujiMod comparison only) falls in its setter or literals `0x19e4..0x1ae7`; record 2 is
//! unpatched. Body B's region registers have never been read.
//!
//! Rings and counters are per core, so only same-core atomicity is needed: the entry points mask IRQ
//! and FIQ around each write and use plain loads and stores, no exclusives (architect brief §5.2).
//! A call whose masking may not have taken (User mode) still records and is counted in its core's
//! `unmasked_calls`. [`Trace`]'s methods require that no other writer of the same core runs during
//! the call.

use core::sync::atomic::{fence, AtomicU16, AtomicU32, AtomicU8, Ordering};

#[cfg(test)]
mod tests;

pub const MAGIC: u32 = u32::from_le_bytes(*b"XMTR");
/// Written last, after the panic record's other words.
pub const PANIC_MAGIC: u32 = u32::from_le_bytes(*b"XMPN");
/// Written last, after the exception record's other words.
pub const EXCEPTION_MAGIC: u32 = u32::from_le_bytes(*b"XMEX");
pub const SCHEMA: u32 = 1;
pub const RECORD_BYTES: u32 = 16;
pub const CORES: usize = 2;
pub const KEEP_FIRST: usize = 384;
pub const WRAPPING: usize = 256;
pub const COUNTERS: usize = 512;
pub const HALT_RECORDS: usize = 6;
/// Per-core counter map: the direct-call stubs' counters `0..DIRECT_CALL_COUNTERS` (one per
/// wrapped stock function), bank service bodies `SERVICE_BASE + entry`, owned counters from
/// `OWNED_BASE`.
pub const DIRECT_CALL_COUNTERS: u16 = 192;
pub const SERVICE_BASE: u16 = DIRECT_CALL_COUNTERS;
pub const SERVICE_ENTRIES: u16 = 192;
pub const OWNED_BASE: u16 = SERVICE_BASE + SERVICE_ENTRIES;
pub const OWNED_COUNTERS: u16 = COUNTERS as u16 - OWNED_BASE;

/// Byte offsets of the schema-1 structure.
pub const STATUS_OFFSET: u32 = 0x80;
pub const STATUS_STRIDE: u32 = 0x40;
pub const PANIC_OFFSET: u32 = 0x100;
pub const PANIC_STRIDE: u32 = 0x20;
pub const CORE_OFFSET: u32 = 0x140;
pub const CORE_STRIDE: u32 = 0x3000;
/// A core's counter table within its block: word `index` of core `c` is at
/// `CORE_OFFSET + c * CORE_STRIDE + COUNTER_OFFSET + 4 * index`.
pub const COUNTER_OFFSET: u32 = ((KEEP_FIRST + WRAPPING) * RECORD_BYTES as usize) as u32;

pub type Xm1Trace = Trace<KEEP_FIRST, WRAPPING, COUNTERS>;
/// The dispatch census: per core, one bit per stock table entry an owned dispatcher entered.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CensusSet {
    /// saclac machine `table`'s action table (`replacement/saclac`; bases at 0xf133ec + 4m).
    SaclacAction = 0,
    /// saclac machine `table`'s two-word second table (bases at 0xf12074 + 4m).
    SaclacSecond = 1,
    /// Modal UI controller `table`'s action table (`rb_modal_dispatch`; bases at 0xcfe2a8 + 4c).
    Modal = 2,
}

/// Each saclac machine's action-table word count (`SACLAC_ACTION_COUNTS`, replacement/saclac
/// src/stock.rs, from the tables' bytes).
pub const SACLAC_ACTION_COUNTS: [u16; 37] = [
    46, 26, 13, 35, 8, 12, 11, 15, 45, 24, 12, 57, 95, 25, 13, 9, 14, 49, 17, 13, 8, 7, 33, 43, 16, 8, 55, 24, 33, 13,
    13, 14, 19, 16, 27, 11, 8,
];

/// Each modal controller's action-table word count, from image 5 (`id5-00bf1a00.bin`, sha256
/// 3cd501c0…): the table runs from its base word at 0xcfe2a8 + 4c to the next dispatcher-table,
/// root or width anchor (the fence rule of `replacement/modal_runtime/ControllerManifestMain.hs`);
/// for every controller that extent equals one more than the largest action slot its cells name.
pub const MODAL_ACTION_COUNTS: [u16; 174] = [
    106, 5, 6, 5, 6, 7, 5, 5, 10, 5, 10, 12, 46, 6, 12, 10, 8, 9, 16, 40,
    8, 9, 10, 69, 21, 10, 19, 20, 9, 9, 205, 152, 15, 4, 7, 6, 5, 4, 4, 3,
    3, 9, 5, 4, 4, 4, 6, 4, 4, 29, 27, 38, 43, 15, 9, 6, 8, 404, 42, 42,
    73, 52, 31, 25, 95, 44, 41, 32, 42, 80, 33, 88, 3, 4, 501, 299, 218, 27, 69, 7,
    174, 64, 58, 26, 52, 39, 21, 50, 26, 37, 71, 24, 23, 28, 14, 17, 25, 45, 16, 6,
    63, 56, 16, 14, 55, 37, 80, 17, 5, 7, 12, 109, 43, 51, 14, 59, 17, 11, 11, 83,
    46, 61, 5, 30, 32, 29, 9, 22, 53, 7, 13, 25, 4, 24, 8, 11, 47, 64, 6, 5,
    5, 6, 21, 9, 50, 21, 9, 48, 6, 9, 4, 4, 6, 16, 14, 7, 98, 44, 27, 37,
    9, 15, 4, 73, 14, 5, 21, 10, 4, 4, 4, 22, 37, 15,
];

const fn starts<const N: usize>(counts: &[u16; N]) -> ([u16; N], u16) {
    let mut out = [0; N];
    let (mut at, mut sum) = (0, 0);
    while at < N {
        out[at] = sum;
        sum += counts[at];
        at += 1;
    }
    (out, sum)
}

const SACLAC_STARTS: ([u16; 37], u16) = starts(&SACLAC_ACTION_COUNTS);
const MODAL_STARTS: ([u16; 174], u16) = starts(&MODAL_ACTION_COUNTS);
/// First bit of each set: saclac actions 0..887, saclac seconds 887..961, modal 961..7104.
pub const CENSUS_SECOND_BASE: u16 = SACLAC_STARTS.1;
pub const CENSUS_MODAL_BASE: u16 = CENSUS_SECOND_BASE + 2 * SACLAC_ACTION_COUNTS.len() as u16;
pub const CENSUS_BITS: u16 = CENSUS_MODAL_BASE + MODAL_STARTS.1;
pub const CENSUS_WORDS: usize = (CENSUS_BITS as usize).div_ceil(32);
const _: () = assert!(CENSUS_SECOND_BASE == 887 && CENSUS_MODAL_BASE == 961 && CENSUS_BITS == 7104);

/// The census bit of entry `index` of table `table` in `set`, if the table has that entry.
pub const fn census_bit(set: CensusSet, table: u16, index: u16) -> Option<u16> {
    let t = table as usize;
    match set {
        CensusSet::SaclacAction if t < SACLAC_ACTION_COUNTS.len() && index < SACLAC_ACTION_COUNTS[t] => Some(SACLAC_STARTS.0[t] + index),
        CensusSet::SaclacSecond if t < SACLAC_ACTION_COUNTS.len() && index < 2 => Some(CENSUS_SECOND_BASE + 2 * table + index),
        CensusSet::Modal if t < MODAL_ACTION_COUNTS.len() && index < MODAL_ACTION_COUNTS[t] => Some(CENSUS_MODAL_BASE + MODAL_STARTS.0[t] + index),
        _ => None,
    }
}

/// Byte offset of core 0's census words; core 1's follow.
pub const CENSUS_OFFSET: u32 = 0x6140;
/// Byte offset of core 0's exception record; core 1's follows.
pub const EXCEPTION_OFFSET: u32 = 0x6830;
pub const EXCEPTION_STRIDE: u32 = 0x40;
/// Byte offset of the stack marks ([`mark`]), 16 bytes each.
pub const MARKS_OFFSET: u32 = 0x68b0;
pub const MARK_STRIDE: u32 = 0x10;
/// Byte offset of the refusal area's words: each core's claimed count, then each core's dropped
/// count. Its committed count is the status block's word `+0x3c`.
pub const REFUSAL_COUNTS_OFFSET: u32 = 0x68f0;
/// Byte offset of core 0's refusal-area slots; core 1's follow.
pub const REFUSAL_OFFSET: u32 = 0x6900;
/// Refusal-area slots per core, and the records it keeps per site, core and boot.
pub const REFUSAL_SLOTS: usize = 48;
pub const REFUSAL_STRIDE: u32 = (REFUSAL_SLOTS * RECORD_BYTES as usize) as u32;
pub const REFUSAL_BUDGET: u32 = 4;
pub const XM1_TRACE_BYTES: usize = 0x6f00;
const _: () = assert!(core::mem::size_of::<Xm1Trace>() == XM1_TRACE_BYTES);
const _: () = assert!(core::mem::offset_of!(Xm1Trace, exception) == EXCEPTION_OFFSET as usize);
const _: () = assert!(core::mem::size_of::<ExceptionRecord>() == EXCEPTION_STRIDE as usize);
const _: () = assert!(core::mem::offset_of!(Xm1Trace, marks) == MARKS_OFFSET as usize);
const _: () = assert!(core::mem::offset_of!(Xm1Trace, refusal_claimed) == REFUSAL_COUNTS_OFFSET as usize);
const _: () = assert!(core::mem::offset_of!(Xm1Trace, refusals) == REFUSAL_OFFSET as usize);

/// Each core's IRQ handler stack in its own ATCM: the loaders' first-level IRQ entry moves to the
/// top, `0x70002000` (loader literal `+0x370`, load at `+0x250`), and stores the interrupted SP at
/// `0x70001ffc`; the FIQ stack's top, `0x70001000`, bounds it below (boot records 1/2 at
/// `0x1950`/`0x11950`; local://c1-mode-stacks.md).
pub const HANDLER_STACK_BOTTOM: u32 = 0x7000_1000;
pub const HANDLER_STACK_TOP: u32 = 0x7000_2000;
/// The painted span ends below the saved-SP word, which every first-level entry writes.
pub const HANDLER_PAINT_END: u32 = 0x7000_1ffc;
/// The emulator's ATCM paint byte (213, `emulation`'s trajectory `paint`), so both measures agree.
pub const HANDLER_PAINT: u32 = 0xd5d5_d5d5;
/// Words painted per masked span.
pub const PAINT_CHUNK_WORDS: u32 = 256;

/// Stack marks: the deepest use seen of a painted stack, in bytes below its top.
pub mod mark {
    /// Core 0's and core 1's IRQ handler stacks (`HANDLER_STACK_BOTTOM..HANDLER_STACK_TOP`).
    pub const HANDLER_CORE0: usize = 0;
    pub const HANDLER_CORE1: usize = 1;
    /// Task 43's stack and the menu engine's, as the bank's `Config` describes them.
    pub const TASK43: usize = 2;
    pub const MENU_ENGINE: usize = 3;
    pub const COUNT: usize = 4;
}

/// Bytes used of a stack painted with `paint` over `[bottom, end)` whose top is `top`: `top` minus
/// the lowest word that no longer holds the paint, or minus `end` when every word does.
pub fn painted_use(bottom: u32, end: u32, top: u32, paint: u32, read: impl Fn(u32) -> u32) -> u32 {
    let mut at = bottom;
    while at < end && read(at) == paint {
        at += 4;
    }
    top - at
}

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
    /// A NAND command issuer refused a request the request layer did not stop: (command, detail).
    StorageUntrusted = 12,
    /// A CPU exception reached stock's dispatcher: (pc, type << 24 | fault status bits 0..23).
    Exception = 13,
    /// Words are the device address and the observed value.
    MmioRead = 14,
    /// Words are the device address and the issued value.
    MmioWrite = 15,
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
            12 => Kind::StorageUntrusted,
            13 => Kind::Exception,
            14 => Kind::MmioRead,
            15 => Kind::MmioWrite,
            _ => return None,
        })
    }
}

/// Kinds whose records also go to the refusal area ([`Trace::keep_refusals`]); every record of a
/// [`Budgeted`] site does too, whatever its kind.
pub const fn refusal_class(kind: u8) -> bool {
    matches!(
        Kind::from_byte(kind & 0x7f),
        Some(Kind::PeerRefused | Kind::PersistRefused | Kind::Halt | Kind::HeapRefusal | Kind::CompletionTimeout | Kind::StorageUntrusted | Kind::Exception)
    )
}

/// The refusal area's budget key: the site, with exception records (all site 0) apart.
fn refusal_key(site: u16, kind: u8) -> (u16, bool) { (site, kind & 0x7f == Kind::Exception as u8) }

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
    /// Written into both cores' keep-first rings by the initialisation, word 1 the core, so a ring
    /// holding only this record means no hook ran there.
    pub const TRACE_INIT: u32 = 0;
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

/// The `type` stock's exception dispatcher `kernel_exception_dispatch` (loader A `0x40cac`, loader
/// B `0xd0cac`; x70view c44204c8c1 kernel0/src/irq/exception_dispatch.c:39-58, exact) is entered
/// with: `mov r0, #n` in each loader's vector bodies (loader-40000 bytes `0x40110`, `0x401ec`,
/// `0x4013c`, `0x4015c`, `0x40178`) and in image 4's abort handlers (`0x61c784` 3, `0x61c838` 4).
pub mod exception {
    /// Undefined instruction that is not a lazy VFP switch: vector `+0x100` through
    /// `vfp_switch_owner` `0x42420`, which returns without the dispatcher for a VFP switch.
    pub const UNDEFINED: u32 = 1;
    /// `svc` with a nonzero comment (vector `+0x1b4`), stock's fatal report, e.g. `svc #0x1010`
    /// from `__aeabi_uidiv`'s division by zero (`0x4d978`).
    pub const SVC_REPORT: u32 = 2;
    /// Prefetch abort: vector `+0x128`, or image 4's `0x61c73c` for any fault that is not a
    /// permission fault in a loaded overlay segment (those it pages in and retries).
    pub const PREFETCH_ABORT: u32 = 3;
    /// Data abort: vector `+0x148`, or image 4's `0x61c7f0`, with the same overlay exclusion.
    pub const DATA_ABORT: u32 = 4;
    /// The reserved vector `0x14` (`+0x168`).
    pub const RESERVED: u32 = 5;
}

/// One CPU exception as the hook on stock's dispatcher saw it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Exception {
    /// The dispatcher's `type` ([`exception`]).
    pub kind: u32,
    /// The frame's return address as the dispatcher passed it: the faulting instruction for an
    /// undefined instruction and an ARM-state abort, the instruction after the `svc` for type 2.
    pub pc: u32,
    /// LR and SP of the interrupted mode (System for User); the exception mode's own when the
    /// interrupted mode is the same mode (`spsr & 0x1f == cpsr & 0x1f`), 0 for an invalid mode.
    pub lr: u32,
    pub sp: u32,
    /// The interrupted status word.
    pub spsr: u32,
    /// DFSR and DFAR for a data abort, IFSR and IFAR for a prefetch abort, else 0.
    pub fsr: u32,
    pub far: u32,
    /// The undefined instruction at `pc`, or the `svc` before it; 0 otherwise. A Thumb 32-bit
    /// instruction is first halfword << 16 | second.
    pub instruction: u32,
    /// CPSR in the hook: the exception mode.
    pub cpsr: u32,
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

/// The direct-call stub counter of the `n`th wrapped stock function.
pub const fn direct_call_counter(n: u16) -> Option<u16> {
    if n < DIRECT_CALL_COUNTERS { Some(n) } else { None }
}

/// The counter of bank service body `entry`.
pub const fn service_counter(entry: u16) -> Option<u16> {
    if entry < SERVICE_ENTRIES { Some(SERVICE_BASE + entry) } else { None }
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

/// What the initialisation writes into the header.
#[derive(Clone, Copy, Debug)]
pub struct Setup<'a> {
    /// The plain-view address of the structure.
    pub base: u32,
    pub build_id: u32,
    pub clock: ClockProvenance,
    /// The clock at initialisation, stamped on the initialisation records.
    pub now: u32,
    /// At most [`HALT_RECORDS`]; the rest are not referenced.
    pub halt_records: &'a [HaltRecord],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Placement {
    KeepFirst(u32),
    Wrapping(u32),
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

    /// The slot's 16 bytes as they lie in memory, little-endian.
    fn bytes(&self) -> [u8; 16] {
        let mut out = [0; 16];
        out[0..4].copy_from_slice(&self.clock.load(Ordering::Relaxed).to_le_bytes());
        out[4..6].copy_from_slice(&self.site.load(Ordering::Relaxed).to_le_bytes());
        out[6] = self.kind.load(Ordering::Relaxed);
        out[7] = self.context.load(Ordering::Relaxed);
        out[8..12].copy_from_slice(&self.words[0].load(Ordering::Relaxed).to_le_bytes());
        out[12..16].copy_from_slice(&self.words[1].load(Ordering::Relaxed).to_le_bytes());
        out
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
    /// The clock at initialisation: with the initialisation records, what ties captures to one boot.
    init_clock: AtomicU32,
    /// Byte offset of the dispatch census and its bit count per core.
    census_offset: AtomicU32,
    census_bits: AtomicU32,
}

#[repr(C)]
struct Status {
    /// Raised before a keep-first slot is written; `keep_committed` follows once its kind is stored.
    keep_claimed: AtomicU32,
    keep_committed: AtomicU32,
    /// Records diverted from a full keep-first ring.
    keep_dropped: AtomicU32,
    /// Absolute count of wrapping-ring records written.
    wrap_written: AtomicU32,
    /// 1 while a wrapping slot is being written.
    wrap_active: AtomicU32,
    milestones: AtomicU32,
    panics: AtomicU32,
    /// Events core 1 dropped before the header existed; core 0's cache clean can overwrite it.
    pre_init_dropped: AtomicU32,
    /// Entry-point calls whose interrupt masking may not have taken (User mode); their writes can
    /// race this core's interrupt handlers.
    unmasked_calls: AtomicU32,
    /// Normal-operation calls dropped for out-of-range arguments: census entries no table has
    /// (`census_bit` refused them), counter indices past the table, unsupported record kinds.
    rejected: AtomicU32,
    /// NAND issuer-level refusals on this core (`storage_untrusted`); nonzero ends the session. The
    /// first one's site, command word, detail word and clock follow.
    storage_untrusted: AtomicU32,
    storage_site: AtomicU32,
    storage_command: AtomicU32,
    storage_detail: AtomicU32,
    storage_clock: AtomicU32,
    /// Refusal-area slots committed on this core ([`Trace::keep_refusals`]).
    refusal_committed: AtomicU32,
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

impl ExceptionRecord {
    const fn new() -> Self {
        const ZERO: AtomicU32 = AtomicU32::new(0);
        Self {
            magic: ZERO,
            count: ZERO,
            clock: ZERO,
            kind: ZERO,
            pc: ZERO,
            lr: ZERO,
            sp: ZERO,
            spsr: ZERO,
            fsr: ZERO,
            far: ZERO,
            instruction: ZERO,
            cpsr: ZERO,
            hook: ZERO,
            active: ZERO,
            skipped: ZERO,
            installed: ZERO,
        }
    }

    fn words(&self) -> [&AtomicU32; 16] {
        [
            &self.magic, &self.count, &self.clock, &self.kind, &self.pc, &self.lr, &self.sp, &self.spsr, &self.fsr, &self.far,
            &self.instruction, &self.cpsr, &self.hook, &self.active, &self.skipped, &self.installed,
        ]
    }
}

/// One stack's mark: the deepest use seen, in bytes below its top, the scans that measured it, the
/// last scan's clock and the stack's state (`Trace::raise_mark`).
#[repr(C)]
struct StackMark {
    used: AtomicU32,
    scans: AtomicU32,
    clock: AtomicU32,
    state: AtomicU32,
}

/// A core's first CPU exception (magic last), the count of every one, and the exception hook's state.
#[repr(C)]
struct ExceptionRecord {
    magic: AtomicU32,
    /// Every hook call on this core, saturating.
    count: AtomicU32,
    clock: AtomicU32,
    kind: AtomicU32,
    pc: AtomicU32,
    lr: AtomicU32,
    sp: AtomicU32,
    spsr: AtomicU32,
    fsr: AtomicU32,
    far: AtomicU32,
    instruction: AtomicU32,
    cpsr: AtomicU32,
    /// The stock hook the installation found in this core's loader word and the hook chains to.
    hook: AtomicU32,
    /// 1 while this core's hook records; a call that finds it set records nothing.
    active: AtomicU32,
    /// Calls that found `active` set (an exception inside the hook).
    skipped: AtomicU32,
    /// 1 once the hook is installed for this core.
    installed: AtomicU32,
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
    census: [[AtomicU32; CENSUS_WORDS]; CORES],
    exception: [ExceptionRecord; CORES],
    marks: [StackMark; mark::COUNT],
    /// Per core, refusal-area slots claimed (raised before a slot is written).
    refusal_claimed: [AtomicU32; CORES],
    /// Per core, refusal-class records within their site's budget that found the area full.
    refusal_dropped: [AtomicU32; CORES],
    refusals: [[Slot; REFUSAL_SLOTS]; CORES],
}

/// A saturating increment by plain load and store; the caller is the cell's only writer.
fn saturating_increment(cell: &AtomicU32) {
    let value = cell.load(Ordering::Relaxed);
    if value != u32::MAX {
        cell.store(value + 1, Ordering::Relaxed);
    }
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
            milestones: AtomicU32::new(0),
            panics: AtomicU32::new(0),
            pre_init_dropped: AtomicU32::new(0),
            unmasked_calls: AtomicU32::new(0),
            rejected: AtomicU32::new(0),
            storage_untrusted: AtomicU32::new(0),
            storage_site: AtomicU32::new(0),
            storage_command: AtomicU32::new(0),
            storage_detail: AtomicU32::new(0),
            storage_clock: AtomicU32::new(0),
            refusal_committed: AtomicU32::new(0),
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
                init_clock: AtomicU32::new(0),
                census_offset: AtomicU32::new(0),
                census_bits: AtomicU32::new(0),
            },
            status: [STATUS, STATUS],
            panic: [PANIC, PANIC],
            cores: [const { Rings { keep: [const { Slot::new() }; K], wrap: [const { Slot::new() }; W], counters: zeros() } }; CORES],
            census: [const { zeros() }; CORES],
            exception: [const { ExceptionRecord::new() }; CORES],
            marks: [const { StackMark { used: AtomicU32::new(0), scans: AtomicU32::new(0), clock: AtomicU32::new(0), state: AtomicU32::new(0) } }; mark::COUNT],
            refusal_claimed: zeros(),
            refusal_dropped: zeros(),
            refusals: [const { [const { Slot::new() }; REFUSAL_SLOTS] }; CORES],
        }
    }

    /// Writes the header and one `TRACE_INIT` milestone into each core's ring, then the magic. No
    /// writer of either core may run during the call; records already written are kept.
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
        header.init_clock.store(setup.now, Ordering::Relaxed);
        header.census_offset.store(core::mem::offset_of!(Self, census) as u32, Ordering::Relaxed);
        header.census_bits.store(CENSUS_BITS as u32, Ordering::Relaxed);
        for (cell, halt) in header.halts.iter().zip(halts) {
            cell[0].store(halt.address, Ordering::Relaxed);
            cell[1].store(halt.bytes, Ordering::Relaxed);
        }
        for core in 0..CORES {
            self.milestone(core, setup.now, context::UNKNOWN, milestone::TRACE_INIT, core as u32);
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
        let claimed = status.keep_claimed.load(Ordering::Relaxed);
        if (claimed as usize) < K {
            status.keep_claimed.store(claimed + 1, Ordering::Relaxed);
            fence(Ordering::Release);
            let slot = &rings.keep[claimed as usize];
            slot.fill(&record);
            fence(Ordering::Release);
            slot.kind.store(kind, Ordering::Relaxed);
            status.keep_committed.store(claimed + 1, Ordering::Release);
            return Placement::KeepFirst(claimed);
        }
        saturating_increment(&status.keep_dropped);
        status.wrap_active.store(1, Ordering::Relaxed);
        fence(Ordering::Release);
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

    /// Adds one to `core`'s counter `index`, saturating; an index past the table is dropped and
    /// counted in `rejected`.
    pub fn count(&self, core: usize, index: u16) {
        let core = core % CORES;
        match self.cores[core].counters.get(index as usize) {
            Some(counter) => saturating_increment(counter),
            None => saturating_increment(&self.status[core].rejected),
        }
    }

    pub fn counter(&self, core: usize, index: u16) -> Option<u32> {
        self.cores[core % CORES].counters.get(index as usize).map(|counter| counter.load(Ordering::Relaxed))
    }

    /// Counts an entry-point call on `core` whose interrupt masking may not have taken.
    pub fn note_unmasked(&self, core: usize) { saturating_increment(&self.status[core % CORES].unmasked_calls); }

    pub fn unmasked_calls(&self, core: usize) -> u32 { self.status[core % CORES].unmasked_calls.load(Ordering::Relaxed) }

    /// Sets `core`'s census bit for entry `index` of `table` in `set`; an entry the table does not
    /// have is dropped and counted in `rejected`.
    pub fn dispatched(&self, core: usize, set: CensusSet, table: u16, index: u16) {
        let core = core % CORES;
        match census_bit(set, table, index).and_then(|bit| self.census[core].get(bit as usize / 32).map(|cell| (bit, cell))) {
            Some((bit, cell)) => cell.store(cell.load(Ordering::Relaxed) | 1 << (bit % 32), Ordering::Relaxed),
            None => saturating_increment(&self.status[core].rejected),
        }
    }

    pub fn censused(&self, core: usize, bit: u16) -> bool {
        self.census[core % CORES].get(bit as usize / 32).is_some_and(|cell| bit < CENSUS_BITS && cell.load(Ordering::Relaxed) & 1 << (bit % 32) != 0)
    }

    /// `core`'s normal-operation calls dropped for out-of-range arguments.
    pub fn rejected(&self, core: usize) -> u32 { self.status[core % CORES].rejected.load(Ordering::Relaxed) }

    /// Records a NAND issuer-level refusal on `core`: the first one's site, words and clock go to the
    /// status block (count last); each goes to the refusal area within its site's budget, the first
    /// `SITE_BUDGET` of the boot to the ring as `StorageUntrusted` records; the status count keeps
    /// counting.
    pub fn storage_untrusted(&self, core: usize, clock: u32, site: u16, context: u8, command: u32, detail: u32) -> Option<Placement> {
        let status = &self.status[core % CORES];
        if status.storage_untrusted.load(Ordering::Relaxed) == 0 {
            status.storage_site.store(site as u32, Ordering::Relaxed);
            status.storage_command.store(command, Ordering::Relaxed);
            status.storage_detail.store(detail, Ordering::Relaxed);
            status.storage_clock.store(clock, Ordering::Relaxed);
            fence(Ordering::Release);
        }
        saturating_increment(&status.storage_untrusted);
        let record = Record { clock, site, kind: Kind::StorageUntrusted as u8, context, words: [command, detail] };
        self.keep_refusals(core, core::slice::from_ref(&record));
        (status.storage_untrusted.load(Ordering::Relaxed) <= SITE_BUDGET).then(|| self.write(core, record))
    }

    pub fn storage_untrusted_count(&self, core: usize) -> u32 { self.status[core % CORES].storage_untrusted.load(Ordering::Relaxed) }

    /// Counts `budget`'s site on `core` once; within its first `REFUSAL_BUDGET` calls offers
    /// `records` to the refusal area, and within its first `SITE_BUDGET` writes them to the rings.
    /// Returns the last ring placement.
    pub fn budgeted(&self, core: usize, budget: Budgeted, records: &[Record]) -> Option<Placement> {
        self.count(core, budget.counter);
        let calls = self.counter(core, budget.counter).unwrap_or(u32::MAX);
        // Each earlier call kept at least one record unless the area was full, which it stays: past
        // `REFUSAL_BUDGET` calls the site's area budget is spent.
        if calls <= REFUSAL_BUDGET {
            self.keep_refusals(core, records);
        }
        if calls > SITE_BUDGET {
            return None;
        }
        records.iter().fold(None, |_, record| Some(self.write(core, *record)))
    }

    /// Writes one record to `core`'s rings and, when its kind is refusal class, to its refusal area;
    /// an unsupported kind is dropped and counted in `rejected`.
    pub fn record(&self, core: usize, record: Record) -> Option<Placement> {
        if Kind::from_byte(record.kind & 0x7f).is_none() {
            saturating_increment(&self.status[core % CORES].rejected);
            return None;
        }
        if refusal_class(record.kind) {
            self.keep_refusals(core, core::slice::from_ref(&record));
        }
        Some(self.write(core, record))
    }

    /// Keeps `records` in `core`'s refusal area, keep-first: each while its site (exception records
    /// apart) holds fewer than `REFUSAL_BUDGET` records there and a slot is free. A record within its
    /// site's budget that finds the area full is counted in the core's dropped count. Returns the
    /// records kept.
    pub fn keep_refusals(&self, core: usize, records: &[Record]) -> usize {
        let core = core % CORES;
        let area = &self.refusals[core];
        let claimed_cell = &self.refusal_claimed[core];
        let mut kept = 0;
        for record in records {
            let claimed = claimed_cell.load(Ordering::Relaxed).min(REFUSAL_SLOTS as u32);
            let key = refusal_key(record.site, record.kind);
            // A plain loop: on the exception path, iterator adapters would add frames.
            let mut held = 0;
            let mut index = 0;
            while index < claimed as usize {
                let slot = &area[index];
                let kind = slot.kind.load(Ordering::Relaxed);
                if kind != 0 && refusal_key(slot.site.load(Ordering::Relaxed), kind) == key {
                    held += 1;
                }
                index += 1;
            }
            if held >= REFUSAL_BUDGET as usize {
                continue;
            }
            if claimed as usize == REFUSAL_SLOTS {
                saturating_increment(&self.refusal_dropped[core]);
                continue;
            }
            claimed_cell.store(claimed + 1, Ordering::Relaxed);
            fence(Ordering::Release);
            let slot = &area[claimed as usize];
            slot.fill(record);
            fence(Ordering::Release);
            slot.kind.store(record.kind & 0x7f, Ordering::Relaxed);
            self.status[core].refusal_committed.store(claimed + 1, Ordering::Release);
            kept += 1;
        }
        kept
    }

    /// Calls `accept` with each of `core`'s refusal-area records below its committed count, in
    /// write order, with its slot index.
    pub fn read_refusals(&self, core: usize, mut accept: impl FnMut(u32, Record)) {
        let core = core % CORES;
        let committed = self.status[core].refusal_committed.load(Ordering::Acquire).min(REFUSAL_SLOTS as u32);
        for (index, slot) in self.refusals[core][..committed as usize].iter().enumerate() {
            let kind = slot.kind.load(Ordering::Relaxed);
            if kind != 0 {
                accept(index as u32, slot.load(kind));
            }
        }
    }

    /// `core`'s refusal area as (committed slots, dropped records).
    pub fn refusal_counts(&self, core: usize) -> (u32, u32) {
        let core = core % CORES;
        (self.status[core].refusal_committed.load(Ordering::Relaxed), self.refusal_dropped[core].load(Ordering::Relaxed))
    }

    /// Records milestone `id` and sets its bit in the core's milestone word.
    pub fn milestone(&self, core: usize, clock: u32, context: u8, id: u32, argument: u32) -> Placement {
        if id < 32 {
            let cell = &self.status[core % CORES].milestones;
            cell.store(cell.load(Ordering::Relaxed) | 1 << id, Ordering::Relaxed);
        }
        self.write(core, Record { clock, site: 0, kind: Kind::Milestone as u8, context, words: [id, argument] })
    }

    /// Counts a panic on `core` (record count and status `panics`, every panic). The first fills the
    /// record (magic last), which later panics leave as it is: it is the cause. Later panics, the
    /// next `SITE_BUDGET` of the boot, go to the ring as `Panic` records (pc, lr; context the task)
    /// once the header exists; the first writes no ring record, so its path stays flat.
    pub fn panic(&self, core: usize, clock: u32, task: u8, pc: u32, lr: u32, location: u32) -> Option<Placement> {
        let core = core % CORES;
        let record = &self.panic[core];
        let first = record.magic.load(Ordering::Relaxed) != PANIC_MAGIC;
        if first {
            record.clock.store(clock, Ordering::Relaxed);
            record.task.store(task as u32, Ordering::Relaxed);
            record.pc.store(pc, Ordering::Relaxed);
            record.lr.store(lr, Ordering::Relaxed);
            record.location.store(location, Ordering::Relaxed);
            record.core.store(core as u32, Ordering::Relaxed);
            fence(Ordering::Release);
            record.magic.store(PANIC_MAGIC, Ordering::Relaxed);
        }
        saturating_increment(&record.count);
        saturating_increment(&self.status[core].panics);
        if first || record.count.load(Ordering::Relaxed) > SITE_BUDGET + 1 || self.header.magic.load(Ordering::Acquire) != MAGIC {
            return None;
        }
        Some(self.write(core, Record { clock, site: 0, kind: Kind::Panic as u8, context: task, words: [pc, lr] }))
    }

    /// `core`'s panic count (every panic) and, once one was recorded, the first: (clock, task, pc,
    /// lr, location).
    pub fn panic_record(&self, core: usize) -> (u32, Option<(u32, u32, u32, u32, u32)>) {
        let record = &self.panic[core % CORES];
        let count = record.count.load(Ordering::Relaxed);
        if record.magic.load(Ordering::Acquire) != PANIC_MAGIC {
            return (count, None);
        }
        let word = |cell: &AtomicU32| cell.load(Ordering::Relaxed);
        (count, Some((word(&record.clock), word(&record.task), word(&record.pc), word(&record.lr), word(&record.location))))
    }

    /// Raises mark `id` ([`mark`]) to `used` bytes when deeper, counts the scan, stamps its clock and
    /// stores `state` (a handler stack's painted bytes, a painted stack's base). Only one core writes
    /// each mark: a handler mark its own core, the others core 0.
    pub fn raise_mark(&self, id: usize, used: u32, clock: u32, state: u32) {
        let Some(mark) = self.marks.get(id) else { return };
        if used > mark.used.load(Ordering::Relaxed) {
            mark.used.store(used, Ordering::Relaxed);
        }
        mark.clock.store(clock, Ordering::Relaxed);
        mark.state.store(state, Ordering::Relaxed);
        saturating_increment(&mark.scans);
    }

    /// Mark `id` as (used bytes, scans, clock, state).
    pub fn mark(&self, id: usize) -> (u32, u32, u32, u32) {
        let m = &self.marks[id % mark::COUNT];
        [&m.used, &m.scans, &m.clock, &m.state].map(|cell| cell.load(Ordering::Relaxed)).into()
    }

    /// The bytes painted on `core`'s handler stack; 0 until painted.
    pub fn handler_painted(&self, core: usize) -> u32 { self.marks[core % CORES].state.load(Ordering::Relaxed) }

    pub fn set_handler_painted(&self, core: usize, bytes: u32) { self.marks[core % CORES].state.store(bytes, Ordering::Relaxed); }

    /// Records that `core`'s loader word now names the exception hook, which chains to `previous`.
    pub fn set_exception_hook(&self, core: usize, previous: u32) {
        let record = &self.exception[core % CORES];
        record.hook.store(previous, Ordering::Relaxed);
        record.installed.store(1, Ordering::Release);
    }

    /// The stock hook `core`'s exception hook chains to; 0 when there is none.
    pub fn exception_hook(&self, core: usize) -> u32 { self.exception[core % CORES].hook.load(Ordering::Acquire) }

    pub fn exception_installed(&self, core: usize) -> bool { self.exception[core % CORES].installed.load(Ordering::Acquire) != 0 }

    /// Starts recording an exception on `core`; false when a recording is in progress there (an
    /// exception inside the hook), which is counted and skipped.
    pub fn enter_exception(&self, core: usize) -> bool {
        let record = &self.exception[core % CORES];
        if record.active.load(Ordering::Relaxed) != 0 {
            saturating_increment(&record.count);
            saturating_increment(&record.skipped);
            return false;
        }
        record.active.store(1, Ordering::Relaxed);
        true
    }

    pub fn leave_exception(&self, core: usize) { self.exception[core % CORES].active.store(0, Ordering::Release); }

    /// Counts an exception on `core`. The first fills the record (magic last), later ones only
    /// count; once the header exists, each also goes to the refusal area within its budget, and the
    /// first `SITE_BUDGET` of the boot to the ring as `Exception` records.
    pub fn exception(&self, core: usize, clock: u32, context: u8, exception: &Exception) -> Option<Placement> {
        let core = core % CORES;
        let record = &self.exception[core];
        if record.magic.load(Ordering::Relaxed) != EXCEPTION_MAGIC {
            record.clock.store(clock, Ordering::Relaxed);
            record.kind.store(exception.kind, Ordering::Relaxed);
            record.pc.store(exception.pc, Ordering::Relaxed);
            record.lr.store(exception.lr, Ordering::Relaxed);
            record.sp.store(exception.sp, Ordering::Relaxed);
            record.spsr.store(exception.spsr, Ordering::Relaxed);
            record.fsr.store(exception.fsr, Ordering::Relaxed);
            record.far.store(exception.far, Ordering::Relaxed);
            record.instruction.store(exception.instruction, Ordering::Relaxed);
            record.cpsr.store(exception.cpsr, Ordering::Relaxed);
            fence(Ordering::Release);
            record.magic.store(EXCEPTION_MAGIC, Ordering::Relaxed);
        }
        saturating_increment(&record.count);
        if self.header.magic.load(Ordering::Acquire) != MAGIC {
            return None;
        }
        let words = [exception.pc, exception.kind << 24 | exception.fsr & 0x00ff_ffff];
        let entry = Record { clock, site: 0, kind: Kind::Exception as u8, context, words };
        self.keep_refusals(core, core::slice::from_ref(&entry));
        (record.count.load(Ordering::Relaxed) <= SITE_BUDGET).then(|| self.write(core, entry))
    }

    /// `core`'s exception count and, once one was recorded, the first one with its clock.
    pub fn exception_record(&self, core: usize) -> (u32, Option<(u32, Exception)>) {
        let record = &self.exception[core % CORES];
        let count = record.count.load(Ordering::Relaxed);
        if record.magic.load(Ordering::Acquire) != EXCEPTION_MAGIC {
            return (count, None);
        }
        let word = |cell: &AtomicU32| cell.load(Ordering::Relaxed);
        let exception = Exception {
            kind: word(&record.kind),
            pc: word(&record.pc),
            lr: word(&record.lr),
            sp: word(&record.sp),
            spsr: word(&record.spsr),
            fsr: word(&record.fsr),
            far: word(&record.far),
            instruction: word(&record.instruction),
            cpsr: word(&record.cpsr),
        };
        (count, Some((word(&record.clock), exception)))
    }

    /// Calls `accept` with every record of `core` a reader on another core may trust: keep-first
    /// slots below the committed count read first, in index order, then the wrapping ring by absolute
    /// index. A wrapping slot is accepted only when its write finished before the first read of the
    /// written count and no later write to that slot had begun by the second; `active` read between two
    /// equal counts rules out a write of index `after`.
    pub fn read(&self, core: usize, mut accept: impl FnMut(Entry)) {
        let core = core % CORES;
        let status = &self.status[core];
        let rings = &self.cores[core];
        let committed = status.keep_committed.load(Ordering::Acquire).min(K as u32);
        for index in 0..committed {
            let slot = &rings.keep[index as usize];
            let kind = slot.kind.load(Ordering::Relaxed);
            if kind != 0 {
                accept(Entry { ring: Ring::KeepFirst, index, record: slot.load(kind) });
            }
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
        h.halts.iter().flatten().chain([&h.init_clock, &h.census_offset, &h.census_bits]).for_each(|cell| put(&word(cell)));
        for s in &self.status {
            for cell in [
                &s.keep_claimed, &s.keep_committed, &s.keep_dropped, &s.wrap_written, &s.wrap_active, &s.milestones,
                &s.panics, &s.pre_init_dropped, &s.unmasked_calls, &s.rejected, &s.storage_untrusted,
                &s.storage_site, &s.storage_command, &s.storage_detail, &s.storage_clock, &s.refusal_committed,
            ] {
                put(&word(cell));
            }
        }
        for p in &self.panic {
            for cell in [&p.magic, &p.count, &p.clock, &p.task, &p.pc, &p.lr, &p.location, &p.core] {
                put(&word(cell));
            }
        }
        for rings in &self.cores {
            rings.keep.iter().chain(&rings.wrap).for_each(|slot| put(&slot.bytes()));
            rings.counters.iter().for_each(|cell| put(&word(cell)));
            let padding = core::mem::size_of::<Rings<K, W, C>>() - (K + W) * 16 - C * 4;
            put(&[0; 32][..padding]);
        }
        self.census.iter().flatten().for_each(|cell| put(&word(cell)));
        self.exception.iter().flat_map(ExceptionRecord::words).for_each(|cell| put(&word(cell)));
        self.marks.iter().flat_map(|m| [&m.used, &m.scans, &m.clock, &m.state]).for_each(|cell| put(&word(cell)));
        self.refusal_claimed.iter().chain(&self.refusal_dropped).for_each(|cell| put(&word(cell)));
        self.refusals.iter().flatten().for_each(|slot| put(&slot.bytes()));
        let padding = core::mem::size_of::<Self>() - core::mem::offset_of!(Self, refusals) - core::mem::size_of_val(&self.refusals);
        put(&[0; 32][..padding]);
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

// ---- The entry points hooks call. On the host they are not masked: callers serialize per core. ----

mod target;
#[cfg(target_arch = "arm")]
pub use target::{install_exception_hooks, prepare, refresh_stack_marks, registers};
pub use target::{current_core, mode_context, XM1_TRACE};
use target::{clock, masked, ready, trace};

/// What the bank supplies, at link time, through `xm1_trace_config`; the clock itself is the bank's
/// `xm1_trace_read_clock`.
#[derive(Clone, Copy, Debug)]
pub struct Config<'a> {
    /// The fixed record's build id, record word 4 at `imageBase + 0x10`.
    pub build_id: u32,
    pub clock: ClockProvenance,
    pub halt_records: &'a [HaltRecord],
    /// Task 43's stack and the menu engine's, scanned on core 0 for their marks.
    pub task43_stack: PaintedStack,
    pub menu_engine_stack: PaintedStack,
}

/// A stack its owner paints when it creates it: `bytes` from its lowest address, each word `paint`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PaintedStack {
    /// The lowest address, or with `indirect` the address of a word holding it (0 until allocated).
    pub base: u32,
    pub indirect: bool,
    pub bytes: u32,
    pub paint: u32,
}

impl PaintedStack {
    pub const NONE: Self = Self { base: 0, indirect: false, bytes: 0, paint: 0 };
}

fn resolve(context: u8) -> u8 { if context == 0 { mode_context() } else { context } }

/// One record on the executing core; `context` 0 is replaced by the CPSR mode's interrupt code.
#[cfg_attr(target_arch = "arm", inline(never))]
pub fn record(site: u16, kind: Kind, context: u8, a: u32, b: u32) {
    record_raw(site, kind as u8, context, a, b);
}

/// Records per site and boot that reach the rings through a `Budgeted` site; every call is counted.
pub const SITE_BUDGET: u32 = 8;
/// Owned counters 32..63 belong to budgeted sites (`Budgeted::new`); 0..31 stay for other owned uses.
pub const BUDGET_OWNED_FIRST: u16 = 32;
pub const BUDGET_OWNED_END: u16 = 64;

/// A record site that can fire in a loop (persistence refusals, guards): its first `SITE_BUDGET`
/// calls per core and boot go to the rings with full detail, the records of its first
/// `REFUSAL_BUDGET` calls to the refusal area (at most `REFUSAL_BUDGET` records), and every call
/// raises the site's counter, owned counter `owned` (`BUDGET_OWNED_FIRST..BUDGET_OWNED_END`), which
/// the decoder reports with the site (name it in the site table's `counters` with `"budget_site"`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Budgeted {
    pub site: u16,
    counter: u16,
}

impl Budgeted {
    /// Refuses at compile time, in a `const`, an owned counter outside the budget range.
    pub const fn new(site: u16, owned: u16) -> Self {
        assert!(owned >= BUDGET_OWNED_FIRST && owned < BUDGET_OWNED_END, "budgeted sites use owned counters 32..63");
        Self { site, counter: OWNED_BASE + owned }
    }

    /// The site's counter index in the counter table.
    pub const fn counter(self) -> u16 { self.counter }

    #[cfg_attr(target_arch = "arm", inline(never))]
    pub fn record(self, kind: Kind, context: u8, a: u32, b: u32) {
        let context = resolve(context);
        on_core(|core| {
            trace().budgeted(core, self, &[Record { clock: clock(), site: self.site, kind: kind as u8, context, words: [a, b] }]);
        });
    }

    #[cfg_attr(target_arch = "arm", inline(never))]
    pub fn persist_refused(self, context: u8, operation: u8, record_kind: u8, bank: u8, offset: u32, length: u32) {
        self.record(Kind::PersistRefused, context, persist_word(operation, record_kind, bank, length), offset);
    }

    /// One refusal as two records under one budget slot: `RetainedEnter(target, return_address)`
    /// then `PersistRefused`; the site is counted once.
    #[allow(clippy::too_many_arguments)]
    #[cfg_attr(target_arch = "arm", inline(never))]
    pub fn persist_refused_from(
        self, context: u8, return_address: u32, target: u32, operation: u8, record_kind: u8, bank: u8, offset: u32, length: u32,
    ) {
        let context = resolve(context);
        on_core(|core| {
            let now = clock();
            let entry = Record { clock: now, site: self.site, kind: Kind::RetainedEnter as u8, context, words: [target, return_address] };
            let refusal = Record {
                clock: now,
                site: self.site,
                kind: Kind::PersistRefused as u8,
                context,
                words: [persist_word(operation, record_kind, bank, length), offset],
            };
            trace().budgeted(core, self, &[entry, refusal]);
        });
    }

    #[cfg_attr(target_arch = "arm", inline(never))]
    pub fn halt(self, context: u8, class: u32, argument: u32) { self.record(Kind::Halt, context, class, argument); }
}

fn record_raw(site: u16, kind: u8, context: u8, a: u32, b: u32) {
    let context = resolve(context);
    on_core(|core| {
        trace().record(core, Record { clock: clock(), site, kind, context, words: [a, b] });
    });
}

/// Runs `f` for the executing core with interrupts masked once the trace is ready, counting a call
/// whose masking may not have taken.
fn on_core(f: impl FnOnce(usize)) {
    masked(|unmasked| {
        let core = current_core();
        if ready(core) {
            if unmasked {
                trace().note_unmasked(core);
            }
            f(core);
        }
    });
}

/// Publishes the trace header on core 0 before its first instrumented operation.
#[cfg(target_arch = "arm")]
#[inline(never)]
pub fn initialize_recorder() {
    on_core(|_| {});
}

#[cfg_attr(target_arch = "arm", inline(never))]
pub fn retained_enter(site: u16, context: u8, target: u32, return_address: u32) {
    record(site, Kind::RetainedEnter, context, target, return_address);
}

#[cfg_attr(target_arch = "arm", inline(never))]
pub fn retained_return(site: u16, context: u8, target: u32, result: u32) {
    record(site, Kind::RetainedReturn, context, target, result);
}

/// `result`: 0 posted, 1 `TooLong`, 2 `NoBlock`, 3 | kernel error index << 8.
#[cfg_attr(target_arch = "arm", inline(never))]
pub fn peer_post(site: u16, context: u8, sender: u8, queue: u8, operation: u16, result: u32) {
    record(site, Kind::PeerPost, context, peer_word(sender, queue, operation), result);
}

/// `effect`: 0 NoLensDrive, 1 DirectDrive, 2 DriveThroughImageBridge, 3 Unclassified.
#[cfg_attr(target_arch = "arm", inline(never))]
pub fn peer_refused(site: u16, context: u8, sender: u8, queue: u8, operation: u16, effect: u32) {
    record(site, Kind::PeerRefused, context, peer_word(sender, queue, operation), effect);
}

#[cfg_attr(target_arch = "arm", inline(never))]
pub fn kernel_post(site: u16, context: u8, queue: u8, operation: u16, result: u32) {
    record(site, Kind::KernelPost, context, kernel_post_word(queue, operation), result);
}

#[cfg_attr(target_arch = "arm", inline(never))]
pub fn persist_refused(site: u16, context: u8, operation: u8, record_kind: u8, bank: u8, offset: u32, length: u32) {
    record(site, Kind::PersistRefused, context, persist_word(operation, record_kind, bank, length), offset);
}

#[cfg_attr(target_arch = "arm", inline(never))]
pub fn halt(site: u16, context: u8, class: u32, argument: u32) { record(site, Kind::Halt, context, class, argument); }

#[cfg_attr(target_arch = "arm", inline(never))]
pub fn heap_refusal(site: u16, context: u8, break_word: u32, increment: u32) {
    record(site, Kind::HeapRefusal, context, break_word, increment);
}

#[cfg_attr(target_arch = "arm", inline(never))]
pub fn completion_timeout(site: u16, context: u8, operation: u32, waited: u32) {
    record(site, Kind::CompletionTimeout, context, operation, waited);
}

/// Records milestone `id`; on the camera it first paints the executing core's handler stack if
/// due and refreshes the stack marks (`refresh_stack_marks`).
#[cfg_attr(target_arch = "arm", inline(never))]
pub fn milestone(id: u32, argument: u32) {
    #[cfg(target_arch = "arm")]
    target::refresh_stack_marks();
    let context = mode_context();
    on_core(|core| {
        trace().milestone(core, clock(), context, id, argument);
    });
}

#[cfg_attr(target_arch = "arm", inline(never))]
pub fn count(counter: u16) { on_core(|core| trace().count(core, counter)); }

/// Sets the executing core's census bit for entry `index` of `table` in `set`; an owned dispatcher
/// calls it just before entering that entry's nonzero stock word.
#[cfg_attr(target_arch = "arm", inline(never))]
pub fn dispatched(set: CensusSet, table: u16, index: u16) { on_core(|core| trace().dispatched(core, set, table, index)); }

/// A NAND command issuer refused a program or erase that the request layer did not stop: storage is
/// no longer trusted and the session ends. `command` and `detail` are the issuer's words.
#[cfg_attr(target_arch = "arm", inline(never))]
pub fn storage_untrusted(site: u16, command: u32, detail: u32) {
    let context = mode_context();
    on_core(|core| {
        trace().storage_untrusted(core, clock(), site, context, command, detail);
    });
}

/// Records a panic on the executing core; the caller then spins. The first panic per core and boot
/// fills the panic record, later ones only count and, within the site budget, add a ring record
/// (`Trace::panic`). It needs no header for the record: it sits at a fixed offset, and the lazy
/// initialisation keeps it. Interrupts are masked; it takes no lock and calls only the bank's clock
/// (`xm1_trace_read_clock`, which never records) and code that cannot panic, so it cannot recurse.
/// It refreshes no stack mark: in handler context the scan's frame would set the handler stack's
/// worst path, which a halting path must not.
#[cfg_attr(target_arch = "arm", inline(never))]
pub fn panic_record(pc: u32, lr: u32, task: u32, location: u32) {
    let task = resolve(task as u8);
    masked(|_| {
        trace().panic(current_core(), clock(), task, pc, lr, location);
    });
}
